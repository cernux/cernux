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

/// Read a regular file within the size limit. The file is opened once and checked through the
/// open handle (a path swapped for a FIFO, /dev/zero or a growing file between a size check and
/// the read cannot make the read unbounded).
pub fn read_file(path: &str, limit: usize) -> Result<FileRead, String> {
    use std::io::Read;
    let io_err = |e: std::io::Error| match e.kind() {
        std::io::ErrorKind::NotFound => "file not found".to_string(),
        std::io::ErrorKind::PermissionDenied => "permission denied".to_string(),
        _ => "cannot read the file".to_string(),
    };
    // Refuse anything but a regular file before opening (opening a FIFO would block).
    let pre = std::fs::metadata(path).map_err(io_err)?;
    if !pre.is_file() {
        return Err("not a regular file".into());
    }
    let f = std::fs::File::open(path).map_err(io_err)?;
    let meta = f.metadata().map_err(io_err)?;
    if !meta.is_file() {
        return Err("not a regular file".into());
    }
    let too_big = || format!("larger than the import limit ({} MiB)", limit / 1024 / 1024);
    if meta.len() > limit as u64 {
        return Err(too_big());
    }
    let mut bytes = Vec::with_capacity(meta.len() as usize);
    f.take(limit as u64 + 1).read_to_end(&mut bytes).map_err(|_| "cannot read the file".to_string())?;
    if bytes.len() > limit {
        return Err(too_big());
    }
    Ok(FileRead { mtime: file_stamp(&meta), size: bytes.len() as u64, bytes })
}

/// Add addresses to an inventory (dedup per context). Returns (added, already_present).
pub fn add_hosts(s: &mut State, context_id: &str, inventory_id: &str, addrs: &[String]) -> (usize, usize) {
    let default_port = s.settings.default_port;
    let (mut added, mut present) = (0, 0);
    // Index the context's hosts by address once (a file may list 10 000 addresses).
    let mut by_addr: std::collections::HashMap<String, Vec<usize>> = std::collections::HashMap::new();
    for (i, h) in s.hosts.iter().enumerate().filter(|(_, h)| h.context_id == context_id) {
        by_addr.entry(h.address.clone()).or_default().push(i);
    }
    for addr in addrs {
        let candidates = by_addr.get(addr.as_str()).map(Vec::as_slice).unwrap_or_default();
        let existing = candidates
            .iter()
            .copied()
            .find(|&i| s.hosts[i].inventory_ids.iter().any(|x| x == inventory_id))
            .or_else(|| candidates.iter().copied().find(|&i| s.hosts[i].port == default_port));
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
                    ai: Default::default(),
                });
                by_addr.entry(addr.clone()).or_default().push(s.hosts.len() - 1);
                added += 1;
            }
        }
    }
    (added, present)
}

/// Flag hosts of an inventory that no synced source (file or server, nor the kept list) lists.
/// Inventories without synced sources never flag anything. Returns the number of hosts flagged
/// by this call (not those already flagged before), so the user hears about each host once.
pub fn recompute_missing(s: &mut State, inventory_id: &str) -> usize {
    let Some(inv) = s.inventories.iter().find(|i| i.id == inventory_id) else { return 0 };
    if !inv.has_synced_sources() {
        return 0;
    }
    let present: std::collections::HashSet<String> = inv.listed_addresses().cloned().chain(inv.kept.iter().cloned()).collect();
    // A host belonging to several inventories is missing only if none of ITS inventories still
    // lists it (the same address in another list, or another context, is another host).
    let listed: std::collections::HashMap<&str, std::collections::HashSet<&String>> = s
        .inventories
        .iter()
        .filter(|i| i.id != inventory_id)
        .map(|i| (i.id.as_str(), i.listed_addresses().chain(i.kept.iter()).collect()))
        .collect();
    let in_list = |h: &crate::model::Host| h.inventory_ids.iter().any(|i| i == inventory_id);
    let flags: Vec<bool> = s
        .hosts
        .iter()
        .filter(|h| in_list(h))
        .map(|h| !present.contains(&h.address) && !h.inventory_ids.iter().any(|i| listed.get(i.as_str()).is_some_and(|a| a.contains(&h.address))))
        .collect();
    let mut n = 0;
    for (h, missing) in s.hosts.iter_mut().filter(|h| in_list(h)).zip(flags) {
        if missing && !h.missing {
            n += 1;
        }
        h.missing = missing;
    }
    n
}

#[derive(Debug, Clone, Serialize)]
pub struct SyncReport {
    pub inventory_id: String,
    pub inventory_name: String,
    pub file_name: String,
    pub added: usize,
    /// Hosts that became missing in this sync (not those flagged before).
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

/// Add the hosts a live source lists and give them its names. A name the user never changed (no
/// name yet, or the one this source gave last time) follows the source. Names are cleaned
/// (display text only: no control characters, at most 120 characters).
pub fn add_named_hosts(s: &mut State, context_id: &str, inventory_id: &str, hosts: &[(String, String)], previous: &std::collections::BTreeMap<String, String>) -> usize {
    let addrs: Vec<String> = hosts.iter().map(|(a, _)| a.clone()).collect();
    let (added, _) = add_hosts(s, context_id, inventory_id, &addrs);
    let names: std::collections::HashMap<&str, String> = hosts.iter().map(|(a, n)| (a.as_str(), clean_display_name(n))).collect();
    for h in s.hosts.iter_mut().filter(|h| h.context_id == context_id && h.inventory_ids.iter().any(|i| i == inventory_id)) {
        let Some(name) = names.get(h.address.as_str()).filter(|n| !n.is_empty()) else { continue };
        let ours = h.hostname.is_none() || h.hostname.as_deref() == previous.get(&h.address).map(String::as_str);
        if ours {
            h.hostname = Some(name.clone());
        }
    }
    added
}

/// The names a live source gave, after a sync: this sync's names, plus the earlier ones of hosts
/// it does not list now but that are still in the list, so a name it set still counts as its own
/// when the host comes back (stopped for a while, filter changed).
pub fn source_names(
    s: &State,
    context_id: &str,
    inventory_id: &str,
    hosts: &[(String, String)],
    previous: &std::collections::BTreeMap<String, String>,
) -> std::collections::BTreeMap<String, String> {
    let mut names = previous.clone();
    for (a, n) in hosts {
        let n = clean_display_name(n);
        if !n.is_empty() {
            names.insert(a.clone(), n);
        }
    }
    let present: std::collections::HashSet<&str> =
        s.hosts.iter().filter(|h| h.context_id == context_id && h.inventory_ids.iter().any(|i| i == inventory_id)).map(|h| h.address.as_str()).collect();
    names.retain(|a, _| present.contains(a.as_str()));
    names
}

/// Run `f` until it ends or Cernux locks: on lock it is dropped, which stops its requests and
/// wipes the token copies it holds (an API token must not stay in use while locked).
pub async fn unless_locked<F: std::future::Future>(app: &AppState, epoch: u64, f: F) -> Option<F::Output> {
    let locked = async {
        while app.is_unlocked() && app.epoch() == epoch {
            tokio::time::sleep(Duration::from_millis(250)).await;
        }
    };
    tokio::select! {
        r = f => Some(r),
        () = locked => None,
    }
}

/// Ask a live source (Zabbix, Proxmox VE) for its hosts and update its list.
pub async fn sync_live(app: &AppState, inventory_id: &str, source_id: &str) -> AppResult<SyncReport> {
    let epoch = app.epoch();
    let (src, token, inv_name) = app
        .read(|s| -> AppResult<_> {
            let inv = s.inventories.iter().find(|i| i.id == inventory_id).ok_or_else(|| AppError::NotFound("inventory".into()))?;
            let src = inv.live_sources.iter().find(|l| l.id == source_id).ok_or_else(|| AppError::NotFound("source".into()))?;
            Ok((src.clone(), s.source_secrets.get(source_id).cloned(), inv.name.clone()))
        })
        .await??;
    let res = match &token {
        Some(t) => match unless_locked(app, epoch, crate::live::fetch(&src, t.expose())).await {
            Some(r) => r.map_err(|e| e.to_string()),
            None => return Err(AppError::Locked),
        },
        None => Err("The API token is missing: edit the source and enter it.".to_string()),
    };
    drop(token);
    let inv_id = inventory_id.to_string();
    let src_id = source_id.to_string();
    app.mutate(move |s| {
        let ctx = s.inventories.iter().find(|i| i.id == inv_id).map(|i| i.context_id.clone()).ok_or_else(|| AppError::NotFound("inventory".into()))?;
        let report = |added, missing, ip_count, error| SyncReport { inventory_id: inv_id.clone(), inventory_name: inv_name.clone(), file_name: src.name.clone(), added, missing, ip_count, error };
        // Edited meanwhile (another server, token or trust): this answer no longer applies.
        let current = s.inventories.iter().find(|i| i.id == inv_id).and_then(|i| i.live_sources.iter().find(|l| l.id == src_id)).cloned();
        let Some(current) = current.filter(|c| c.same_secret_scope(&src) && c.filter == src.filter) else {
            return Ok(report(0, 0, 0, Some("The source was changed during the sync; sync it again.".into())));
        };
        // A source that listed hosts and now lists none: treated as a problem, nothing changes.
        let res = res.and_then(|f| crate::live::empty_answer(current.addresses.len(), &f).map_or(Ok(f), Err));
        match res {
            Err(e) => {
                if let Some(l) = s.inventories.iter_mut().find(|i| i.id == inv_id).and_then(|i| i.live_sources.iter_mut().find(|l| l.id == src_id)) {
                    l.error = Some(e.clone());
                }
                // An unreachable server never removes hosts.
                Ok(report(0, 0, 0, Some(e)))
            }
            Ok(f) => {
                let added = add_named_hosts(s, &ctx, &inv_id, &f.hosts, &current.names);
                let names = source_names(s, &ctx, &inv_id, &f.hosts, &current.names);
                let ip_count = f.hosts.len();
                if let Some(inv) = s.inventories.iter_mut().find(|i| i.id == inv_id) {
                    if let Some(l) = inv.live_sources.iter_mut().find(|l| l.id == src_id) {
                        l.addresses = f.hosts.iter().map(|(a, _)| a.clone()).collect();
                        l.names = names;
                        l.known = f.known;
                        l.ip_count = ip_count;
                        l.skipped = f.skipped;
                        l.last_sync = now_secs();
                        l.error = None;
                    }
                    inv.updated_at = now_secs();
                }
                let missing = recompute_missing(s, &inv_id);
                Ok(report(added, missing, ip_count, None))
            }
        }
    })
    .await
}

/// Live sources due for an automatic sync: (inventory, source, previous error).
fn live_due(s: &State, now: u64, attempts: &std::collections::HashMap<String, u64>) -> Vec<(String, String, Option<String>)> {
    let mut v = Vec::new();
    for inv in &s.inventories {
        for l in inv.live_sources.iter().filter(|l| l.sync_minutes > 0) {
            let every = u64::from(l.sync_minutes) * 60;
            // After a failure, wait at least the interval (and 5 minutes) before trying again.
            let last = attempts.get(&l.id).copied().unwrap_or(0).max(l.last_sync);
            let wait = if l.error.is_some() { every.max(300) } else { every };
            if now >= last + wait {
                v.push((inv.id.clone(), l.id.clone(), l.error.clone()));
            }
        }
    }
    v
}

/// A file whose last sync failed is retried when it changes, or at most this often (transient
/// errors such as a share that was offline), instead of on every poll.
const ERROR_RETRY: Duration = Duration::from_secs(300);
/// A stat on a hung network share must not stall the watcher forever.
const STAT_TIMEOUT: Duration = Duration::from_secs(10);

/// Poll source files while unlocked; sync changed ones and notify the main window.
pub fn spawn_watcher(app: Arc<AppState>) {
    tauri::async_runtime::spawn(async move {
        // Per source id: (stamp, size) seen at the last failed attempt and when it was made.
        let mut failed: std::collections::HashMap<String, (Option<(u64, u64)>, std::time::Instant)> = std::collections::HashMap::new();
        let stat_busy = Arc::new(std::sync::atomic::AtomicBool::new(false));
        // Live sources: last automatic attempt per source (this run only), and whether a sync is
        // running (they can take a while; one at a time, never blocking the file checks).
        let live_attempts: Arc<std::sync::Mutex<std::collections::HashMap<String, u64>>> = Arc::default();
        let live_busy = Arc::new(std::sync::atomic::AtomicBool::new(false));
        loop {
            tokio::time::sleep(Duration::from_secs(15)).await;
            if !app.is_unlocked() {
                continue;
            }
            if !live_busy.load(std::sync::atomic::Ordering::SeqCst) {
                let attempts = live_attempts.lock().unwrap_or_else(|e| e.into_inner()).clone();
                if let Ok(due) = app.read(move |s| live_due(s, now_secs(), &attempts)).await {
                    if !due.is_empty() {
                        live_busy.store(true, std::sync::atomic::Ordering::SeqCst);
                        let (app2, busy, attempts) = (app.clone(), live_busy.clone(), live_attempts.clone());
                        tauri::async_runtime::spawn(async move {
                            let mut reports = Vec::new();
                            for (inv, src, prev_error) in due {
                                if !app2.is_unlocked() {
                                    break;
                                }
                                attempts.lock().unwrap_or_else(|e| e.into_inner()).insert(src.clone(), now_secs());
                                if let Ok(r) = sync_live(&app2, &inv, &src).await {
                                    // Tell the user about news and new problems, not every quiet sync.
                                    let news = r.added > 0 || r.missing > 0;
                                    let new_error = r.error.is_some() && r.error != prev_error;
                                    if news || new_error {
                                        reports.push(r);
                                    }
                                }
                            }
                            publish_reports(&app2, reports);
                            busy.store(false, std::sync::atomic::Ordering::SeqCst);
                        });
                    }
                }
            }
            let Ok(list) = app
                .read(|s| {
                    s.inventories
                        .iter()
                        .flat_map(|i| i.source_files.iter().map(move |f| (i.id.clone(), f.id.clone(), f.path.clone(), f.mtime, f.size, f.error.clone())))
                        .collect::<Vec<_>>()
                })
                .await
            else {
                continue;
            };
            // All stats in one blocking task (never on the async workers); skip the tick while a
            // previous stat is still stuck on an unreachable share.
            if stat_busy.swap(true, std::sync::atomic::Ordering::SeqCst) {
                continue;
            }
            let paths: Vec<String> = list.iter().map(|l| l.2.clone()).collect();
            let busy = stat_busy.clone();
            let stats = tokio::time::timeout(
                STAT_TIMEOUT,
                tokio::task::spawn_blocking(move || {
                    let r: Vec<Option<(u64, u64)>> =
                        paths.iter().map(|p| std::fs::metadata(p).ok().map(|m| (file_stamp(&m), m.len()))).collect();
                    busy.store(false, std::sync::atomic::Ordering::SeqCst);
                    r
                }),
            )
            .await;
            let Ok(Ok(stats)) = stats else { continue };
            let mut reports = Vec::new();
            failed.retain(|id, _| list.iter().any(|l| &l.1 == id));
            for ((inv, src, _path, mtime, size, prev_error), stat) in list.into_iter().zip(stats) {
                let changed = match (&prev_error, stat) {
                    (None, Some((m, len))) => m != mtime || len != size,
                    (None, None) => true, // newly missing: record the error once
                    (Some(_), stat) => match failed.get(&src) {
                        Some((seen, at)) => *seen != stat || at.elapsed() >= ERROR_RETRY,
                        None => stat.is_some(), // error from a previous run: retry once if readable
                    },
                };
                if !changed {
                    continue;
                }
                if let Ok(r) = sync_source(&app, &inv, &src).await {
                    match &r.error {
                        Some(e) => {
                            failed.insert(src, (stat, std::time::Instant::now()));
                            // Same error as before: don't notify again.
                            if prev_error.as_deref() == Some(e.as_str()) {
                                continue;
                            }
                        }
                        None => {
                            failed.remove(&src);
                        }
                    }
                    reports.push(r);
                }
            }
            publish_reports(&app, reports);
        }
    });
}

/// Queue sync reports for the main window and tell it to fetch them.
fn publish_reports(app: &AppState, reports: Vec<SyncReport>) {
    if reports.is_empty() {
        return;
    }
    {
        let mut pending = app.sync_reports.lock().unwrap_or_else(|e| e.into_inner());
        pending.extend(reports);
        let excess = pending.len().saturating_sub(200);
        pending.drain(..excess);
    }
    if let Some(h) = app.app.get() {
        // No payload: the main window fetches the reports (sources_reports_take).
        let _ = h.emit_to("main", "sources-synced", ());
    }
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
            live_sources: vec![],
        });
        let addrs: Vec<String> = hosts.into_iter().map(String::from).collect();
        add_hosts(&mut s, "c", "i", &addrs);
        s
    }

    #[test]
    fn missing_ignores_the_same_address_in_lists_the_host_is_not_in() {
        let mut s = state_with(vec![vec!["10.0.0.2"]], vec![], vec!["10.0.0.1", "10.0.0.2"]);
        // Another list (another client's) lists 10.0.0.1: that is another host.
        let mut other = s.inventories[0].clone();
        other.id = "j".into();
        other.context_id = "c2".into();
        other.source_files[0].addresses = vec!["10.0.0.1".into()];
        s.inventories.push(other);
        assert_eq!(recompute_missing(&mut s, "i"), 1);
        assert!(s.hosts.iter().any(|h| h.address == "10.0.0.1" && h.missing));
        // The host itself in that list too: still listed, not missing.
        let h = s.hosts.iter_mut().find(|h| h.address == "10.0.0.1").unwrap();
        h.inventory_ids.push("j".into());
        assert_eq!(recompute_missing(&mut s, "i"), 0);
        assert!(!s.hosts.iter().any(|h| h.address == "10.0.0.1" && h.missing));
    }

    #[test]
    fn missing_flags_only_hosts_in_no_source() {
        let mut s = state_with(vec![vec!["10.0.0.1"], vec!["10.0.0.2"]], vec!["10.0.0.9"], vec!["10.0.0.1", "10.0.0.2", "10.0.0.3", "10.0.0.9"]);
        assert_eq!(recompute_missing(&mut s, "i"), 1);
        let missing: Vec<_> = s.hosts.iter().filter(|h| h.missing).map(|h| h.address.as_str()).collect();
        assert_eq!(missing, vec!["10.0.0.3"]);
        // Reported once: the next sync with the same hosts flags nothing new.
        assert_eq!(recompute_missing(&mut s, "i"), 0);
        assert!(s.hosts.iter().any(|h| h.address == "10.0.0.3" && h.missing), "still flagged");
        // Another host leaves its file: only that one is new.
        s.inventories[0].source_files[1].addresses.clear();
        assert_eq!(recompute_missing(&mut s, "i"), 1);
        // Back in the file: no longer flagged.
        s.inventories[0].source_files[1].addresses = vec!["10.0.0.2".into()];
        assert_eq!(recompute_missing(&mut s, "i"), 0);
        assert!(!s.hosts.iter().any(|h| h.address == "10.0.0.2" && h.missing));
    }

    #[test]
    fn live_source_names_and_missing() {
        let mut s = state_with(vec![], vec![], vec![]);
        s.inventories[0].live_sources.push(LiveSource {
            id: "z".into(),
            kind: LiveSourceKind::Zabbix,
            name: "Zabbix".into(),
            url: "https://zbx.example.test".into(),
            token_id: None,
            filter: vec![],
            ca_cert_path: None,
            cert_sha256: None,
            sync_minutes: 30,
            addresses: vec![],
            names: Default::default(),
            last_sync: 0,
            error: None,
            ip_count: 0,
            skipped: 0,
            has_token: false,
            known: Default::default(),
        });
        let first = vec![("10.0.0.1".to_string(), "web01".to_string()), ("10.0.0.2".to_string(), "db01".to_string())];
        assert_eq!(add_named_hosts(&mut s, "c", "i", &first, &Default::default()), 2);
        s.inventories[0].live_sources[0].addresses = vec!["10.0.0.1".into(), "10.0.0.2".into()];
        let prev: std::collections::BTreeMap<String, String> = first.iter().cloned().collect();
        // The user renamed db01; the source renames web01 and drops db01.
        s.hosts.iter_mut().find(|h| h.address == "10.0.0.2").unwrap().hostname = Some("my db".into());
        let second = vec![("10.0.0.1".to_string(), "web01-new".to_string())];
        assert_eq!(add_named_hosts(&mut s, "c", "i", &second, &prev), 0);
        s.inventories[0].live_sources[0].addresses = vec!["10.0.0.1".into()];
        assert_eq!(recompute_missing(&mut s, "i"), 1);
        let h1 = s.hosts.iter().find(|h| h.address == "10.0.0.1").unwrap();
        let h2 = s.hosts.iter().find(|h| h.address == "10.0.0.2").unwrap();
        assert_eq!((h1.hostname.as_deref(), h1.missing), (Some("web01-new"), false));
        assert_eq!((h2.hostname.as_deref(), h2.missing), (Some("my db"), true));
        // Due: never synced -> now; synced a minute ago -> not yet; failed -> wait >= 5 min.
        let mut attempts = std::collections::HashMap::new();
        assert_eq!(live_due(&s, 10_000, &attempts).len(), 1);
        s.inventories[0].live_sources[0].last_sync = 10_000 - 60;
        assert!(live_due(&s, 10_000, &attempts).is_empty());
        s.inventories[0].live_sources[0].sync_minutes = 1;
        s.inventories[0].live_sources[0].error = Some("down".into());
        attempts.insert("z".to_string(), 10_000 - 120);
        assert!(live_due(&s, 10_000, &attempts).is_empty());
        assert_eq!(live_due(&s, 10_000 + 300, &attempts).len(), 1);
    }

    #[test]
    fn source_names_survive_an_absence() {
        let mut s = state_with(vec![], vec![], vec![]);
        let first = vec![("10.0.0.1".to_string(), "web01".to_string()), ("10.0.0.2".to_string(), "Db\u{202E} 02\n".to_string())];
        add_named_hosts(&mut s, "c", "i", &first, &Default::default());
        let names1 = source_names(&s, "c", "i", &first, &Default::default());
        let h2 = s.hosts.iter().find(|h| h.address == "10.0.0.2").unwrap();
        assert_eq!(h2.hostname.as_deref(), Some("Db 02"), "names from a server are cleaned");
        assert_eq!(names1.get("10.0.0.2").map(String::as_str), Some("Db 02"));
        // 10.0.0.2 is not listed once (stopped): its name is remembered as the source's own...
        let second = vec![("10.0.0.1".to_string(), "web01".to_string())];
        add_named_hosts(&mut s, "c", "i", &second, &names1);
        let names2 = source_names(&s, "c", "i", &second, &names1);
        assert_eq!(names2.get("10.0.0.2").map(String::as_str), Some("Db 02"));
        // ...so when it comes back renamed, the new name follows.
        let third = vec![("10.0.0.1".to_string(), "web01".to_string()), ("10.0.0.2".to_string(), "db02".to_string())];
        add_named_hosts(&mut s, "c", "i", &third, &names2);
        assert_eq!(s.hosts.iter().find(|h| h.address == "10.0.0.2").unwrap().hostname.as_deref(), Some("db02"));
        // A name the user set is never replaced.
        s.hosts.iter_mut().find(|h| h.address == "10.0.0.1").unwrap().hostname = Some("Front end".into());
        let names3 = source_names(&s, "c", "i", &third, &names2);
        let fourth = vec![("10.0.0.1".to_string(), "web01-new".to_string()), ("10.0.0.2".to_string(), "db02".to_string())];
        add_named_hosts(&mut s, "c", "i", &fourth, &names3);
        assert_eq!(s.hosts.iter().find(|h| h.address == "10.0.0.1").unwrap().hostname.as_deref(), Some("Front end"));
        // Hosts removed from the list are forgotten.
        s.hosts.retain(|h| h.address != "10.0.0.2");
        assert!(!source_names(&s, "c", "i", &[], &names3).contains_key("10.0.0.2"));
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
