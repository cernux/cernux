//! IPC commands (spec §9: strict allowlist, parameter validation, lock checks).
//!
//! * No generic shell/file/JS execution command exists.
//! * Every command except vault bootstrap requires the unlocked state.
//! * Only the main window may manage data; detached terminal windows (label `term-*`)
//!   may only use terminal commands for the session they display.
//! * Responses never contain secrets: provider auth material is reduced to booleans.

use std::sync::Arc;

use serde::{Deserialize, Serialize};
use tauri::ipc::{Channel, InvokeBody, Request};
use tauri::{AppHandle, Emitter, Manager, State, WebviewWindow};

use crate::discovery::{self, Special};
use crate::error::{AppError, AppResult};
use crate::model::*;
use crate::providers::{AuthInput, Candidate, ProviderAction, ProviderState};
use crate::secret::Sensitive;
use crate::ssh::connect::{self, ConnectEvent, ConnectRequest, ConnectResponse, Ctx};
use crate::ssh::{SessionInfo, TermEvent};
use crate::state::AppState;

type S<'a> = State<'a, Arc<AppState>>;

const MAIN: &str = "main";

fn main_only(w: &WebviewWindow) -> AppResult<()> {
    if w.label() == MAIN {
        Ok(())
    } else {
        Err(AppError::Forbidden)
    }
}

/// Main window, or the detached window that owns this session.
fn session_window_ok(st: &AppState, w: &WebviewWindow, session_id: &str) -> AppResult<()> {
    if w.label() == MAIN {
        return Ok(());
    }
    let map = st.detached.lock().unwrap_or_else(|e| e.into_inner());
    if map.get(w.label()).is_some_and(|s| s == session_id) {
        Ok(())
    } else {
        Err(AppError::Forbidden)
    }
}

fn clean_name(s: &str, what: &str) -> AppResult<String> {
    let t = s.trim();
    if t.is_empty() || t.chars().count() > 120 || t.chars().any(|c| c.is_control()) {
        return Err(AppError::invalid(format!("Invalid {what}.")));
    }
    Ok(t.to_string())
}

fn opt_name(s: Option<String>, what: &str) -> AppResult<Option<String>> {
    match s.map(|x| x.trim().to_string()).filter(|x| !x.is_empty()) {
        Some(x) => clean_name(&x, what).map(Some),
        None => Ok(None),
    }
}

// ------------------------------------------------------------------ vault

#[derive(Serialize)]
pub struct VaultStatus {
    exists: bool,
    unlocked: bool,
    version: String,
    min_password_chars: usize,
}

#[tauri::command]
pub async fn vault_status(st: S<'_>) -> AppResult<VaultStatus> {
    Ok(VaultStatus {
        exists: crate::vault::exists(&st.data_dir),
        unlocked: st.is_unlocked(),
        version: env!("CARGO_PKG_VERSION").into(),
        min_password_chars: crate::vault::MIN_PASSWORD_CHARS,
    })
}

#[tauri::command]
pub async fn vault_create(w: WebviewWindow, st: S<'_>, password: String) -> AppResult<()> {
    main_only(&w)?;
    st.create(password).await
}

#[tauri::command]
pub async fn vault_unlock(w: WebviewWindow, st: S<'_>, password: String) -> AppResult<()> {
    main_only(&w)?;
    st.unlock(password).await
}

#[tauri::command]
pub async fn vault_lock(st: S<'_>) -> AppResult<()> {
    st.lock("manual").await;
    Ok(())
}

#[tauri::command]
pub async fn vault_change_password(w: WebviewWindow, st: S<'_>, current: String, new: String) -> AppResult<()> {
    main_only(&w)?;
    st.change_password(current, new).await
}

/// Path chosen by the user in a save/open dialog; never the app's own data folder.
fn backup_path(st: &AppState, path: &str) -> AppResult<std::path::PathBuf> {
    let p = std::path::PathBuf::from(clean_path(path).ok_or_else(|| AppError::invalid("Choose a file."))?);
    let dir = p.parent().and_then(|d| std::fs::canonicalize(d).ok()).ok_or_else(|| AppError::invalid("The folder does not exist."))?;
    let data = std::fs::canonicalize(&st.data_dir).unwrap_or_else(|_| st.data_dir.clone());
    if dir.starts_with(&data) {
        return Err(AppError::invalid("Choose a folder outside the application's data folder."));
    }
    Ok(p)
}

#[tauri::command]
pub async fn backup_export(
    w: WebviewWindow,
    st: S<'_>,
    master_password: String,
    backup_password: String,
    include_secrets: bool,
    path: String,
) -> AppResult<()> {
    main_only(&w)?;
    let path = backup_path(&st, &path)?;
    let bytes = st.export_backup(master_password, backup_password, include_secrets).await?;
    crate::vault::atomic_write(&path, &bytes)
}

#[derive(Serialize)]
pub struct BackupSummary {
    created_at: u64,
    includes_secrets: bool,
    contexts: usize,
    inventories: usize,
    hosts: usize,
    profiles: usize,
    providers: usize,
    known_hosts: usize,
}

const MAX_BACKUP_BYTES: u64 = 64 * 1024 * 1024;

fn read_backup_file(path: &std::path::Path) -> AppResult<Vec<u8>> {
    let meta = std::fs::metadata(path).map_err(|_| AppError::invalid("Cannot read the file."))?;
    if !meta.is_file() || meta.len() > MAX_BACKUP_BYTES {
        return Err(AppError::invalid("This is not an SSH Client backup file."));
    }
    std::fs::read(path).map_err(|_| AppError::invalid("Cannot read the file."))
}

/// Decrypt a backup and describe it (counts only), or replace all data with it (`restore`).
#[tauri::command]
pub async fn backup_restore(
    w: WebviewWindow,
    st: S<'_>,
    master_password: String,
    backup_password: String,
    path: String,
    restore: bool,
) -> AppResult<BackupSummary> {
    main_only(&w)?;
    let p = std::path::PathBuf::from(clean_path(&path).ok_or_else(|| AppError::invalid("Choose a file."))?);
    let bytes = read_backup_file(&p)?;
    let (meta, state) = st.open_backup(master_password, bytes, backup_password).await?;
    let summary = BackupSummary {
        created_at: meta.created_at,
        includes_secrets: meta.includes_secrets,
        contexts: state.contexts.len(),
        inventories: state.inventories.len(),
        hosts: state.hosts.len(),
        profiles: state.profiles.len(),
        providers: state.providers.len(),
        known_hosts: state.known_hosts.len(),
    };
    if restore {
        st.restore_state(state, meta.includes_secrets).await?;
    }
    Ok(summary)
}

#[tauri::command]
pub async fn vault_reset(w: WebviewWindow, st: S<'_>, confirm: String) -> AppResult<()> {
    main_only(&w)?;
    if confirm != "RESET" {
        return Err(AppError::invalid("Type RESET to confirm."));
    }
    st.reset().await
}

#[tauri::command]
pub async fn activity(st: S<'_>) -> AppResult<()> {
    st.require_unlocked()?;
    st.touch();
    Ok(())
}

// ------------------------------------------------------------------ state view

#[derive(Serialize)]
pub struct ProviderView {
    #[serde(flatten)]
    inst: ProviderInstance,
    has_api_key: bool,
    has_master_password: bool,
    paired_databases: usize,
}

#[derive(Serialize)]
pub struct StateView {
    contexts: Vec<Context>,
    inventories: Vec<Inventory>,
    hosts: Vec<Host>,
    profiles: Vec<Profile>,
    providers: Vec<ProviderView>,
    known_hosts: Vec<KnownHostKey>,
    settings: Settings,
    recent: Vec<String>,
}

#[tauri::command]
pub async fn state_get(w: WebviewWindow, st: S<'_>) -> AppResult<StateView> {
    main_only(&w)?;
    st.read(|s| StateView {
        contexts: s.contexts.clone(),
        // The UI gets counts, not the address lists of source files.
        inventories: s
            .inventories
            .iter()
            .map(|i| {
                let mut i = i.clone();
                i.source_files.iter_mut().for_each(|f| f.addresses.clear());
                i.kept.clear();
                i
            })
            .collect(),
        hosts: s.hosts.clone(),
        profiles: s.profiles.clone(),
        providers: s
            .providers
            .iter()
            .map(|p| {
                let sec = s.provider_secrets.get(&p.id);
                ProviderView {
                    inst: p.clone(),
                    has_api_key: matches!(sec, Some(ProviderSecret::Bitwarden { client_id, client_secret, .. }) if !client_id.is_empty() && !client_secret.is_empty()),
                    has_master_password: matches!(sec, Some(ProviderSecret::Bitwarden { master_password: Some(_), .. })),
                    paired_databases: match sec {
                        Some(ProviderSecret::Keepass { associations }) => associations.len(),
                        _ => 0,
                    },
                }
            })
            .collect(),
        known_hosts: s.known_hosts.clone(),
        settings: s.settings.clone(),
        // Only items that still exist.
        recent: s
            .recent
            .iter()
            .filter(|r| match r.strip_prefix("p:") {
                Some(p) => s.profiles.iter().any(|x| x.id == p),
                None => s.hosts.iter().any(|h| &h.id == *r),
            })
            .cloned()
            .collect(),
    })
    .await
}

#[tauri::command]
pub async fn settings_update(w: WebviewWindow, st: S<'_>, settings: Settings) -> AppResult<()> {
    main_only(&w)?;
    settings.validate()?;
    st.mutate(|s| {
        s.settings = settings;
        Ok(())
    })
    .await
}

// ------------------------------------------------------------------ contexts & inventories

#[tauri::command]
pub async fn context_create(w: WebviewWindow, st: S<'_>, name: String) -> AppResult<String> {
    main_only(&w)?;
    let name = clean_name(&name, "context name")?;
    st.mutate(|s| {
        let id = new_id();
        s.contexts.push(Context { id: id.clone(), name, allowed_providers: None });
        Ok(id)
    })
    .await
}

#[tauri::command]
pub async fn context_update(
    w: WebviewWindow,
    st: S<'_>,
    id: String,
    name: String,
    allowed_providers: Option<Vec<String>>,
) -> AppResult<()> {
    main_only(&w)?;
    let name = clean_name(&name, "context name")?;
    st.mutate(|s| {
        if let Some(list) = &allowed_providers {
            if list.iter().any(|p| s.provider(p).is_none()) {
                return Err(AppError::invalid("Unknown password manager."));
            }
        }
        let c = s.contexts.iter_mut().find(|c| c.id == id).ok_or_else(|| AppError::NotFound("context".into()))?;
        c.name = name;
        c.allowed_providers = allowed_providers;
        Ok(())
    })
    .await
}

#[tauri::command]
pub async fn context_delete(w: WebviewWindow, st: S<'_>, id: String) -> AppResult<()> {
    main_only(&w)?;
    st.mutate(|s| {
        if s.inventories.iter().any(|i| i.context_id == id) || s.hosts.iter().any(|h| h.context_id == id) {
            return Err(AppError::invalid("Delete the inventories of this context first."));
        }
        s.contexts.retain(|c| c.id != id);
        Ok(())
    })
    .await
}

#[derive(Deserialize)]
pub struct ImportMeta {
    #[serde(default)]
    file_name: String,
    inventory_id: Option<String>,
    context_id: Option<String>,
    new_context_name: Option<String>,
    inventory_name: Option<String>,
    /// The file is the full new version of the inventory: report hosts no longer present.
    #[serde(default)]
    replace: bool,
}

#[derive(Serialize)]
pub struct MissingHost {
    host_id: String,
    address: String,
}

#[derive(Serialize)]
pub struct ImportReport {
    inventory_id: String,
    context_id: String,
    file_name: String,
    added: usize,
    already_present: usize,
    special: Vec<Special>,
    truncated: bool,
    missing: Vec<MissingHost>,
}

/// Import one text file (raw bytes in the request body; metadata JSON in a header).
/// The content is parsed as untrusted data and dropped; only addresses are kept.
#[tauri::command]
pub async fn inventory_import(w: WebviewWindow, st: S<'_>, request: Request<'_>) -> AppResult<ImportReport> {
    main_only(&w)?;
    st.require_unlocked()?;
    let meta_raw = request
        .headers()
        .get("x-import-meta")
        .and_then(|v| v.to_str().ok())
        .ok_or_else(|| AppError::invalid("Missing import metadata."))?;
    let meta_json = percent_decode(meta_raw).ok_or_else(|| AppError::invalid("Invalid import metadata."))?;
    let meta: ImportMeta = serde_json::from_str(&meta_json).map_err(|_| AppError::invalid("Invalid import metadata."))?;
    let file_name = clean_name(&meta.file_name, "file name")?;
    let InvokeBody::Raw(bytes) = request.body() else {
        return Err(AppError::invalid("Expected file content."));
    };
    let (limit, default_port) = st.read(|s| (s.settings.max_import_mib as usize * 1024 * 1024, s.settings.default_port)).await?;
    if bytes.len() > limit {
        return Err(AppError::invalid(format!("{file_name} is larger than the import limit ({} MiB).", limit / 1024 / 1024)));
    }
    let bytes = bytes.clone();
    let name = file_name.clone();
    let ex = tokio::task::spawn_blocking(move || crate::sources::extract_bytes(&name, &bytes))
        .await
        .map_err(|_| AppError::Other("internal error".into()))?
        .map_err(|e| AppError::invalid(format!("{file_name}: {e}")))?;
    let _ = default_port;
    // Pasted text / browser file: no path, so the addresses are "kept" in synced inventories.
    apply_import(&st, meta, file_name, ex, None).await
}

/// Import one file by path: the file becomes a synced source of the inventory.
#[tauri::command]
pub async fn inventory_import_path(w: WebviewWindow, st: S<'_>, path: String, meta: ImportMeta) -> AppResult<ImportReport> {
    main_only(&w)?;
    st.require_unlocked()?;
    let path = clean_path(&path).ok_or_else(|| AppError::invalid("Invalid file path."))?;
    let file_name = std::path::Path::new(&path)
        .file_name()
        .map(|n| n.to_string_lossy().to_string())
        .ok_or_else(|| AppError::invalid("Invalid file path."))?;
    let file_name = clean_name(&file_name, "file name")?;
    let limit = st.read(|s| s.settings.max_import_mib as usize * 1024 * 1024).await?;
    let (p2, n2) = (path.clone(), file_name.clone());
    let (ex, mtime, size) = tokio::task::spawn_blocking(move || {
        let r = crate::sources::read_file(&p2, limit)?;
        crate::sources::extract_bytes(&n2, &r.bytes).map(|ex| (ex, r.mtime, r.size)).map_err(|e| e.to_string())
    })
    .await
    .map_err(|_| AppError::Other("internal error".into()))?
    .map_err(|e| AppError::invalid(format!("{file_name}: {e}")))?;
    apply_import(&st, meta, file_name, ex, Some((path, mtime, size))).await
}

async fn apply_import(
    st: &AppState,
    meta: ImportMeta,
    file_name: String,
    ex: discovery::Extraction,
    source: Option<(String, u64, u64)>,
) -> AppResult<ImportReport> {
    let inv_name = opt_name(meta.inventory_name.clone(), "inventory name")?;
    let new_ctx = opt_name(meta.new_context_name.clone(), "context name")?;
    st.mutate(move |s| {
        let now = now_secs();
        // Context
        let context_id = if let Some(inv_id) = &meta.inventory_id {
            s.inventories.iter().find(|i| &i.id == inv_id).ok_or_else(|| AppError::NotFound("inventory".into()))?.context_id.clone()
        } else if let Some(cid) = &meta.context_id {
            s.context(cid).ok_or_else(|| AppError::NotFound("context".into()))?.id.clone()
        } else {
            let name = new_ctx.unwrap_or_else(|| "Default".into());
            match s.contexts.iter().find(|c| c.name == name) {
                Some(c) => c.id.clone(),
                None => {
                    let id = new_id();
                    s.contexts.push(Context { id: id.clone(), name, allowed_providers: None });
                    id
                }
            }
        };
        // Inventory
        let inventory_id = match &meta.inventory_id {
            Some(id) => id.clone(),
            None => {
                let id = new_id();
                s.inventories.push(Inventory {
                    id: id.clone(),
                    context_id: context_id.clone(),
                    name: inv_name.unwrap_or_else(|| file_name.clone()),
                    sources: vec![],
                    created_at: now,
                    updated_at: now,
                    source_files: vec![],
                    kept: vec![],
                });
                id
            }
        };
        let (added, present) = crate::sources::add_hosts(s, &context_id, &inventory_id, &ex.hosts);
        let missing = if meta.replace {
            s.hosts
                .iter()
                .filter(|h| h.inventory_ids.contains(&inventory_id) && !ex.hosts.contains(&h.address))
                .map(|h| MissingHost { host_id: h.id.clone(), address: h.address.clone() })
                .collect()
        } else {
            vec![]
        };
        let inv = s.inventories.iter_mut().find(|i| i.id == inventory_id).ok_or_else(|| AppError::NotFound("inventory".into()))?;
        if !inv.sources.contains(&file_name) {
            inv.sources.push(file_name.clone());
        }
        match source {
            Some((path, mtime, size)) => {
                let f = SourceFile {
                    id: new_id(),
                    path: path.clone(),
                    name: file_name.clone(),
                    ip_count: ex.hosts.len(),
                    addresses: ex.hosts.clone(),
                    last_sync: now,
                    mtime,
                    size,
                    error: None,
                };
                match inv.source_files.iter_mut().find(|x| x.path == path) {
                    Some(x) => *x = SourceFile { id: x.id.clone(), ..f },
                    None => inv.source_files.push(f),
                }
            }
            None => {
                for a in &ex.hosts {
                    if !inv.kept.contains(a) {
                        inv.kept.push(a.clone());
                    }
                }
            }
        }
        inv.updated_at = now;
        crate::sources::recompute_missing(s, &inventory_id);
        Ok(ImportReport {
            inventory_id,
            context_id,
            file_name,
            added,
            already_present: present,
            special: ex.special,
            truncated: ex.truncated,
            missing,
        })
    })
    .await
}

#[tauri::command]
pub async fn source_sync(w: WebviewWindow, st: S<'_>, inventory_id: String, source_id: String) -> AppResult<crate::sources::SyncReport> {
    main_only(&w)?;
    st.require_unlocked()?;
    crate::sources::sync_source(&st, &inventory_id, &source_id).await
}

/// Stop syncing a file. Its hosts stay (now "kept"); delete the inventory to remove them.
#[tauri::command]
pub async fn source_remove(w: WebviewWindow, st: S<'_>, inventory_id: String, source_id: String) -> AppResult<()> {
    main_only(&w)?;
    st.mutate(|s| {
        let inv = s.inventories.iter_mut().find(|i| i.id == inventory_id).ok_or_else(|| AppError::NotFound("inventory".into()))?;
        if let Some(pos) = inv.source_files.iter().position(|f| f.id == source_id) {
            let f = inv.source_files.remove(pos);
            for a in f.addresses {
                if !inv.kept.contains(&a) {
                    inv.kept.push(a);
                }
            }
        }
        crate::sources::recompute_missing(s, &inventory_id);
        Ok(())
    })
    .await
}

/// Review of hosts no longer in their source files: keep them (no longer flagged).
#[tauri::command]
pub async fn hosts_keep(w: WebviewWindow, st: S<'_>, host_ids: Vec<String>) -> AppResult<()> {
    main_only(&w)?;
    st.mutate(|s| {
        let targets: Vec<(String, Vec<String>)> =
            s.hosts.iter().filter(|h| host_ids.contains(&h.id)).map(|h| (h.address.clone(), h.inventory_ids.clone())).collect();
        for (addr, invs) in targets {
            for inv in s.inventories.iter_mut().filter(|i| invs.contains(&i.id)) {
                if !inv.kept.contains(&addr) {
                    inv.kept.push(addr.clone());
                }
            }
        }
        for h in s.hosts.iter_mut().filter(|h| host_ids.contains(&h.id)) {
            h.missing = false;
        }
        Ok(())
    })
    .await
}

fn percent_decode(s: &str) -> Option<String> {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' {
            let h = std::str::from_utf8(b.get(i + 1..i + 3)?).ok()?;
            out.push(u8::from_str_radix(h, 16).ok()?);
            i += 3;
        } else {
            out.push(b[i]);
            i += 1;
        }
    }
    String::from_utf8(out).ok()
}

#[tauri::command]
pub async fn inventory_rename(w: WebviewWindow, st: S<'_>, id: String, name: String) -> AppResult<()> {
    main_only(&w)?;
    let name = clean_name(&name, "inventory name")?;
    st.mutate(|s| {
        s.inventories.iter_mut().find(|i| i.id == id).ok_or_else(|| AppError::NotFound("inventory".into()))?.name = name;
        Ok(())
    })
    .await
}

fn detach_hosts(s: &mut crate::model::State, inventory_id: &str, host_ids: Option<&[String]>) {
    for h in s.hosts.iter_mut() {
        if host_ids.is_none_or(|ids| ids.contains(&h.id)) {
            h.inventory_ids.retain(|i| i != inventory_id);
        }
    }
    // Hosts that belonged only to this inventory are removed with their associations.
    s.hosts.retain(|h| !h.inventory_ids.is_empty());
}

#[tauri::command]
pub async fn inventory_delete(w: WebviewWindow, st: S<'_>, id: String) -> AppResult<()> {
    main_only(&w)?;
    st.mutate(|s| {
        detach_hosts(s, &id, None);
        s.inventories.retain(|i| i.id != id);
        // Manual connections placed in this list go back to "Manual connections".
        for p in s.profiles.iter_mut().filter(|p| p.list_id.as_deref() == Some(id.as_str())) {
            p.list_id = None;
        }
        Ok(())
    })
    .await
}

#[tauri::command]
pub async fn inventory_remove_hosts(w: WebviewWindow, st: S<'_>, inventory_id: String, host_ids: Vec<String>) -> AppResult<()> {
    main_only(&w)?;
    st.mutate(|s| {
        detach_hosts(s, &inventory_id, Some(&host_ids));
        Ok(())
    })
    .await
}

// ------------------------------------------------------------------ hosts

#[derive(Deserialize)]
pub struct HostPatch {
    port: u16,
    hostname: Option<String>,
    label: Option<String>,
    username: Option<String>,
    sudo: SudoConfig,
    /// Absent = keep; null = forget; value = set.
    #[serde(default, deserialize_with = "double_option")]
    login_key: Option<Option<LoginKey>>,
}

/// Distinguishes an absent field (None) from an explicit null (Some(None)).
fn double_option<'de, D, T>(d: D) -> Result<Option<Option<T>>, D::Error>
where
    D: serde::Deserializer<'de>,
    T: Deserialize<'de>,
{
    Ok(Some(Option::deserialize(d)?))
}

fn clean_login_key(k: Option<LoginKey>) -> AppResult<Option<LoginKey>> {
    Ok(match k {
        Some(LoginKey::File { path, passphrase_ref }) => {
            let path = clean_path(&path).ok_or_else(|| AppError::invalid("Select a private key file."))?;
            Some(LoginKey::File { path, passphrase_ref })
        }
        other => other,
    })
}

#[tauri::command]
pub async fn host_update(w: WebviewWindow, st: S<'_>, host_id: String, patch: HostPatch) -> AppResult<()> {
    main_only(&w)?;
    if patch.port == 0 {
        return Err(AppError::invalid("Invalid port."));
    }
    let hostname = match patch.hostname.filter(|h| !h.trim().is_empty()) {
        Some(h) => Some(normalize_address(&h)?),
        None => None,
    };
    let username = patch.username.map(|u| u.trim().to_string()).filter(|u| !u.is_empty());
    if let Some(u) = &username {
        validate_username(u)?;
    }
    let label = opt_name(patch.label, "label")?;
    let login_key = match patch.login_key {
        Some(k) => Some(clean_login_key(k)?),
        None => None,
    };
    st.mutate(|s| {
        if let SudoSource::ProviderRef { provider_id, .. } = &patch.sudo.source {
            if s.provider(provider_id).is_none() {
                return Err(AppError::invalid("Unknown password manager."));
            }
        }
        let h = s.host(&host_id)?.clone();
        if s.hosts.iter().any(|o| o.id != h.id && o.context_id == h.context_id && o.address == h.address && o.port == patch.port) {
            return Err(AppError::invalid("This host/port already exists in this context."));
        }
        let h = s.host_mut(&host_id)?;
        h.port = patch.port;
        h.hostname = hostname;
        h.label = label;
        h.username = username;
        h.sudo = patch.sudo;
        if let Some(k) = login_key {
            h.login_key = k;
        }
        Ok(())
    })
    .await
}

/// Remember the sudo choice made in the connection dialog (explicit user opt-in).
#[tauri::command]
pub async fn host_set_sudo(w: WebviewWindow, st: S<'_>, host_id: String, sudo: SudoConfig) -> AppResult<()> {
    main_only(&w)?;
    st.mutate(|s| {
        if let SudoSource::ProviderRef { provider_id, .. } = &sudo.source {
            if s.provider(provider_id).is_none() {
                return Err(AppError::invalid("Unknown password manager."));
            }
        }
        s.host_mut(&host_id)?.sudo = sudo;
        Ok(())
    })
    .await
}

#[tauri::command]
pub async fn host_remove(w: WebviewWindow, st: S<'_>, host_id: String) -> AppResult<()> {
    main_only(&w)?;
    st.mutate(|s| {
        s.hosts.retain(|h| h.id != host_id);
        Ok(())
    })
    .await
}

#[tauri::command]
pub async fn host_clear_associations(w: WebviewWindow, st: S<'_>, host_id: String) -> AppResult<()> {
    main_only(&w)?;
    st.mutate(|s| {
        let h = s.host_mut(&host_id)?;
        h.associations.clear();
        h.preferred_reference = None;
        Ok(())
    })
    .await
}

#[tauri::command]
pub async fn association_confirm(
    w: WebviewWindow,
    st: S<'_>,
    host_id: String,
    provider_id: String,
    credential_ref: String,
    title: Option<String>,
    remember: Option<bool>,
) -> AppResult<()> {
    main_only(&w)?;
    // Display name only: no control characters, bounded length.
    let title = title
        .map(|t| t.chars().filter(|c| !c.is_control()).take(120).collect::<String>().trim().to_string())
        .filter(|t| !t.is_empty());
    st.mutate(|s| {
        let allowed = s.allowed_providers(Some(&s.host(&host_id)?.context_id));
        if !allowed.contains(&provider_id) {
            return Err(AppError::invalid("This password manager is not allowed for this context."));
        }
        let h = s.host_mut(&host_id)?;
        match h.associations.iter_mut().find(|a| a.provider_instance_id == provider_id && a.credential_ref == credential_ref) {
            Some(a) => {
                a.status = AssociationStatus::Confirmed;
                a.last_verified_at = Some(now_secs());
            }
            None => h.associations.push(Association {
                provider_instance_id: provider_id.clone(),
                credential_ref: credential_ref.clone(),
                status: AssociationStatus::Confirmed,
                last_verified_at: Some(now_secs()),
            }),
        }
        // Remembered choice: next connections use it directly (falls back to the search if it fails).
        if remember.unwrap_or(true) {
            h.preferred_reference = Some(CredentialRef { provider_id, credential_ref });
        }
        if title.is_some() {
            h.entry_title = title;
        }
        Ok(())
    })
    .await
}

// ------------------------------------------------------------------ credential search

#[derive(Deserialize, Clone, Copy, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum SearchScope {
    /// Only providers where this host already has usable associations (fallback: all allowed).
    Associated,
    /// Explicit search in every allowed provider.
    AllAllowed,
}

#[derive(Serialize)]
pub struct CandidateView {
    #[serde(flatten)]
    candidate: Candidate,
    associated: bool,
    confirmed: bool,
    preferred: bool,
}

#[derive(Serialize)]
pub struct ProviderResult {
    provider_id: String,
    provider_name: String,
    kind: ProviderKind,
    state: ProviderState,
    complete: bool,
    skipped: bool,
    message: Option<String>,
    action: Option<ProviderAction>,
    candidates: Vec<CandidateView>,
}

#[derive(Serialize)]
pub struct SearchResult {
    scope_used: &'static str,
    complete: bool,
    results: Vec<ProviderResult>,
    /// Associations that the queried providers did not return this time.
    missing_associations: usize,
}

#[derive(Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum SearchTarget {
    Host { host_id: String },
    Address { address: String, context_id: Option<String> },
}

/// Spec §4.1 algorithm: query only associated providers when known; otherwise every
/// allowed provider. Never widens scope silently; partial results are flagged.
#[tauri::command]
pub async fn credentials_search(
    w: WebviewWindow,
    st: S<'_>,
    target: SearchTarget,
    scope: SearchScope,
    skip: Vec<String>,
) -> AppResult<SearchResult> {
    main_only(&w)?;
    let epoch = st.epoch();
    let (host, address, allowed, names) = st
        .read(|s| -> AppResult<_> {
            let (host, address, ctx) = match &target {
                SearchTarget::Host { host_id } => {
                    let h = s.host(host_id)?.clone();
                    let a = h.address.clone();
                    let c = h.context_id.clone();
                    (Some(h), a, Some(c))
                }
                SearchTarget::Address { address, context_id } => (None, normalize_address(address)?, context_id.clone()),
            };
            let allowed = s.allowed_providers(ctx.as_deref());
            let names: std::collections::HashMap<String, (String, ProviderKind)> =
                s.providers.iter().map(|p| (p.id.clone(), (p.name.clone(), p.kind))).collect();
            Ok((host, address, allowed, names))
        })
        .await??;

    let associated: Vec<String> = host
        .as_ref()
        .map(|h| {
            let mut v: Vec<String> = h
                .associations
                .iter()
                .filter(|a| a.is_usable() && allowed.contains(&a.provider_instance_id))
                .map(|a| a.provider_instance_id.clone())
                .collect();
            v.dedup();
            v
        })
        .unwrap_or_default();
    let (scope_used, targets) = if scope == SearchScope::Associated && !associated.is_empty() {
        ("associated", associated)
    } else {
        ("all_allowed", allowed.clone())
    };

    let query = crate::providers::HostQuery { address: address.clone(), port: host.as_ref().map(|h| h.port).unwrap_or(22) };
    let mut set = tokio::task::JoinSet::new();
    let mut results = Vec::new();
    for pid in &targets {
        let (name, kind) = names.get(pid).cloned().unwrap_or_else(|| ("?".into(), ProviderKind::Keepassxc));
        if skip.contains(pid) {
            results.push(ProviderResult {
                provider_id: pid.clone(),
                provider_name: name,
                kind,
                state: ProviderState::Cancelled,
                complete: false,
                skipped: true,
                message: Some("Skipped by you: this search is incomplete.".into()),
                action: None,
                candidates: vec![],
            });
            continue;
        }
        let p = st.provider(pid).await?;
        let q = query.clone();
        let pid = pid.clone();
        set.spawn(async move {
            let out = tokio::time::timeout(std::time::Duration::from_secs(150), p.search(&q))
                .await
                .unwrap_or_else(|_| crate::providers::SearchOutcome::not_ready(ProviderState::Error, "Timed out.", Some(ProviderAction::Retry)));
            (pid, name, kind, out)
        });
    }
    let mut outcomes = Vec::new();
    while let Some(r) = set.join_next().await {
        if let Ok(x) = r {
            outcomes.push(x);
        }
    }
    if st.epoch() != epoch || !st.is_unlocked() {
        return Err(AppError::Locked);
    }

    // Persist references found (all of them, not just the chosen one: A11).
    let mut missing = 0;
    if let Some(h) = &host {
        let found: Vec<(String, String, bool)> = outcomes
            .iter()
            .flat_map(|(pid, _, _, o)| o.candidates.iter().map(move |c| (pid.clone(), c.credential_ref.clone(), o.complete)))
            .collect();
        let complete_ready: Vec<String> =
            outcomes.iter().filter(|(_, _, _, o)| o.complete && o.state == ProviderState::Ready).map(|(p, ..)| p.clone()).collect();
        let hid = h.id.clone();
        missing = st
            .mutate(|s| {
                let h = s.host_mut(&hid)?;
                let now = now_secs();
                for (pid, cref, _) in &found {
                    match h.associations.iter_mut().find(|a| &a.provider_instance_id == pid && &a.credential_ref == cref) {
                        Some(a) => {
                            if a.status != AssociationStatus::Confirmed {
                                a.status = AssociationStatus::Found;
                            }
                            a.last_verified_at = Some(now);
                        }
                        None => h.associations.push(Association {
                            provider_instance_id: pid.clone(),
                            credential_ref: cref.clone(),
                            status: AssociationStatus::Found,
                            last_verified_at: Some(now),
                        }),
                    }
                }
                // Associated refs not returned by a provider that answered completely are
                // flagged NotMatching (never deleted; the user decides).
                let mut missing = 0;
                for a in h.associations.iter_mut() {
                    if complete_ready.contains(&a.provider_instance_id)
                        && a.is_usable()
                        && !found.iter().any(|(p, c, _)| p == &a.provider_instance_id && c == &a.credential_ref)
                    {
                        a.status = AssociationStatus::NotMatching;
                        missing += 1;
                    }
                }
                Ok(missing)
            })
            .await?;
    }
    let host_now = match &host {
        Some(h) => Some(st.read(|s| s.host(&h.id).cloned()).await??),
        None => None,
    };
    for (pid, name, kind, o) in outcomes {
        let candidates = o
            .candidates
            .into_iter()
            .map(|c| {
                let a = host_now
                    .as_ref()
                    .and_then(|h| h.associations.iter().find(|a| a.provider_instance_id == pid && a.credential_ref == c.credential_ref));
                let preferred = host_now
                    .as_ref()
                    .and_then(|h| h.preferred_reference.as_ref())
                    .is_some_and(|r| r.provider_id == pid && r.credential_ref == c.credential_ref);
                CandidateView {
                    associated: a.is_some(),
                    confirmed: a.is_some_and(|a| a.status == AssociationStatus::Confirmed),
                    preferred,
                    candidate: c,
                }
            })
            .collect();
        results.push(ProviderResult {
            provider_id: pid,
            provider_name: name,
            kind,
            state: o.state,
            complete: o.complete,
            skipped: false,
            message: o.message,
            action: o.action,
            candidates,
        });
    }
    results.sort_by(|a, b| a.provider_name.cmp(&b.provider_name));
    let complete = scope_used == "all_allowed" && results.iter().all(|r| r.complete);
    Ok(SearchResult { scope_used, complete, results, missing_associations: missing })
}

// ------------------------------------------------------------------ providers

#[derive(Deserialize)]
pub struct ProviderInput {
    id: Option<String>,
    kind: ProviderKind,
    name: String,
    enabled: bool,
    endpoint: Option<String>,
    server_url: Option<String>,
    cli_path: Option<String>,
    #[serde(default)]
    ca_cert_path: Option<String>,
    #[serde(default = "yes")]
    use_system_ca: bool,
    #[serde(default)]
    remember_master_password: bool,
    /// Bitwarden personal API key; `None`/empty keeps the stored value.
    client_id: Option<String>,
    client_secret: Option<String>,
}

fn yes() -> bool {
    true
}

#[tauri::command]
pub async fn provider_save(w: WebviewWindow, st: S<'_>, input: ProviderInput) -> AppResult<String> {
    main_only(&w)?;
    let name = clean_name(&input.name, "name")?;
    let trim = |o: Option<String>| o.and_then(|x| clean_path(&x));
    let mut inst_tmp = ProviderInstance {
        id: input.id.clone().unwrap_or_default(),
        kind: input.kind,
        name,
        enabled: input.enabled,
        endpoint: trim(input.endpoint),
        server_url: trim(input.server_url),
        cli_path: trim(input.cli_path),
        ca_cert_path: trim(input.ca_cert_path),
        use_system_ca: input.use_system_ca,
        remember_master_password: input.remember_master_password && input.kind == ProviderKind::Bitwarden,
    };
    inst_tmp.normalize();
    // Static validation through the connector itself.
    crate::providers::build(&inst_tmp, None, &st.runtime_dir())
        .validate_config()
        .map_err(AppError::Invalid)?;
    let client_id = trim(input.client_id).map(Sensitive::new);
    let client_secret = trim(input.client_secret).map(Sensitive::new);
    let mut server_changed = false;
    let id = st
        .mutate(|s| {
            let id = match &input.id {
                Some(id) => {
                    let p = s.providers.iter_mut().find(|p| &p.id == id).ok_or_else(|| AppError::NotFound("password manager".into()))?;
                    if p.kind != inst_tmp.kind {
                        return Err(AppError::invalid("The type of a password manager cannot be changed."));
                    }
                    server_changed = p.server_url != inst_tmp.server_url;
                    *p = ProviderInstance { id: id.clone(), ..inst_tmp.clone() };
                    id.clone()
                }
                None => {
                    let id = new_id();
                    s.providers.push(ProviderInstance { id: id.clone(), ..inst_tmp.clone() });
                    id
                }
            };
            if inst_tmp.kind == ProviderKind::Bitwarden {
                // A different server never receives the API key / master password stored for the
                // previous one: they must be entered again.
                if server_changed {
                    s.provider_secrets.remove(&id);
                }
                let (old_id, old_sec, old_master) = match s.provider_secrets.get(&id) {
                    Some(ProviderSecret::Bitwarden { client_id, client_secret, master_password }) => {
                        (Some(client_id.clone()), Some(client_secret.clone()), master_password.clone())
                    }
                    _ => (None, None, None),
                };
                // Turning "remember" off deletes the stored master password.
                let master = old_master.filter(|_| inst_tmp.remember_master_password);
                if let (Some(cid), Some(cs)) = (client_id.or(old_id), client_secret.or(old_sec)) {
                    if !cid.expose().starts_with("user.") {
                        return Err(AppError::invalid(
                            "Use a *personal* API key (client_id starts with \"user.\"), not an organization key.",
                        ));
                    }
                    s.provider_secrets
                        .insert(id.clone(), ProviderSecret::Bitwarden { client_id: cid, client_secret: cs, master_password: master });
                }
            }
            Ok(id)
        })
        .await?;
    st.rebuild_provider(&id).await?;
    Ok(id)
}

#[tauri::command]
pub async fn provider_delete(w: WebviewWindow, st: S<'_>, id: String) -> AppResult<()> {
    main_only(&w)?;
    st.mutate(|s| {
        s.providers.retain(|p| p.id != id);
        s.provider_secrets.remove(&id);
        for h in s.hosts.iter_mut() {
            for a in h.associations.iter_mut().filter(|a| a.provider_instance_id == id) {
                a.status = AssociationStatus::ProviderRemoved;
            }
            if h.preferred_reference.as_ref().is_some_and(|r| r.provider_id == id) {
                h.preferred_reference = None;
            }
        }
        for c in s.contexts.iter_mut() {
            if let Some(list) = c.allowed_providers.as_mut() {
                list.retain(|p| p != &id);
            }
        }
        Ok(())
    })
    .await?;
    st.rebuild_provider(&id).await
}

#[tauri::command]
pub async fn provider_forget_pairing(w: WebviewWindow, st: S<'_>, id: String) -> AppResult<()> {
    main_only(&w)?;
    st.mutate(|s| {
        s.provider_secrets.remove(&id);
        Ok(())
    })
    .await?;
    st.rebuild_provider(&id).await
}

#[derive(Serialize)]
pub struct ProviderStatusView {
    state: ProviderState,
    message: Option<String>,
    action: Option<ProviderAction>,
}

#[tauri::command]
pub async fn provider_status(w: WebviewWindow, st: S<'_>, id: String) -> AppResult<ProviderStatusView> {
    main_only(&w)?;
    let p = st.provider(&id).await?;
    let (state, message, action) = p.status().await;
    Ok(ProviderStatusView { state, message, action })
}

/// Pair (KeePass) or unlock (Bitwarden: master password typed by the user, never stored).
#[tauri::command]
pub async fn provider_authenticate(w: WebviewWindow, st: S<'_>, id: String, password: Option<String>) -> AppResult<ProviderStatusView> {
    main_only(&w)?;
    let p = st.provider(&id).await?;
    let epoch = st.epoch();
    let input = match password {
        Some(pw) => AuthInput::MasterPassword(Sensitive::new(pw)),
        None => AuthInput::None,
    };
    let out = p.authenticate(input).await;
    if st.epoch() != epoch {
        p.lock().await;
        return Err(AppError::Locked);
    }
    if let Some(sec) = out.updated_secret {
        st.mutate(|s| {
            s.provider_secrets.insert(id.clone(), sec);
            Ok(())
        })
        .await?;
    }
    Ok(ProviderStatusView { state: out.state, message: out.message, action: None })
}

#[tauri::command]
pub async fn provider_lock(w: WebviewWindow, st: S<'_>, id: String) -> AppResult<()> {
    main_only(&w)?;
    st.provider(&id).await?.lock().await;
    Ok(())
}

// ------------------------------------------------------------------ profiles

#[derive(Deserialize)]
pub struct ProfileInput {
    id: Option<String>,
    name: String,
    context_id: Option<String>,
    address: String,
    port: u16,
    username: String,
    auth: ProfileAuth,
    sudo: SudoConfig,
    /// Absent = keep the stored value; null = forget.
    #[serde(default, deserialize_with = "double_option")]
    login_key: Option<Option<LoginKey>>,
    /// Sidebar list (inventory id); None = "Manual connections".
    #[serde(default)]
    list_id: Option<String>,
    /// Create a new list with this name and put the connection in it.
    #[serde(default)]
    new_list_name: Option<String>,
}

#[tauri::command]
pub async fn profile_save(w: WebviewWindow, st: S<'_>, input: ProfileInput) -> AppResult<String> {
    main_only(&w)?;
    let name = clean_name(&input.name, "name")?;
    let address = normalize_address(&input.address)?;
    let username = input.username.trim().to_string();
    // The username may come from the password-manager entry.
    let from_entry = matches!(input.auth, ProfileAuth::Search | ProfileAuth::ProviderRef { .. });
    if !(username.is_empty() && from_entry) {
        validate_username(&username)?;
    }
    if input.port == 0 {
        return Err(AppError::invalid("Invalid port."));
    }
    let mut input = input;
    let new_list_name = opt_name(input.new_list_name.take(), "list name")?;
    let login_key = match input.login_key.take() {
        Some(k) => Some(clean_login_key(k)?),
        None => None,
    };
    if let ProfileAuth::KeyFile { path, .. } = &mut input.auth {
        *path = clean_path(path).unwrap_or_default();
        if path.is_empty() || path.chars().any(|c| c.is_control()) {
            return Err(AppError::invalid("Select a private key file."));
        }
    }
    st.mutate(|s| {
        if let Some(c) = &input.context_id {
            if s.context(c).is_none() {
                return Err(AppError::NotFound("context".into()));
            }
        }
        for pid in [
            match &input.auth {
                ProfileAuth::ProviderRef { provider_id, .. } => Some(provider_id),
                _ => None,
            },
            match &input.sudo.source {
                SudoSource::ProviderRef { provider_id, .. } => Some(provider_id),
                _ => None,
            },
        ]
        .into_iter()
        .flatten()
        {
            if s.provider(pid).is_none() {
                return Err(AppError::invalid("Unknown password manager."));
            }
        }
        // List: an existing inventory (the connection takes its context) or a new list.
        let mut context_id = input.context_id.clone();
        let list_id = if let Some(n) = &new_list_name {
            let ctx = match &context_id {
                Some(c) => c.clone(),
                None => match s.contexts.iter().find(|c| c.name == "Default") {
                    Some(c) => c.id.clone(),
                    None => {
                        let id = new_id();
                        s.contexts.push(Context { id: id.clone(), name: "Default".into(), allowed_providers: None });
                        id
                    }
                },
            };
            let id = match s.inventories.iter().find(|i| i.context_id == ctx && &i.name == n) {
                Some(i) => i.id.clone(),
                None => {
                    let id = new_id();
                    let now = now_secs();
                    s.inventories.push(Inventory {
                        id: id.clone(),
                        context_id: ctx.clone(),
                        name: n.clone(),
                        sources: vec![],
                        created_at: now,
                        updated_at: now,
                        source_files: vec![],
                        kept: vec![],
                    });
                    id
                }
            };
            context_id = Some(ctx);
            Some(id)
        } else if let Some(l) = &input.list_id {
            let inv = s.inventories.iter().find(|i| &i.id == l).ok_or_else(|| AppError::NotFound("list".into()))?;
            context_id = Some(inv.context_id.clone());
            Some(l.clone())
        } else {
            None
        };
        let p = Profile {
            list_id,
            id: input.id.clone().unwrap_or_else(new_id),
            name,
            context_id,
            address,
            port: input.port,
            username,
            auth: input.auth.clone(),
            sudo: input.sudo.clone(),
            login_key: match &login_key {
                Some(k) => k.clone(),
                None => input.id.as_ref().and_then(|id| s.profiles.iter().find(|x| &x.id == id)).and_then(|x| x.login_key.clone()),
            },
        };
        let id = p.id.clone();
        match s.profiles.iter_mut().find(|x| x.id == id) {
            Some(x) => *x = p,
            None if input.id.is_some() => return Err(AppError::NotFound("connection".into())),
            None => s.profiles.push(p),
        }
        Ok(id)
    })
    .await
}

#[tauri::command]
pub async fn profile_duplicate(w: WebviewWindow, st: S<'_>, id: String) -> AppResult<String> {
    main_only(&w)?;
    st.mutate(|s| {
        let mut p = s.profile(&id)?.clone();
        p.id = new_id();
        p.name = format!("{} (copy)", p.name).chars().take(120).collect();
        let nid = p.id.clone();
        s.profiles.push(p);
        Ok(nid)
    })
    .await
}

#[tauri::command]
pub async fn profile_delete(w: WebviewWindow, st: S<'_>, id: String) -> AppResult<()> {
    main_only(&w)?;
    st.mutate(|s| {
        s.profiles.retain(|p| p.id != id);
        Ok(())
    })
    .await
}

#[tauri::command]
pub async fn known_host_remove(w: WebviewWindow, st: S<'_>, scope: String, host: String, port: u16) -> AppResult<()> {
    main_only(&w)?;
    st.mutate(|s| {
        s.known_hosts.retain(|k| !(k.scope == scope && k.host == host && k.port == port));
        Ok(())
    })
    .await
}

#[tauri::command]
pub async fn agent_identities(w: WebviewWindow, st: S<'_>) -> AppResult<Vec<connect::AgentIdentityView>> {
    main_only(&w)?;
    st.require_unlocked()?;
    connect::agent_identities().await.map(|v| v.into_iter().map(|(_, v)| v).collect()).map_err(AppError::Other)
}

// ------------------------------------------------------------------ SSH

#[tauri::command]
pub async fn connect_start(w: WebviewWindow, st: S<'_>, request: ConnectRequest, on_event: Channel<ConnectEvent>) -> AppResult<String> {
    main_only(&w)?;
    st.require_unlocked()?;
    let id = new_id();
    let ctx = Arc::new(Ctx { app: st.inner().clone(), events: on_event, epoch: st.epoch() });
    let app = st.inner().clone();
    let cid = id.clone();
    let h = tokio::spawn(async move {
        connect::run(ctx, request).await;
        app.connects.lock().unwrap_or_else(|e| e.into_inner()).remove(&cid);
    });
    st.connects.lock().unwrap_or_else(|e| e.into_inner()).insert(id.clone(), h.abort_handle());
    Ok(id)
}

#[tauri::command]
pub async fn connect_respond(w: WebviewWindow, st: S<'_>, request_id: String, response: ConnectResponse) -> AppResult<()> {
    main_only(&w)?;
    st.require_unlocked()?;
    let tx = st.pending.lock().unwrap_or_else(|e| e.into_inner()).remove(&request_id);
    match tx {
        Some(tx) => {
            let _ = tx.send(response);
            Ok(())
        }
        None => Err(AppError::NotFound("request".into())),
    }
}

#[tauri::command]
pub async fn connect_cancel(w: WebviewWindow, st: S<'_>, connect_id: String) -> AppResult<()> {
    main_only(&w)?;
    if let Some(h) = st.connects.lock().unwrap_or_else(|e| e.into_inner()).remove(&connect_id) {
        h.abort();
    }
    Ok(())
}

#[tauri::command]
pub async fn session_attach(w: WebviewWindow, st: S<'_>, session_id: String, on_event: Channel<TermEvent>) -> AppResult<()> {
    st.require_unlocked()?;
    session_window_ok(&st, &w, &session_id)?;
    st.sessions.attach(&session_id, on_event, w.label().to_string())
}

#[tauri::command]
pub async fn session_input(w: WebviewWindow, st: S<'_>, session_id: String, data: String) -> AppResult<()> {
    st.require_unlocked()?;
    session_window_ok(&st, &w, &session_id)?;
    st.touch(); // typing in a terminal is user activity
    if data.len() > 1024 * 1024 {
        return Err(AppError::invalid("Paste too large."));
    }
    st.sessions.get(&session_id)?.send(data.as_bytes()).await
}

#[tauri::command]
pub async fn session_resize(w: WebviewWindow, st: S<'_>, session_id: String, cols: u32, rows: u32) -> AppResult<()> {
    st.require_unlocked()?;
    session_window_ok(&st, &w, &session_id)?;
    st.sessions.resize(&session_id, cols, rows).await
}

#[tauri::command]
pub async fn session_close(w: WebviewWindow, st: S<'_>, session_id: String) -> AppResult<()> {
    st.require_unlocked()?;
    session_window_ok(&st, &w, &session_id)?;
    st.sessions.close(&session_id).await
}

#[tauri::command]
pub async fn session_list(w: WebviewWindow, st: S<'_>) -> AppResult<Vec<SessionInfo>> {
    main_only(&w)?;
    st.require_unlocked()?;
    Ok(st.sessions.list())
}

// ------------------------------------------------------------------ windows

#[tauri::command]
pub async fn window_detach(app: AppHandle, w: WebviewWindow, st: S<'_>, session_id: String, title: String) -> AppResult<()> {
    main_only(&w)?;
    st.require_unlocked()?;
    st.sessions.get(&session_id)?;
    let label = format!("term-{}", &uuid::Uuid::new_v4().simple().to_string()[..12]);
    st.detached.lock().unwrap_or_else(|e| e.into_inner()).insert(label.clone(), session_id);
    let title: String = title.chars().filter(|c| !c.is_control()).take(120).collect();
    let res = tauri::WebviewWindowBuilder::new(&app, &label, tauri::WebviewUrl::App("index.html".into()))
        .title(format!("{title} - SSH Client"))
        .inner_size(960.0, 600.0)
        .min_inner_size(400.0, 240.0)
        .build();
    match res {
        Err(_) => {
            st.detached.lock().unwrap_or_else(|e| e.into_inner()).remove(&label);
            Err(AppError::Other("Could not open a new window.".into()))
        }
        // Locked while the window was being created: close it (the lock already ran).
        Ok(win) if !st.is_unlocked() => {
            let _ = win.destroy();
            Err(AppError::Locked)
        }
        Ok(_) => Ok(()),
    }
}

/// A detached terminal / SFTP window closes itself (they have no window permissions of their
/// own, so they can never close another window).
#[tauri::command]
pub async fn window_close_self(w: WebviewWindow) -> AppResult<()> {
    if w.label() == MAIN {
        return Err(AppError::Forbidden);
    }
    w.destroy().map_err(|_| AppError::Other("Could not close the window.".into()))
}

/// Called by a detached window to learn which session it shows.
#[tauri::command]
pub async fn window_session(w: WebviewWindow, st: S<'_>) -> AppResult<Option<String>> {
    if w.label() == MAIN {
        return Ok(None);
    }
    st.require_unlocked()?;
    Ok(st.detached.lock().unwrap_or_else(|e| e.into_inner()).get(w.label()).cloned())
}

#[derive(Serialize, Clone)]
pub struct ReattachEvent {
    session_id: String,
}

/// Detached window -> back into a main-window tab (session untouched).
#[tauri::command]
pub async fn window_reattach(app: AppHandle, w: WebviewWindow, st: S<'_>) -> AppResult<()> {
    let sid = st.detached.lock().unwrap_or_else(|e| e.into_inner()).remove(w.label());
    if let Some(sid) = sid {
        st.sessions.detach_window(w.label());
        let _ = app.emit_to(MAIN, "session-reattach", ReattachEvent { session_id: sid });
    }
    // destroy(): no close-requested event, so the "disconnect?" prompt is not shown.
    let _ = w.destroy();
    Ok(())
}

// ------------------------------------------------------------------ password on request (Ctrl+Shift+P)

#[derive(Serialize)]
pub struct PasswordCandidate {
    provider_id: String,
    credential_ref: String,
    title: String,
    username: Option<String>,
    used_for_login: bool,
}

/// Entries that can be sent to a password prompt of this session: the login entry first, then
/// entries found for the host in the allowed managers that already know it.
#[derive(Serialize)]
pub struct PasswordCandidates {
    /// The password prompt currently shown (None: no prompt detected, sending will be refused).
    prompt: Option<String>,
    candidates: Vec<PasswordCandidate>,
}

#[tauri::command]
pub async fn session_password_candidates(w: WebviewWindow, st: S<'_>, session_id: String) -> AppResult<PasswordCandidates> {
    st.require_unlocked()?;
    session_window_ok(&st, &w, &session_id)?;
    let s = st.sessions.get(&session_id)?;
    let meta = s.meta.clone();
    let query = crate::providers::HostQuery { address: meta.address.clone(), port: meta.port };
    let mut out: Vec<PasswordCandidate> = Vec::new();
    let mut providers: Vec<String> = Vec::new();
    // Managers already used for this host first, then the other managers allowed for it.
    for pid in meta.refs.iter().map(|r| &r.provider_id).chain(meta.allowed.iter()) {
        if meta.allowed.contains(pid) && !providers.contains(pid) {
            providers.push(pid.clone());
        }
    }
    for pid in providers {
        let Ok(p) = st.provider(&pid).await else { continue };
        let res = tokio::time::timeout(std::time::Duration::from_secs(60), p.search(&query)).await;
        if let Ok(o) = res {
            for c in o.candidates {
                let r = CredentialRef { provider_id: pid.clone(), credential_ref: c.credential_ref.clone() };
                out.push(PasswordCandidate {
                    used_for_login: meta.refs.first() == Some(&r),
                    provider_id: pid.clone(),
                    credential_ref: c.credential_ref,
                    title: c.title,
                    username: c.username,
                });
            }
        }
    }
    // The login entry is offered even if the search could not list it.
    if let Some(first) = meta.refs.first() {
        if meta.allowed.contains(&first.provider_id) && !out.iter().any(|c| c.provider_id == first.provider_id && c.credential_ref == first.credential_ref) {
            out.insert(
                0,
                PasswordCandidate {
                    provider_id: first.provider_id.clone(),
                    credential_ref: first.credential_ref.clone(),
                    title: "Entry used to log in".into(),
                    username: None,
                    used_for_login: true,
                },
            );
        }
    }
    out.sort_by_key(|c| !c.used_for_login);
    Ok(PasswordCandidates { prompt: crate::ssh::password_prompt_line(&s.tail(512)), candidates: out })
}

/// Send one entry's password to the password prompt shown in the terminal. Explicit user
/// action only; refused unless the last line looks like a password prompt (so a mis-pressed
/// shortcut never types the password into the shell).
#[tauri::command]
pub async fn session_send_password(
    w: WebviewWindow,
    st: S<'_>,
    session_id: String,
    provider_id: String,
    credential_ref: String,
) -> AppResult<()> {
    st.require_unlocked()?;
    session_window_ok(&st, &w, &session_id)?;
    send_password_to_prompt(&st, &session_id, &provider_id, &credential_ref).await
}

pub(crate) async fn send_password_to_prompt(st: &AppState, session_id: &str, provider_id: &str, credential_ref: &str) -> AppResult<()> {
    let epoch = st.epoch();
    let s = st.sessions.get(session_id)?;
    if !s.meta.allowed.iter().any(|p| p == provider_id) {
        return Err(AppError::invalid("This password manager is not allowed for this host."));
    }
    if !crate::ssh::looks_like_password_prompt(&s.tail(512)) {
        return Err(AppError::invalid("No password prompt detected in the terminal: nothing was sent."));
    }
    let query = crate::providers::HostQuery { address: s.meta.address.clone(), port: s.meta.port };
    let p = st.provider(provider_id).await?;
    let r = p.resolve(credential_ref, &query).await.map_err(|e| AppError::Other(e.to_string()))?;
    // The manager may take long (KeePassXC confirmation): never type after a lock.
    if !st.is_unlocked() || st.epoch() != epoch {
        return Err(AppError::Locked);
    }
    // Re-check right before sending (the prompt may have gone while the manager answered).
    if !crate::ssh::looks_like_password_prompt(&s.tail(512)) {
        return Err(AppError::invalid("The password prompt is no longer shown: nothing was sent."));
    }
    let mut line = zeroize::Zeroizing::new(Vec::with_capacity(r.password.len() + 1));
    line.extend_from_slice(r.password.as_bytes());
    line.push(b'\r');
    s.send(&line).await
}

// ------------------------------------------------------------------ SFTP

fn sftp_window_ok(st: &AppState, w: &WebviewWindow, sftp_id: &str) -> AppResult<()> {
    if w.label() == MAIN {
        return Ok(());
    }
    let map = st.sftp_windows.lock().unwrap_or_else(|e| e.into_inner());
    if map.get(w.label()).is_some_and(|s| s == sftp_id) {
        Ok(())
    } else {
        Err(AppError::Forbidden)
    }
}

fn open_sftp_window(app: &AppHandle, st: &AppState, sftp_id: &str, title: &str) -> AppResult<()> {
    let label = format!("sftp-{}", &uuid::Uuid::new_v4().simple().to_string()[..12]);
    st.sftp_windows.lock().unwrap_or_else(|e| e.into_inner()).insert(label.clone(), sftp_id.to_string());
    let title: String = title.chars().filter(|c| !c.is_control()).take(120).collect();
    tauri::WebviewWindowBuilder::new(app, &label, tauri::WebviewUrl::App("index.html".into()))
        .title(format!("SFTP - {title}"))
        .inner_size(1100.0, 680.0)
        .min_inner_size(640.0, 360.0)
        .build()
        .map_err(|_| {
            st.sftp_windows.lock().unwrap_or_else(|e| e.into_inner()).remove(&label);
            AppError::Other("Could not open the SFTP window.".into())
        })
        .and_then(|win| {
            if st.is_unlocked() {
                Ok(())
            } else {
                let _ = win.destroy();
                Err(AppError::Locked)
            }
        })
}

/// SFTP on an open terminal session's connection (no new authentication).
#[tauri::command]
pub async fn sftp_from_session(app: AppHandle, w: WebviewWindow, st: S<'_>, session_id: String) -> AppResult<()> {
    main_only(&w)?;
    st.require_unlocked()?;
    let epoch = st.epoch();
    let s = st.sessions.get(&session_id)?;
    let ch = s.open_channel().await?;
    let c = st.sftp.register(s.title.clone(), ch, None).await?;
    if !st.is_unlocked() || st.epoch() != epoch {
        // Locked while opening: do not leave an SFTP session behind.
        st.sftp.close(&c.id).await;
        return Err(AppError::Locked);
    }
    open_sftp_window(&app, &st, &c.id, &c.title)
}

/// Window for an SFTP connection opened by the connection flow (purpose "sftp").
#[tauri::command]
pub async fn sftp_open_window(app: AppHandle, w: WebviewWindow, st: S<'_>, sftp_id: String) -> AppResult<()> {
    main_only(&w)?;
    st.require_unlocked()?;
    let c = st.sftp.get(&sftp_id)?;
    open_sftp_window(&app, &st, &c.id, &c.title)
}

#[derive(Serialize)]
pub struct SftpWindowInfo {
    sftp_id: String,
    title: String,
    remote_home: String,
    local_home: String,
}

#[tauri::command]
pub async fn sftp_window_info(w: WebviewWindow, st: S<'_>) -> AppResult<SftpWindowInfo> {
    st.require_unlocked()?;
    let id = st.sftp_windows.lock().unwrap_or_else(|e| e.into_inner()).get(w.label()).cloned().ok_or(AppError::Forbidden)?;
    let c = st.sftp.get(&id)?;
    Ok(SftpWindowInfo { sftp_id: id, title: c.title.clone(), remote_home: c.home.clone(), local_home: crate::sftp::local_home() })
}

#[tauri::command]
pub async fn sftp_list_remote(w: WebviewWindow, st: S<'_>, sftp_id: String, path: String) -> AppResult<crate::sftp::Listing> {
    st.require_unlocked()?;
    sftp_window_ok(&st, &w, &sftp_id)?;
    crate::sftp::list_remote(&*st.sftp.get(&sftp_id)?, &path).await
}

/// Local folder listing: only for SFTP windows (the main window never needs it).
#[tauri::command]
pub async fn sftp_list_local(w: WebviewWindow, st: S<'_>, path: String) -> AppResult<crate::sftp::Listing> {
    st.require_unlocked()?;
    if !st.sftp_windows.lock().unwrap_or_else(|e| e.into_inner()).contains_key(w.label()) {
        return Err(AppError::Forbidden);
    }
    crate::sftp::list_local(&path)
}

#[tauri::command]
pub async fn sftp_mkdir(w: WebviewWindow, st: S<'_>, sftp_id: String, dir: String, name: String) -> AppResult<()> {
    st.require_unlocked()?;
    sftp_window_ok(&st, &w, &sftp_id)?;
    if !crate::sftp::safe_name(&name) {
        return Err(AppError::invalid("Invalid folder name."));
    }
    let c = st.sftp.get(&sftp_id)?;
    let p = crate::sftp::remote_join(&dir, &name);
    c.sftp.create_dir(p.as_str()).await.map_err(|e| AppError::Other(format!("{p}: {e}")))
}

#[tauri::command]
pub async fn sftp_rename(w: WebviewWindow, st: S<'_>, sftp_id: String, dir: String, from: String, to: String) -> AppResult<()> {
    st.require_unlocked()?;
    sftp_window_ok(&st, &w, &sftp_id)?;
    if !crate::sftp::safe_name(&from) || !crate::sftp::safe_name(&to) {
        return Err(AppError::invalid("Invalid name."));
    }
    let c = st.sftp.get(&sftp_id)?;
    let (a, b) = (crate::sftp::remote_join(&dir, &from), crate::sftp::remote_join(&dir, &to));
    c.sftp.rename(a.as_str(), b.as_str()).await.map_err(|e| AppError::Other(format!("{a}: {e}")))
}

#[tauri::command]
pub async fn sftp_remove(w: WebviewWindow, st: S<'_>, sftp_id: String, dir: String, names: Vec<String>) -> AppResult<()> {
    st.require_unlocked()?;
    sftp_window_ok(&st, &w, &sftp_id)?;
    let c = st.sftp.get(&sftp_id)?;
    for n in names.iter().filter(|n| crate::sftp::safe_name(n)) {
        crate::sftp::remove_remote(&c, &crate::sftp::remote_join(&dir, n)).await?;
    }
    Ok(())
}

#[tauri::command]
pub async fn sftp_upload(
    w: WebviewWindow,
    st: S<'_>,
    sftp_id: String,
    locals: Vec<String>,
    remote_dir: String,
    overwrite: bool,
    on_event: Channel<crate::sftp::TransferEvent>,
) -> AppResult<()> {
    st.require_unlocked()?;
    sftp_window_ok(&st, &w, &sftp_id)?;
    let c = st.sftp.get(&sftp_id)?;
    let r = crate::sftp::upload(&c, locals, &remote_dir, overwrite, &on_event).await;
    if let Err(e) = &r {
        let _ = on_event.send(crate::sftp::TransferEvent::Failed { message: e.to_string() });
    }
    r
}

#[tauri::command]
pub async fn sftp_download(
    w: WebviewWindow,
    st: S<'_>,
    sftp_id: String,
    remote_dir: String,
    names: Vec<String>,
    local_dir: String,
    overwrite: bool,
    on_event: Channel<crate::sftp::TransferEvent>,
) -> AppResult<()> {
    st.require_unlocked()?;
    sftp_window_ok(&st, &w, &sftp_id)?;
    let c = st.sftp.get(&sftp_id)?;
    let remotes = names.iter().filter(|n| crate::sftp::safe_name(n)).map(|n| crate::sftp::remote_join(&remote_dir, n)).collect();
    let r = crate::sftp::download(&c, remotes, &local_dir, overwrite, &on_event).await;
    if let Err(e) = &r {
        let _ = on_event.send(crate::sftp::TransferEvent::Failed { message: e.to_string() });
    }
    r
}

/// Window destroyed (user closed a detached window): give the session back to main.
pub fn on_window_destroyed(app: &AppHandle, label: &str) {
    let st = app.state::<Arc<AppState>>();
    // SFTP window closed: close its SFTP session (and dedicated connection).
    let sftp_id = st.sftp_windows.lock().unwrap_or_else(|e| e.into_inner()).remove(label);
    if let Some(id) = sftp_id {
        let st2 = st.inner().clone();
        tauri::async_runtime::spawn(async move { st2.sftp.close(&id).await });
        return;
    }
    st.sessions.detach_window(label);
    let sid = st.detached.lock().unwrap_or_else(|e| e.into_inner()).remove(label);
    if let Some(sid) = sid {
        if st.is_unlocked() {
            let _ = app.emit_to(MAIN, "session-reattach", ReattachEvent { session_id: sid });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test(flavor = "multi_thread")]
    async fn import_by_path_then_sync_adds_new_and_flags_missing() {
        let d = tempfile::tempdir().unwrap();
        let app = AppState::new(d.path().join("data"));
        app.create("source sync test master pw".into()).await.unwrap();
        let file = d.path().join("hosts.ini");
        std::fs::write(&file, "web1 10.20.0.1\nweb2 10.20.0.2\n").unwrap();
        let meta = ImportMeta {
            file_name: String::new(),
            inventory_id: None,
            context_id: None,
            new_context_name: None,
            inventory_name: None,
            replace: false,
        };
        let path = file.to_string_lossy().to_string();
        let limit = 1024 * 1024;
        let r = crate::sources::read_file(&path, limit).unwrap();
        let ex = crate::sources::extract_bytes("hosts.ini", &r.bytes).unwrap();
        let rep = apply_import(&app, meta, "hosts.ini".into(), ex, Some((path.clone(), r.mtime, r.size))).await.unwrap();
        assert_eq!(rep.added, 2);
        let (inv, src) = app.read(|s| (s.inventories[0].id.clone(), s.inventories[0].source_files[0].id.clone())).await.unwrap();
        // File changes: 10.20.0.2 removed, 10.20.0.3 added.
        std::fs::write(&file, "web1 10.20.0.1\nweb3 10.20.0.3\n").unwrap();
        let sync = crate::sources::sync_source(&app, &inv, &src).await.unwrap();
        assert_eq!((sync.added, sync.missing, sync.ip_count), (1, 1, 2));
        let missing: Vec<String> = app.read(|s| s.hosts.iter().filter(|h| h.missing).map(|h| h.address.clone()).collect()).await.unwrap();
        assert_eq!(missing, vec!["10.20.0.2".to_string()], "removed host is flagged, not deleted");
        // File deleted: error recorded, hosts untouched.
        std::fs::remove_file(&file).unwrap();
        let sync = crate::sources::sync_source(&app, &inv, &src).await.unwrap();
        assert_eq!(sync.error.as_deref(), Some("file not found"));
        assert_eq!(app.read(|s| s.hosts.len()).await.unwrap(), 3);
    }

    #[test]
    fn percent_decoding() {
        assert_eq!(percent_decode("%7B%22a%22%3A1%7D").unwrap(), "{\"a\":1}");
        assert_eq!(percent_decode("caf%C3%A9").unwrap(), "café");
        assert!(percent_decode("%zz").is_none());
    }

    #[test]
    fn detach_hosts_removes_orphans_only() {
        let mut s = crate::model::State::new_default();
        let mk = |id: &str, invs: &[&str]| Host {
            id: id.into(),
            context_id: "c".into(),
            address: format!("10.0.0.{}", id.len()),
            port: 22,
            hostname: None,
            label: None,
            username: None,
            inventory_ids: invs.iter().map(|x| x.to_string()).collect(),
            associations: vec![],
            preferred_reference: None,
            sudo: SudoConfig::default(),
            login_key: None,
            entry_title: None,
            missing: false,
        };
        s.hosts.push(mk("a", &["i1"]));
        s.hosts.push(mk("bb", &["i1", "i2"]));
        detach_hosts(&mut s, "i1", None);
        assert_eq!(s.hosts.len(), 1);
        assert_eq!(s.hosts[0].inventory_ids, vec!["i2".to_string()]);
    }
}
