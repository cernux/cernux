//! Source files of inventories: import by path, manual/automatic sync, "missing" hosts.
//!
//! * The file is only read (never written or executed); content is parsed as untrusted data
//!   and dropped, only addresses are kept (spec section 3.1).
//! * Sync adds new addresses automatically. Hosts that disappeared from every source file of
//!   their inventory are only *flagged* (`Host::missing`) for review: they are never deleted
//!   silently (spec section 3.2).
//! * Automatic sync: while the app is unlocked, file metadata (mtime/size) is polled; a file is
//!   re-read only when it changed.

use std::sync::Arc;
use std::time::Duration;

use serde::Serialize;
use tauri::Emitter;

use crate::discovery;
use crate::error::{AppError, AppResult};
use crate::model::*;
use crate::state::AppState;

pub const MAX_HOSTS_PER_FILE: usize = 10_000;

/// Parse file bytes into usable/special addresses (Bitvise .tlp: readable strings only).
pub fn extract_bytes(file_name: &str, bytes: &[u8]) -> Result<discovery::Extraction, discovery::DecodeError> {
    let text = zeroize::Zeroizing::new(if file_name.to_ascii_lowercase().ends_with(".tlp") {
        discovery::extract_strings(bytes)
    } else {
        discovery::decode_text(bytes)?
    });
    Ok(discovery::extract(&text, MAX_HOSTS_PER_FILE))
}

pub struct FileRead {
    pub bytes: Vec<u8>,
    pub mtime: u64,
    pub size: u64,
}

// Debug without the content (it may contain anything, including secrets written in the file).
impl std::fmt::Debug for FileRead {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("FileRead").field("size", &self.size).field("mtime", &self.mtime).finish()
    }
}

fn file_stamp(meta: &std::fs::Metadata) -> u64 {
    meta.modified()
        .ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

/// Read a regular file within the size limit.
pub fn read_file(path: &str, limit: usize) -> Result<FileRead, String> {
    let meta = std::fs::metadata(path).map_err(|e| match e.kind() {
        std::io::ErrorKind::NotFound => "file not found".to_string(),
        std::io::ErrorKind::PermissionDenied => "permission denied".to_string(),
        _ => "cannot read the file".to_string(),
    })?;
    if !meta.is_file() {
        return Err("not a regular file".into());
    }
    if meta.len() as usize > limit {
        return Err(format!("larger than the import limit ({} MiB)", limit / 1024 / 1024));
    }
    let bytes = std::fs::read(path).map_err(|_| "cannot read the file".to_string())?;
    Ok(FileRead { mtime: file_stamp(&meta), size: meta.len(), bytes })
}

/// Add addresses to an inventory (dedup per context). Returns (added, already_present).
pub fn add_hosts(s: &mut State, context_id: &str, inventory_id: &str, addrs: &[String]) -> (usize, usize) {
    let default_port = s.settings.default_port;
    let (mut added, mut present) = (0, 0);
    for addr in addrs {
        let existing = s
            .hosts
            .iter()
            .position(|h| h.context_id == context_id && h.address == *addr && h.inventory_ids.iter().any(|i| i == inventory_id))
            .or_else(|| s.hosts.iter().position(|h| h.context_id == context_id && h.address == *addr && h.port == default_port));
        match existing {
            Some(i) => {
                let h = &mut s.hosts[i];
                if !h.inventory_ids.iter().any(|x| x == inventory_id) {
                    h.inventory_ids.push(inventory_id.to_string());
                }
                present += 1;
            }
            None => {
                s.hosts.push(Host {
                    id: new_id(),
                    context_id: context_id.to_string(),
                    address: addr.clone(),
                    port: default_port,
                    hostname: None,
                    label: None,
                    username: None,
                    inventory_ids: vec![inventory_id.to_string()],
                    associations: vec![],
                    preferred_reference: None,
                    sudo: SudoConfig::default(),
                    login_key: None,
                    entry_title: None,
                    missing: false,
                });
                added += 1;
            }
        }
    }
    (added, present)
}

/// Flag hosts of an inventory that no synced source file (nor the kept list) contains.
/// Inventories without source files never flag anything. Returns the number flagged.
pub fn recompute_missing(s: &mut State, inventory_id: &str) -> usize {
    let Some(inv) = s.inventories.iter().find(|i| i.id == inventory_id) else { return 0 };
    if inv.source_files.is_empty() {
        return 0;
    }
    let present: std::collections::HashSet<String> =
        inv.source_files.iter().flat_map(|f| f.addresses.iter().cloned()).chain(inv.kept.iter().cloned()).collect();
    // A host belonging to several inventories is missing only if no inventory still lists it.
    let all_listed: std::collections::HashSet<String> = s
        .inventories
        .iter()
        .filter(|i| i.id != inventory_id)
        .flat_map(|i| i.source_files.iter().flat_map(|f| f.addresses.iter().cloned()).chain(i.kept.iter().cloned()))
        .collect();
    let mut n = 0;
    for h in s.hosts.iter_mut().filter(|h| h.inventory_ids.iter().any(|i| i == inventory_id)) {
        let missing = !present.contains(&h.address) && !all_listed.contains(&h.address);
        h.missing = missing;
        if missing {
            n += 1;
        }
    }
    n
}

#[derive(Debug, Clone, Serialize)]
pub struct SyncReport {
    pub inventory_id: String,
    pub inventory_name: String,
    pub file_name: String,
    pub added: usize,
    pub missing: usize,
    pub ip_count: usize,
    pub error: Option<String>,
}

/// Re-read one source file and update its inventory.
pub async fn sync_source(app: &AppState, inventory_id: &str, source_id: &str) -> AppResult<SyncReport> {
    let (path, name, limit) = app
        .read(|s| -> AppResult<_> {
            let inv = s.inventories.iter().find(|i| i.id == inventory_id).ok_or_else(|| AppError::NotFound("inventory".into()))?;
            let f = inv.source_files.iter().find(|f| f.id == source_id).ok_or_else(|| AppError::NotFound("source file".into()))?;
            Ok((f.path.clone(), f.name.clone(), s.settings.max_import_mib as usize * 1024 * 1024))
        })
        .await??;
    let read = tokio::task::spawn_blocking({
        let path = path.clone();
        let name = name.clone();
        move || read_file(&path, limit).and_then(|r| extract_bytes(&name, &r.bytes).map(|ex| (ex, r.mtime, r.size)).map_err(|e| e.to_string()))
    })
    .await
    .map_err(|_| AppError::Other("internal error".into()))?;
    let inv_id = inventory_id.to_string();
    let src_id = source_id.to_string();
    app.mutate(move |s| {
        let (ctx, inv_name) = {
            let inv = s.inventories.iter().find(|i| i.id == inv_id).ok_or_else(|| AppError::NotFound("inventory".into()))?;
            (inv.context_id.clone(), inv.name.clone())
        };
        match read {
            Err(e) => {
                // Keep the previous addresses: an unreadable file never removes hosts.
                if let Some(f) = s.inventories.iter_mut().find(|i| i.id == inv_id).and_then(|i| i.source_files.iter_mut().find(|f| f.id == src_id)) {
                    f.error = Some(e.clone());
                }
                Ok(SyncReport { inventory_id: inv_id, inventory_name: inv_name, file_name: name, added: 0, missing: 0, ip_count: 0, error: Some(e) })
            }
            Ok((ex, mtime, size)) => {
                let (added, _) = add_hosts(s, &ctx, &inv_id, &ex.hosts);
                let ip_count = ex.hosts.len();
                if let Some(inv) = s.inventories.iter_mut().find(|i| i.id == inv_id) {
                    if let Some(f) = inv.source_files.iter_mut().find(|f| f.id == src_id) {
                        f.ip_count = ex.hosts.len();
                        f.addresses = ex.hosts;
                        f.last_sync = now_secs();
                        f.mtime = mtime;
                        f.size = size;
                        f.error = None;
                    }
                    inv.updated_at = now_secs();
                }
                let missing = recompute_missing(s, &inv_id);
                Ok(SyncReport { inventory_id: inv_id, inventory_name: inv_name, file_name: name, added, missing, ip_count, error: None })
            }
        }
    })
    .await
}

/// Poll source files while unlocked; sync changed ones and notify the main window.
pub fn spawn_watcher(app: Arc<AppState>) {
    tauri::async_runtime::spawn(async move {
        loop {
            tokio::time::sleep(Duration::from_secs(15)).await;
            if !app.is_unlocked() {
                continue;
            }
            let Ok(list) = app
                .read(|s| {
                    s.inventories
                        .iter()
                        .flat_map(|i| i.source_files.iter().map(move |f| (i.id.clone(), f.id.clone(), f.path.clone(), f.mtime, f.size, f.error.is_some())))
                        .collect::<Vec<_>>()
                })
                .await
            else {
                continue;
            };
            let mut reports = Vec::new();
            for (inv, src, path, mtime, size, had_error) in list {
                let changed = match std::fs::metadata(&path) {
                    Ok(m) => file_stamp(&m) != mtime || m.len() != size || had_error,
                    Err(_) => !had_error, // newly missing: record the error once
                };
                if changed {
                    if let Ok(r) = sync_source(&app, &inv, &src).await {
                        reports.push(r);
                    }
                }
            }
            if !reports.is_empty() {
                if let Some(h) = app.app.get() {
                    let _ = h.emit_to("main", "sources-synced", reports);
                }
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn state_with(inv_sources: Vec<Vec<&str>>, kept: Vec<&str>, hosts: Vec<&str>) -> State {
        let mut s = State::new_default();
        s.inventories.push(Inventory {
            id: "i".into(),
            context_id: "c".into(),
            name: "inv".into(),
            sources: vec![],
            created_at: 0,
            updated_at: 0,
            source_files: inv_sources
                .into_iter()
                .enumerate()
                .map(|(n, a)| SourceFile {
                    id: format!("f{n}"),
                    path: format!("/x/{n}"),
                    name: format!("{n}"),
                    addresses: a.into_iter().map(String::from).collect(),
                    last_sync: 0,
                    mtime: 0,
                    size: 0,
                    error: None,
                    ip_count: 0,
                })
                .collect(),
            kept: kept.into_iter().map(String::from).collect(),
        });
        let addrs: Vec<String> = hosts.into_iter().map(String::from).collect();
        add_hosts(&mut s, "c", "i", &addrs);
        s
    }

    #[test]
    fn missing_flags_only_hosts_in_no_source() {
        let mut s = state_with(vec![vec!["10.0.0.1"], vec!["10.0.0.2"]], vec!["10.0.0.9"], vec!["10.0.0.1", "10.0.0.2", "10.0.0.3", "10.0.0.9"]);
        assert_eq!(recompute_missing(&mut s, "i"), 1);
        let missing: Vec<_> = s.hosts.iter().filter(|h| h.missing).map(|h| h.address.as_str()).collect();
        assert_eq!(missing, vec!["10.0.0.3"]);
    }

    #[test]
    fn inventories_without_files_never_flag() {
        let mut s = state_with(vec![], vec![], vec!["10.0.0.1"]);
        assert_eq!(recompute_missing(&mut s, "i"), 0);
    }

    #[test]
    fn read_file_limits_and_errors() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("inv.txt");
        std::fs::write(&p, "10.1.1.1 10.1.1.2").unwrap();
        let r = read_file(&p.to_string_lossy(), 1024).unwrap();
        assert_eq!(extract_bytes("inv.txt", &r.bytes).unwrap().hosts.len(), 2);
        assert!(read_file(&p.to_string_lossy(), 5).unwrap_err().contains("limit"));
        assert_eq!(read_file("/nonexistent/x", 1024).unwrap_err(), "file not found");
        assert!(read_file(&d.path().to_string_lossy(), 1024).is_err());
    }
}
