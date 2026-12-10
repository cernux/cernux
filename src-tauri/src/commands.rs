//! IPC commands (spec §9: strict allowlist, parameter validation, lock checks).
//!
//! * No generic shell/file/JS execution command exists.
//! * Every command except vault bootstrap requires the unlocked state.
//! * Only the main window and the app's dialog windows (`dlg-*`: Settings, Import, editors;
//!   local UI only) may manage data; detached terminal windows (label `term-*`) may only use
//!   terminal commands for the session they display, SFTP windows only their SFTP session.
//! * Responses never contain secrets: provider auth material is reduced to booleans.

use std::collections::BTreeMap;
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
/// Label prefix of the app's dialog windows.
pub(crate) const DLG: &str = "dlg-";

fn main_only(w: &WebviewWindow) -> AppResult<()> {
    if w.label() == MAIN {
        Ok(())
    } else {
        Err(AppError::Forbidden)
    }
}

/// Windows that manage app data: the main window and the app's own dialog windows (label
/// `dlg-*`: Settings, Import, editors). Those show local UI only, never remote content, unlike
/// terminal and SFTP windows, which stay restricted to their own session.
fn data_window(w: &WebviewWindow) -> AppResult<()> {
    if w.label() == MAIN || w.label().starts_with(DLG) {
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
    /// The data was copied from SSH Client (the app's former name) at this start (D35).
    legacy_imported: bool,
}

#[tauri::command]
pub async fn vault_status(st: S<'_>) -> AppResult<VaultStatus> {
    Ok(VaultStatus {
        exists: crate::vault::exists(&st.data_dir),
        unlocked: st.is_unlocked(),
        version: env!("CARGO_PKG_VERSION").into(),
        min_password_chars: crate::vault::MIN_PASSWORD_CHARS,
        legacy_imported: st.legacy_imported.load(std::sync::atomic::Ordering::SeqCst),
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
    data_window(&w)?;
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
    data_window(&w)?;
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
        return Err(AppError::invalid("This is not a Cernux backup file."));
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
    data_window(&w)?;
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
    collapsed: Vec<String>,
    window_mode: bool,
    /// Registered AI assistants (their keys never: only whether there is one).
    ai_clients: Vec<AiClientView>,
}

#[derive(Serialize)]
pub struct AiClientView {
    #[serde(flatten)]
    client: AiClient,
    has_key: bool,
}

#[tauri::command]
pub async fn state_get(w: WebviewWindow, st: S<'_>) -> AppResult<StateView> {
    data_window(&w)?;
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
                for l in &mut i.live_sources {
                    l.addresses.clear();
                    l.names.clear();
                    l.known.clear();
                    l.has_token = s.source_secrets.get(&l.id).is_some_and(|t| !t.is_empty());
                }
                i
            })
            .collect(),
        hosts: s.hosts.clone(),
        profiles: s
            .profiles
            .iter()
            .map(|p| Profile { has_saved_password: s.profile_secrets.contains_key(&p.id), ..p.clone() })
            .collect(),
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
        collapsed: s.collapsed.iter().filter(|c| group_id_known(s, c)).cloned().collect(),
        window_mode: s.window_mode,
        ai_clients: s
            .ai_clients
            .iter()
            .map(|c| AiClientView { client: c.clone(), has_key: s.ai_secrets.get(&c.id).is_some_and(|k| !k.is_empty()) })
            .collect(),
    })
    .await
}

/// A sidebar group id: an existing list, or one of the fixed groups.
fn group_id_known(s: &crate::model::State, id: &str) -> bool {
    id == "__manual" || id == "__recent" || s.inventories.iter().any(|i| i.id == id)
}

/// Remember which sidebar groups are collapsed (written to the vault immediately).
#[tauri::command]
pub async fn ui_set_collapsed(w: WebviewWindow, st: S<'_>, ids: Vec<String>) -> AppResult<()> {
    main_only(&w)?;
    if ids.len() > 10_000 {
        return Err(AppError::invalid("Too many groups."));
    }
    st.mutate_quiet(|s| {
        let mut keep: Vec<String> = Vec::new();
        for id in ids {
            if group_id_known(s, &id) && !keep.contains(&id) {
                keep.push(id);
            }
        }
        s.collapsed = keep;
        Ok(())
    })
    .await
}

#[tauri::command]
pub async fn settings_update(w: WebviewWindow, st: S<'_>, settings: Settings) -> AppResult<()> {
    data_window(&w)?;
    settings.validate()?;
    let ai = settings.ai_enabled;
    st.mutate(|s| {
        s.settings = settings;
        Ok(())
    })
    .await?;
    st.ai.apply_settings(ai);
    Ok(())
}

// ------------------------------------------------------------------ contexts & inventories

#[tauri::command]
pub async fn context_create(w: WebviewWindow, st: S<'_>, name: String) -> AppResult<String> {
    data_window(&w)?;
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
    data_window(&w)?;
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
    data_window(&w)?;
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
    data_window(&w)?;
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
    // block_in_place (not spawn_blocking): parses the request body in place instead of copying up
    // to the import limit (200 MiB) first.
    let ex = tokio::task::block_in_place(|| crate::sources::extract_bytes(&file_name, bytes))
        .map_err(|e| AppError::invalid(format!("{file_name}: {e}")))?;
    let _ = default_port;
    // Pasted text / browser file: no path, so the addresses are "kept" in synced inventories.
    apply_import(&st, meta, file_name, ex, None).await
}

/// Import one file by path: the file becomes a synced source of the inventory.
#[tauri::command]
pub async fn inventory_import_path(w: WebviewWindow, st: S<'_>, path: String, meta: ImportMeta) -> AppResult<ImportReport> {
    data_window(&w)?;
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
                    live_sources: vec![],
                });
                id
            }
        };
        let (added, present) = crate::sources::add_hosts(s, &context_id, &inventory_id, &ex.hosts);
        let missing = if meta.replace {
            let listed: std::collections::HashSet<&str> = ex.hosts.iter().map(String::as_str).collect();
            s.hosts
                .iter()
                .filter(|h| h.inventory_ids.contains(&inventory_id) && !listed.contains(h.address.as_str()))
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
                let mut kept: std::collections::HashSet<String> = inv.kept.iter().cloned().collect();
                for a in &ex.hosts {
                    if kept.insert(a.clone()) {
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
    data_window(&w)?;
    st.require_unlocked()?;
    crate::sources::sync_source(&st, &inventory_id, &source_id).await
}

/// Stop syncing a file. Its hosts stay (now "kept"); delete the inventory to remove them.
#[tauri::command]
pub async fn source_remove(w: WebviewWindow, st: S<'_>, inventory_id: String, source_id: String) -> AppResult<()> {
    data_window(&w)?;
    st.mutate(|s| {
        let inv = s.inventories.iter_mut().find(|i| i.id == inventory_id).ok_or_else(|| AppError::NotFound("inventory".into()))?;
        if let Some(pos) = inv.source_files.iter().position(|f| f.id == source_id) {
            let f = inv.source_files.remove(pos);
            let mut kept: std::collections::HashSet<String> = inv.kept.iter().cloned().collect();
            for a in f.addresses {
                if kept.insert(a.clone()) {
                    inv.kept.push(a);
                }
            }
        }
        crate::sources::recompute_missing(s, &inventory_id);
        Ok(())
    })
    .await
}

// ---------------------------------------------------------------- live sources (Zabbix, Proxmox VE)

/// A live source as edited in Settings. `id` = None: a new source, added to `inventory_id` or to
/// a new list (in `context_id`, or a new context).
#[derive(Deserialize)]
pub struct LiveSourceSpec {
    id: Option<String>,
    inventory_id: Option<String>,
    context_id: Option<String>,
    new_context_name: Option<String>,
    list_name: Option<String>,
    kind: LiveSourceKind,
    name: String,
    url: String,
    #[serde(default)]
    token_id: Option<String>,
    #[serde(default)]
    filter: Vec<String>,
    #[serde(default)]
    ca_cert_path: Option<String>,
    #[serde(default)]
    cert_sha256: Option<String>,
    sync_minutes: u32,
}

#[derive(Serialize)]
pub struct LiveTestResult {
    ok: bool,
    count: usize,
    skipped: usize,
    /// A few "name (address)" to recognise the right server.
    sample: Vec<String>,
    error: Option<String>,
    /// Untrusted certificate: its fingerprint, to compare with the server and confirm.
    fingerprint: Option<String>,
    cert_changed: bool,
}

/// The source described by `spec`, keeping the sync results of `existing`.
fn live_from_spec(spec: &LiveSourceSpec, existing: Option<&LiveSource>) -> LiveSource {
    let opt = |o: &Option<String>| o.as_deref().map(str::trim).filter(|x| !x.is_empty()).map(str::to_string);
    let mut l = existing.cloned().unwrap_or_else(|| LiveSource {
        id: new_id(),
        kind: spec.kind,
        name: String::new(),
        url: String::new(),
        token_id: None,
        filter: vec![],
        ca_cert_path: None,
        cert_sha256: None,
        sync_minutes: crate::model::default_sync_minutes(),
        addresses: vec![],
        names: Default::default(),
        last_sync: 0,
        error: None,
        ip_count: 0,
        skipped: 0,
        has_token: false,
        known: Default::default(),
    });
    l.kind = spec.kind;
    l.name = spec.name.trim().to_string();
    l.url = spec.url.trim().to_string();
    l.token_id = opt(&spec.token_id).filter(|_| spec.kind == LiveSourceKind::Proxmox);
    l.filter = spec.filter.iter().map(|f| f.trim().to_string()).filter(|f| !f.is_empty()).collect();
    l.ca_cert_path = spec.ca_cert_path.as_deref().and_then(clean_path);
    l.cert_sha256 = spec.cert_sha256.as_deref().and_then(crate::net::parse_fingerprint).map(hex::encode);
    l.sync_minutes = spec.sync_minutes;
    l.has_token = false;
    l
}

fn find_live<'a>(s: &'a crate::model::State, id: &str) -> Option<(&'a Inventory, &'a LiveSource)> {
    s.inventories.iter().find_map(|i| i.live_sources.iter().find(|l| l.id == id).map(|l| (i, l)))
}

/// The saved token is only sent to the server, token id and trust settings it was entered for.
const LIVE_TOKEN_SCOPE_CHANGED: &str =
    "The address, token ID or certificate changed: enter the API token again.";

/// Try a source without saving it: how many hosts it would list, or why it cannot.
#[tauri::command]
pub async fn live_source_test(w: WebviewWindow, st: S<'_>, spec: LiveSourceSpec, token: Option<Sensitive>) -> AppResult<LiveTestResult> {
    data_window(&w)?;
    st.require_unlocked()?;
    let epoch = st.epoch();
    let (src, stored, held_back) = st
        .read(|s| {
            let existing = spec.id.as_deref().and_then(|id| find_live(s, id)).map(|(_, l)| l);
            let src = live_from_spec(&spec, existing);
            // The stored token only goes to the server it was entered for.
            let has = existing.is_some_and(|e| s.source_secrets.contains_key(&e.id));
            let same = existing.is_some_and(|e| e.same_secret_scope(&src));
            let stored = existing.filter(|_| same).and_then(|e| s.source_secrets.get(&e.id).cloned());
            (src, stored, has && !same)
        })
        .await?;
    let typed = token.filter(|t| !t.is_empty());
    let fail = |error: String, fingerprint: Option<String>, cert_changed: bool| LiveTestResult { ok: false, count: 0, skipped: 0, sample: vec![], error: Some(error), fingerprint, cert_changed };
    if typed.is_none() && held_back {
        return Ok(fail(LIVE_TOKEN_SCOPE_CHANGED.into(), None, false));
    }
    let token = typed.or(stored).unwrap_or_default();
    if let Err(e) = crate::live::validate(&src) {
        return Ok(fail(e, None, false));
    }
    let Some(res) = crate::sources::unless_locked(&st, epoch, crate::live::fetch(&src, token.expose())).await else {
        return Err(AppError::Locked);
    };
    Ok(match res {
        Ok(f) => LiveTestResult {
            ok: true,
            count: f.hosts.len(),
            skipped: f.skipped,
            sample: f.hosts.iter().take(5).map(|(a, n)| if n.is_empty() { a.clone() } else { format!("{n} ({a})") }).collect(),
            error: None,
            fingerprint: None,
            cert_changed: false,
        },
        Err(crate::live::LiveError::Net(e @ crate::net::NetError::Untrusted { .. })) => {
            let crate::net::NetError::Untrusted { fingerprint, changed, .. } = &e else { unreachable!() };
            fail(e.to_string(), fingerprint.clone(), *changed)
        }
        Err(e) => fail(e.to_string(), None, false),
    })
}

/// Save a live source (new or edited); returns (list id, source id). The UI syncs it next.
#[tauri::command]
pub async fn live_source_save(w: WebviewWindow, st: S<'_>, spec: LiveSourceSpec, token: Option<Sensitive>) -> AppResult<(String, String)> {
    data_window(&w)?;
    let list_name = opt_name(spec.list_name.clone(), "list name")?;
    let new_ctx = opt_name(spec.new_context_name.clone(), "context name")?;
    let token = token.map(|t| Sensitive::new(t.expose().trim().to_string())).filter(|t| !t.is_empty());
    // API tokens (Zabbix, Proxmox VE) are printable ASCII without spaces: anything else is a
    // copy-paste accident that would only fail later, less clearly.
    if token.as_ref().is_some_and(|t| t.expose().len() > 1024 || !t.expose().chars().all(|c| c.is_ascii_graphic())) {
        return Err(AppError::invalid("The API token contains spaces or invalid characters: copy it again."));
    }
    st.mutate(move |s| {
        if let Some(id) = &spec.id {
            let (inv_id, old) = find_live(s, id).map(|(i, l)| (i.id.clone(), l.clone())).ok_or_else(|| AppError::NotFound("source".into()))?;
            let mut new = live_from_spec(&spec, Some(&old));
            if new.url != old.url {
                new.cert_sha256 = spec.cert_sha256.as_deref().and_then(crate::net::parse_fingerprint).map(hex::encode).filter(|_| spec.cert_sha256 != old.cert_sha256);
            }
            crate::live::validate(&new).map_err(AppError::invalid)?;
            // Another server, token id or trust: the stored token must not follow it.
            if !old.same_secret_scope(&new) {
                s.source_secrets.remove(id);
            }
            if let Some(t) = token {
                s.source_secrets.insert(id.clone(), t);
            }
            let inv = s.inventories.iter_mut().find(|i| i.id == inv_id).ok_or_else(|| AppError::NotFound("inventory".into()))?;
            if let Some(slot) = inv.live_sources.iter_mut().find(|l| &l.id == id) {
                *slot = new;
            }
            return Ok((inv_id, id.clone()));
        }
        let src = live_from_spec(&spec, None);
        crate::live::validate(&src).map_err(AppError::invalid)?;
        let inventory_id = match &spec.inventory_id {
            Some(inv_id) => {
                s.inventories.iter().find(|i| &i.id == inv_id).ok_or_else(|| AppError::NotFound("inventory".into()))?;
                inv_id.clone()
            }
            None => {
                let context_id = match &spec.context_id {
                    Some(cid) => s.context(cid).ok_or_else(|| AppError::NotFound("context".into()))?.id.clone(),
                    None => {
                        let name = new_ctx.unwrap_or_else(|| "Default".into());
                        match s.contexts.iter().find(|c| c.name == name) {
                            Some(c) => c.id.clone(),
                            None => {
                                let id = new_id();
                                s.contexts.push(Context { id: id.clone(), name, allowed_providers: None });
                                id
                            }
                        }
                    }
                };
                let now = now_secs();
                let id = new_id();
                s.inventories.push(Inventory {
                    id: id.clone(),
                    context_id,
                    name: list_name.unwrap_or_else(|| src.name.clone()),
                    sources: vec![],
                    created_at: now,
                    updated_at: now,
                    source_files: vec![],
                    kept: vec![],
                    live_sources: vec![],
                });
                id
            }
        };
        let src_id = src.id.clone();
        if let Some(t) = token {
            s.source_secrets.insert(src_id.clone(), t);
        }
        if let Some(inv) = s.inventories.iter_mut().find(|i| i.id == inventory_id) {
            inv.live_sources.push(src);
        }
        Ok((inventory_id, src_id))
    })
    .await
}

#[tauri::command]
pub async fn live_source_sync(w: WebviewWindow, st: S<'_>, inventory_id: String, source_id: String) -> AppResult<crate::sources::SyncReport> {
    data_window(&w)?;
    st.require_unlocked()?;
    crate::sources::sync_live(&st, &inventory_id, &source_id).await
}

/// API tokens of live sources that no longer exist (the list was deleted, or by versions that
/// left them behind) are removed from the vault.
fn prune_source_secrets(s: &mut crate::model::State) {
    let ids: std::collections::HashSet<String> = s.inventories.iter().flat_map(|i| i.live_sources.iter().map(|l| l.id.clone())).collect();
    s.source_secrets.retain(|id, _| ids.contains(id));
}

/// Stop syncing a server. Its hosts stay in the list (now "kept"); the token is deleted.
#[tauri::command]
pub async fn live_source_remove(w: WebviewWindow, st: S<'_>, inventory_id: String, source_id: String) -> AppResult<()> {
    data_window(&w)?;
    st.mutate(|s| {
        let inv = s.inventories.iter_mut().find(|i| i.id == inventory_id).ok_or_else(|| AppError::NotFound("inventory".into()))?;
        if let Some(pos) = inv.live_sources.iter().position(|l| l.id == source_id) {
            let l = inv.live_sources.remove(pos);
            let mut kept: std::collections::HashSet<String> = inv.kept.iter().cloned().collect();
            for a in l.addresses {
                if kept.insert(a.clone()) {
                    inv.kept.push(a);
                }
            }
        }
        s.source_secrets.remove(&source_id);
        prune_source_secrets(s);
        crate::sources::recompute_missing(s, &inventory_id);
        Ok(())
    })
    .await
}

/// Review of hosts no longer in their source files: keep them (no longer flagged).
#[tauri::command]
pub async fn hosts_keep(w: WebviewWindow, st: S<'_>, host_ids: Vec<String>) -> AppResult<()> {
    data_window(&w)?;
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
    data_window(&w)?;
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
    data_window(&w)?;
    st.mutate(|s| {
        detach_hosts(s, &id, None);
        s.inventories.retain(|i| i.id != id);
        // Its live sources go with it: so do their API tokens.
        prune_source_secrets(s);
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
    data_window(&w)?;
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
    /// Each AI assistant's settings for this host (D43); absent = keep.
    #[serde(default)]
    ai: Option<BTreeMap<String, AiConfig>>,
}

/// AI settings as saved: only registered assistants, defaults left out.
fn clean_ai_map(s: &crate::model::State, m: BTreeMap<String, AiConfig>) -> BTreeMap<String, AiConfig> {
    m.into_iter()
        .map(|(k, mut v)| {
            v.root &= v.access != AiAccess::Forbidden;
            (k, v)
        })
        .filter(|(k, v)| *v != AiConfig::default() && s.ai_clients.iter().any(|c| &c.id == k))
        .collect()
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
    data_window(&w)?;
    if patch.port == 0 {
        return Err(AppError::invalid("Invalid port."));
    }
    let hostname = match patch.hostname.filter(|h| !h.trim().is_empty()) {
        // Display only (never connected to): the name as typed, see `check_display_name`.
        Some(h) => crate::model::check_display_name(&h)?,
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
    let forbidden = forbidden_ais(patch.ai.as_ref());
    st.mutate(|s| {
        let sudo = clean_sudo(s, patch.sudo)?;
        let h = s.host(&host_id)?.clone();
        if s.hosts.iter().any(|o| o.id != h.id && o.context_id == h.context_id && o.address == h.address && o.port == patch.port) {
            return Err(AppError::invalid("This host/port already exists in this context."));
        }
        let ai = patch.ai.map(|m| clean_ai_map(s, m));
        let h = s.host_mut(&host_id)?;
        h.port = patch.port;
        h.hostname = hostname;
        h.label = label;
        h.username = username;
        h.sudo = sudo;
        if let Some(k) = login_key {
            h.login_key = k;
        }
        if let Some(m) = ai {
            h.ai = m;
        }
        Ok(())
    })
    .await?;
    st.ai.forbid_on(&st, &host_id, &forbidden);
    Ok(())
}

/// Assistants a host's new AI settings forbid.
fn forbidden_ais(m: Option<&BTreeMap<String, AiConfig>>) -> Vec<String> {
    m.map(|m| m.iter().filter(|(_, c)| c.access == AiAccess::Forbidden).map(|(k, _)| k.clone()).collect()).unwrap_or_default()
}

/// Remember the sudo choice made in the connection dialog (explicit user opt-in): whether to
/// become root and how. The learned sudo entry and a rejected login password stay as they are
/// (D42; the dialog does not show them and may hold an older copy).
#[tauri::command]
pub async fn host_set_sudo(w: WebviewWindow, st: S<'_>, host_id: String, sudo: SudoConfig) -> AppResult<()> {
    data_window(&w)?;
    st.mutate(|s| {
        let h = s.host_mut(&host_id)?;
        h.sudo.enabled = sudo.enabled;
        h.sudo.method = sudo.method;
        Ok(())
    })
    .await
}

/// A sudo configuration from an editor: a learned entry must belong to a known password
/// manager; its title is display text.
fn clean_sudo(s: &crate::model::State, mut sudo: SudoConfig) -> AppResult<SudoConfig> {
    if let SudoSource::ProviderRef { provider_id, title, .. } = &mut sudo.source {
        if s.provider(provider_id).is_none() {
            return Err(AppError::invalid("Unknown password manager."));
        }
        *title = title.as_ref().map(|t| t.chars().filter(|c| !c.is_control()).take(120).collect());
    }
    sudo.login_rejected = sudo.login_rejected.filter(|r| r.len() <= 600);
    Ok(sudo)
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
    data_window(&w)?;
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
    /// 1Password account and vault.
    #[serde(default)]
    account: Option<String>,
    #[serde(default)]
    vault: Option<String>,
    /// Passbolt private key file.
    #[serde(default)]
    key_path: Option<String>,
}

fn yes() -> bool {
    true
}

#[tauri::command]
pub async fn provider_save(w: WebviewWindow, st: S<'_>, input: ProviderInput) -> AppResult<String> {
    data_window(&w)?;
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
        account: input.account.as_deref().map(str::trim).filter(|s| !s.is_empty() && input.kind == ProviderKind::Onepassword).map(str::to_string),
        vault: input.vault.as_deref().map(str::trim).filter(|s| !s.is_empty() && input.kind == ProviderKind::Onepassword).map(str::to_string),
        key_path: trim(input.key_path).filter(|_| input.kind == ProviderKind::Passbolt),
    };
    inst_tmp.normalize();
    // Static validation through the connector itself.
    crate::providers::build(&inst_tmp, None, &st.runtime_dir())
        .validate_config()
        .map_err(AppError::Invalid)?;
    let client_id = trim(input.client_id).map(Sensitive::new);
    let client_secret = trim(input.client_secret).map(Sensitive::new);
    let mut scope_changed = false;
    let id = st
        .mutate(|s| {
            let id = match &input.id {
                Some(id) => {
                    let p = s.providers.iter_mut().find(|p| &p.id == id).ok_or_else(|| AppError::NotFound("password manager".into()))?;
                    if p.kind != inst_tmp.kind {
                        return Err(AppError::invalid("The type of a password manager cannot be changed."));
                    }
                    // Server, bw executable, CA or socket changed: the stored credentials (API key,
                    // remembered master password, KeePassXC pairing) must not go to the new one.
                    scope_changed = !p.same_secret_scope(&inst_tmp);
                    *p = ProviderInstance { id: id.clone(), ..inst_tmp.clone() };
                    id.clone()
                }
                None => {
                    let id = new_id();
                    s.providers.push(ProviderInstance { id: id.clone(), ..inst_tmp.clone() });
                    id
                }
            };
            if scope_changed {
                s.provider_secrets.remove(&id);
            }
            if inst_tmp.kind == ProviderKind::Bitwarden {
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
                            "Use a personal API key: its client_id starts with \"user.\".",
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
    data_window(&w)?;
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
    data_window(&w)?;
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
    data_window(&w)?;
    let p = st.provider(&id).await?;
    let (state, message, action) = p.status().await;
    Ok(ProviderStatusView { state, message, action })
}

/// Pair (KeePass) or unlock (Bitwarden: master password typed by the user, never stored).
#[tauri::command]
pub async fn provider_authenticate(w: WebviewWindow, st: S<'_>, id: String, password: Option<String>) -> AppResult<ProviderStatusView> {
    data_window(&w)?;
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
    // The configuration may have changed while waiting (another server, "remember" unticked,
    // pairing forgotten, deleted): a secret from the old runtime must not be stored for it.
    if !st.is_current_provider(&id, &p, epoch).await {
        return Err(AppError::invalid("The password manager settings changed meanwhile. Try again."));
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
    data_window(&w)?;
    st.provider(&id).await?;
    // A fresh runtime replaces it: the old one is closed and signed out / locked, and the user
    // can sign in or unlock again (a closed runtime refuses all work until Cernux relocks).
    st.rebuild_provider(&id).await?;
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
    /// Each AI assistant's settings (D43); absent = keep the stored value.
    #[serde(default)]
    ai: Option<BTreeMap<String, AiConfig>>,
}

#[tauri::command]
pub async fn profile_save(w: WebviewWindow, st: S<'_>, input: ProfileInput) -> AppResult<String> {
    data_window(&w)?;
    let forbidden = forbidden_ais(input.ai.as_ref());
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
    let id = st.mutate(|s| {
        if let Some(c) = &input.context_id {
            if s.context(c).is_none() {
                return Err(AppError::NotFound("context".into()));
            }
        }
        let auth_refs = input.auth.provider_refs().into_iter().map(|r| &r.provider_id);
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
        .chain(auth_refs)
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
                        live_sources: vec![],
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
            sudo: clean_sudo(s, input.sudo.clone())?,
            login_key: match &login_key {
                Some(k) => k.clone(),
                None => input.id.as_ref().and_then(|id| s.profiles.iter().find(|x| &x.id == id)).and_then(|x| x.login_key.clone()),
            },
            has_saved_password: false,
            save_offer_declined: input.id.as_ref().and_then(|id| s.profiles.iter().find(|x| &x.id == id)).is_some_and(|x| x.save_offer_declined),
            ai: match input.ai.clone() {
                Some(m) => clean_ai_map(s, m),
                None => input.id.as_ref().and_then(|id| s.profiles.iter().find(|x| &x.id == id)).map(|x| x.ai.clone()).unwrap_or_default(),
            },
        };
        let id = p.id.clone();
        // A saved password belongs to one server account and to an auth that uses it: another
        // address/port/user, or an auth that never sends it, forgets it (it would otherwise be
        // sent to the new server).
        if let Some(x) = s.profiles.iter().find(|x| x.id == id) {
            if !p.auth.uses_saved_password() || !x.same_account(&p) {
                s.profile_secrets.remove(&id);
            }
        }
        match s.profiles.iter_mut().find(|x| x.id == id) {
            Some(x) => *x = p,
            None if input.id.is_some() => return Err(AppError::NotFound("connection".into())),
            None => s.profiles.push(p),
        }
        Ok(id)
    })
    .await?;
    st.ai.forbid_on(&st, &format!("p:{id}"), &forbidden);
    Ok(id)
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
        s.profile_secrets.remove(&id);
        Ok(())
    })
    .await
}

/// Save (or forget, with None) the password of a manual connection in Cernux (D34).
#[tauri::command]
pub async fn profile_set_password(w: WebviewWindow, st: S<'_>, id: String, password: Option<String>) -> AppResult<()> {
    data_window(&w)?;
    let password = Sensitive::new(password.unwrap_or_default());
    if password.expose().len() > 4096 {
        return Err(AppError::invalid("Password too long."));
    }
    st.mutate(|s| {
        let p = s.profile(&id)?;
        if password.is_empty() {
            s.profile_secrets.remove(&id);
        } else if !p.auth.uses_saved_password() {
            return Err(AppError::invalid("This connection does not use a saved password."));
        } else {
            s.profile_secrets.insert(id.clone(), ProfileSecret { password: password.expose().to_string() });
        }
        Ok(())
    })
    .await
}

/// The user's answer to "save the password you typed?" (D34): in a password manager (an entry
/// is created and the connection uses it), in Cernux, both, or `never` (not asked again for
/// this connection). Without any target the typed password is just forgotten.
#[tauri::command]
pub async fn password_save(w: WebviewWindow, st: S<'_>, token: String, provider_id: Option<String>, app: bool, never: bool) -> AppResult<()> {
    main_only(&w)?;
    st.require_unlocked()?;
    let epoch = st.epoch();
    let Some(offer) = st.take_save(&token) else {
        return Err(AppError::NotFound("save offer (expired: use the connection's Edit window)".into()));
    };
    if never {
        return st
            .mutate(|s| {
                s.profiles.iter_mut().find(|p| p.id == offer.profile_id).ok_or_else(|| AppError::NotFound("connection".into()))?.save_offer_declined = true;
                Ok(())
            })
            .await;
    }
    const CHANGED: &str = "The connection was changed meanwhile: save the password from its Edit window.";
    // Never attach the password to another server account (the connection may have been edited,
    // or moved to another context, during the offer).
    let same = move |p: &crate::model::Profile, o: &crate::state::PendingSave| {
        p.context_id == o.context_id && p.address == o.address && p.port == o.port && (p.username.is_empty() || p.username == o.username)
    };
    let mut new_ref: Option<String> = None;
    if let Some(pid) = &provider_id {
        let (allowed, unchanged) = st
            .read(|s| match s.profile(&offer.profile_id) {
                Ok(p) => (s.allowed_providers(p.context_id.as_deref()).contains(pid), same(p, &offer)),
                Err(_) => (false, false),
            })
            .await?;
        if !unchanged {
            return Err(AppError::invalid(CHANGED));
        }
        if !allowed {
            return Err(AppError::invalid("This password manager is not allowed for this connection."));
        }
        let p = st.provider(pid).await?;
        let login = crate::providers::NewLogin {
            title: &offer.title,
            address: &offer.address,
            port: offer.port,
            username: &offer.username,
            password: offer.password.as_str(),
        };
        match p.save_login(&login).await {
            Ok(r) => new_ref = Some(r),
            Err(e) => {
                st.restore_save(&token, offer, epoch);
                return Err(AppError::Other(e));
            }
        }
    }
    st.mutate(move |s| {
        let id = offer.profile_id.clone();
        let p = s.profiles.iter_mut().find(|p| p.id == id).ok_or_else(|| AppError::NotFound("connection".into()))?;
        if !same(p, &offer) {
            return Err(AppError::invalid(CHANGED));
        }
        if let (Some(pid), Some(r)) = (&provider_id, &new_ref) {
            let cref = CredentialRef { provider_id: pid.clone(), credential_ref: r.clone() };
            match &mut p.auth {
                ProfileAuth::KeyFile { entry, .. } | ProfileAuth::Agent { entry, .. } => *entry = Some(cref),
                other => *other = ProfileAuth::ProviderRef { provider_id: pid.clone(), credential_ref: r.clone() },
            }
        } else if app && matches!(p.auth, ProfileAuth::AskPassword | ProfileAuth::Search) {
            p.auth = ProfileAuth::SavedPassword;
        }
        if app {
            s.profile_secrets.insert(id, ProfileSecret { password: offer.password.as_str().to_string() });
        }
        Ok(())
    })
    .await
}

#[tauri::command]
pub async fn known_host_remove(w: WebviewWindow, st: S<'_>, scope: String, host: String, port: u16) -> AppResult<()> {
    data_window(&w)?;
    st.mutate(|s| {
        s.known_hosts.retain(|k| !(k.scope == scope && k.host == host && k.port == port));
        Ok(())
    })
    .await
}

#[tauri::command]
pub async fn agent_identities(w: WebviewWindow, st: S<'_>) -> AppResult<Vec<connect::AgentIdentityView>> {
    data_window(&w)?;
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
    // Registered before the task can finish (its own removal waits for this lock), so a fast
    // connection never leaves a stale entry behind.
    let mut connects = st.connects.lock().unwrap_or_else(|e| e.into_inner());
    let h = tokio::spawn(async move {
        connect::run(ctx, request).await;
        app.connects.lock().unwrap_or_else(|e| e.into_inner()).remove(&cid);
    });
    connects.insert(id.clone(), h.abort_handle());
    drop(connects);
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
    // Not counted as user activity: xterm.js also sends its automatic answers to the server's
    // queries (DSR, DA) through here, so a server could keep the app unlocked forever. The
    // windows report real keys and clicks with `activity`.
    if data.len() > 1024 * 1024 {
        return Err(AppError::invalid("Paste too large."));
    }
    let s = st.sessions.get(&session_id)?;
    let ai_typing = s.input_held();
    match s.filter_input(data.as_bytes()) {
        crate::ssh::InputGate::Send => {
            s.note_user_input(data.as_bytes());
            s.send(data.as_bytes()).await
        }
        crate::ssh::InputGate::Dropped if ai_typing => Err(AppError::invalid("An AI assistant is typing in this terminal: press Ctrl+C to stop it.")),
        crate::ssh::InputGate::Dropped => Err(AppError::invalid("sudo is waiting for its password: press Ctrl+C to cancel.")),
    }
}

/// The view processed `bytes` of terminal output (flow control, see TermEvent::Data).
#[tauri::command]
pub async fn session_ack(w: WebviewWindow, st: S<'_>, session_id: String, bytes: u32) -> AppResult<()> {
    session_window_ok(&st, &w, &session_id)?;
    st.sessions.get(&session_id)?.ack(bytes);
    Ok(())
}

#[tauri::command]
pub async fn session_resize(w: WebviewWindow, st: S<'_>, session_id: String, cols: u32, rows: u32) -> AppResult<()> {
    st.require_unlocked()?;
    session_window_ok(&st, &w, &session_id)?;
    st.sessions.resize(&session_id, cols, rows).await
}

#[tauri::command]
pub async fn session_close(app: AppHandle, w: WebviewWindow, st: S<'_>, session_id: String) -> AppResult<()> {
    st.require_unlocked()?;
    session_window_ok(&st, &w, &session_id)?;
    let children: Vec<String> = st.sessions.children_of(&session_id).iter().map(|c| c.id.clone()).collect();
    st.sessions.close(&session_id).await?;
    for id in children.iter().chain(Some(&session_id)) {
        st.ai.session_closed(id);
    }
    // The AI assistants' terminals ended with it: their windows close too (their tabs close in
    // the main window), D43.
    let labels: Vec<String> = st
        .detached
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .iter()
        .filter(|(_, sid)| children.contains(sid))
        .map(|(l, _)| l.clone())
        .collect();
    for l in labels {
        if let Some(win) = app.get_webview_window(&l) {
            let _ = win.destroy();
        }
    }
    Ok(())
}

#[tauri::command]
pub async fn session_list(w: WebviewWindow, st: S<'_>) -> AppResult<Vec<SessionInfo>> {
    main_only(&w)?;
    st.require_unlocked()?;
    Ok(st.sessions.list())
}

// ------------------------------------------------------------------ windows

#[tauri::command]
pub async fn window_detach(
    app: AppHandle,
    w: WebviewWindow,
    st: S<'_>,
    session_id: String,
    title: String,
    at_cursor: Option<bool>,
    background: Option<crate::brand::Rgb>,
    // Opened behind the current window (an AI assistant's terminal, D43: the user's keys stay where they are).
    unfocused: Option<bool>,
) -> AppResult<()> {
    main_only(&w)?;
    st.require_unlocked()?;
    let subject = st.sessions.get(&session_id)?.meta.subject.clone();
    // Remembered per host and per "separate windows" mode (plus the last one of that mode).
    let mode = if st.read(|s| s.window_mode).await? { "windows" } else { "tabs" };
    let mut keys = vec![format!("term:{mode}")];
    if !subject.is_empty() && subject.len() <= 80 {
        keys.insert(0, format!("term:{mode}:{subject}"));
    }
    let geo = st.winstate.get(&keys);
    // A second window of the same host opens a little lower and to the right.
    let offset = 28.0 * st.winstate.open_with_key(&keys[0]).min(8) as f64;
    // Separate-windows mode: without a place of its own (or on top of the same host's window), it
    // is placed by windows_arrange.
    let own_place = keys.len() > 1 && st.winstate.get(&keys[..1]).is_some();
    let needs_place = mode == "windows" && at_cursor != Some(true) && (!own_place || offset > 0.0);
    let label = format!("term-{}", &uuid::Uuid::new_v4().simple().to_string()[..12]);
    // One window per session: a second request for a session that already has its own window (a
    // tab that came back, or a retry, while that window was being created) brings that window to
    // the front instead of opening a second view of the same terminal.
    let existing: Vec<String> = st
        .detached
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .iter()
        .filter(|(_, sid)| **sid == session_id)
        .map(|(l, _)| l.clone())
        .collect();
    for l in &existing {
        if let Some(win) = app.get_webview_window(l) {
            let _ = win.set_focus();
            return Ok(());
        }
    }
    {
        let mut detached = st.detached.lock().unwrap_or_else(|e| e.into_inner());
        for l in &existing {
            detached.remove(l); // its window is gone
        }
        // Checked and claimed under one lock: two requests at the same time open one window.
        if detached.values().any(|sid| *sid == session_id) {
            return Ok(());
        }
        detached.insert(label.clone(), session_id);
    }
    let title: String = title.chars().filter(|c| !c.is_control()).take(120).collect();
    let mut b = tauri::WebviewWindowBuilder::new(&app, &label, tauri::WebviewUrl::App("index.html".into()))
        .title(format!("{title} - Cernux"))
        .inner_size(960.0, 600.0)
        .min_inner_size(400.0, 240.0)
        .focused(unfocused != Some(true));
    // The terminal's background from the first frame (no white or black flash while it loads).
    if let Some(crate::brand::Rgb([r, g, b2])) = background {
        b = b.background_color(tauri::window::Color(r, g, b2, 255));
    }
    // Tab dragged out of the main window: open the window where the tab was dropped (not
    // possible on Wayland, where the window manager places it), with the remembered size.
    // Otherwise where this host's window was last time.
    if at_cursor == Some(true) {
        if let Some(g) = geo {
            b = b.inner_size(g.w, g.h);
        }
        if let Some((x, y)) = cursor_logical(&app) {
            b = b.position((x - 120.0).max(0.0), (y - 20.0).max(0.0));
        }
    } else if let Some(g) = geo {
        b = crate::winstate::apply_to_builder(&app, b, &g, offset);
    }
    let res = b.build();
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
        Ok(win) => {
            crate::brand::decorate(&app, &win);
            if let Some(g) = geo.filter(|g| g.auto && mode == "windows" && at_cursor != Some(true)) {
                st.winstate.placed_auto(&label, crate::winstate::Geo { x: g.x + offset, y: g.y + offset, ..g });
            }
            st.winstate.register(&label, keys);
            st.windrag.window_created(&label);
            if needs_place {
                st.needs_place.lock().unwrap_or_else(|e| e.into_inner()).insert(label);
            }
            Ok(())
        }
    }
}

/// The main window's tab bar (logical pixels in its content; None: no tab bar shown), where a
/// detached window dragged by its title bar can be dropped.
#[tauri::command]
pub async fn main_tabbar_rect(w: WebviewWindow, st: S<'_>, rect: Option<[f64; 4]>) -> AppResult<()> {
    main_only(&w)?;
    let t = rect
        .filter(|r| r.iter().all(|v| v.is_finite() && v.abs() < 100_000.0) && r[2] > 0.0 && r[3] > 0.0)
        .map(|r| crate::windrag::TabBar { x: r[0], y: r[1], w: r[2], h: r[3] });
    st.windrag.set_tabbar(t);
    Ok(())
}

/// Whether detached windows can be re-attached by dragging their title bar (else they keep a
/// re-attach button): Windows, Linux on X11.
/// The interface resolved the logo colours of the active theme (D35): recolour the native icons
/// (window, taskbar, tray, Dock). Any window may call it (each applies the theme); the colours are
/// strictly "#rrggbb" and repeated palettes are ignored.
#[tauri::command]
pub async fn brand_apply(app: AppHandle, w: WebviewWindow, palette: crate::brand::Palette) -> AppResult<()> {
    // The theme is chosen in the main window or Settings; terminal/SFTP windows only follow it.
    data_window(&w)?;
    crate::brand::set_palette(&app, palette);
    Ok(())
}

#[tauri::command]
pub async fn window_drag_support() -> AppResult<bool> {
    Ok(crate::windrag::supported())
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
    /// Where it was dropped, in logical pixels from the main window's top-left corner (tab
    /// dragged onto the main window); None = append.
    x: Option<f64>,
}

/// Mouse position on the screen, in logical pixels.
fn cursor_logical(app: &AppHandle) -> Option<(f64, f64)> {
    let p = app.cursor_position().ok()?;
    let sf = app.monitor_from_point(p.x, p.y).ok().flatten().map(|m| m.scale_factor()).unwrap_or(1.0);
    Some((p.x / sf, p.y / sf))
}

/// Mouse position relative to the main window's content, in logical pixels, if the mouse is
/// over the (visible) main window.
fn cursor_over_main(app: &AppHandle) -> Option<(f64, f64)> {
    let main = app.get_webview_window(MAIN)?;
    if !main.is_visible().unwrap_or(false) || main.is_minimized().unwrap_or(true) {
        return None;
    }
    let p = app.cursor_position().ok()?;
    let pos = main.inner_position().ok()?;
    let size = main.inner_size().ok()?;
    let (x, y) = (p.x - pos.x as f64, p.y - pos.y as f64);
    if x < 0.0 || y < 0.0 || x >= size.width as f64 || y >= size.height as f64 {
        return None;
    }
    let sf = main.scale_factor().unwrap_or(1.0);
    Some((x / sf, y / sf))
}

#[derive(Serialize, Clone)]
pub struct TabDragHover {
    /// Logical pixels from the main window's top-left corner; None = not over the main window.
    x: Option<f64>,
}

/// Re-attach a detached window's session to the main window (`x`: drop position) and close it.
pub(crate) fn reattach_window(app: &AppHandle, st: &AppState, w: &WebviewWindow, x: Option<f64>) {
    let sid = st.detached.lock().unwrap_or_else(|e| e.into_inner()).remove(w.label());
    if let Some(sid) = sid {
        st.sessions.detach_window(w.label());
        let _ = app.emit_to(MAIN, "session-reattach", ReattachEvent { session_id: sid, x });
    }
    // destroy(): no close-requested event (that would disconnect).
    let _ = w.destroy();
}

/// The tab handle of a detached terminal window is being dragged: `move` reports whether the
/// mouse is over the main window (and shows where the tab would go), `drop` re-attaches the
/// session there (returns false if the mouse is not over the main window), `cancel` ends it.
#[tauri::command]
pub async fn window_tab_drag(app: AppHandle, w: WebviewWindow, st: S<'_>, phase: String) -> AppResult<bool> {
    st.require_unlocked()?;
    if !st.detached.lock().unwrap_or_else(|e| e.into_inner()).contains_key(w.label()) {
        return Err(AppError::Forbidden);
    }
    let over = cursor_over_main(&app);
    match phase.as_str() {
        "move" => {
            let _ = app.emit_to(MAIN, "tab-drag-hover", TabDragHover { x: over.map(|p| p.0) });
            Ok(over.is_some())
        }
        "drop" => {
            let _ = app.emit_to(MAIN, "tab-drag-hover", TabDragHover { x: None });
            let Some((x, _)) = over else { return Ok(false) };
            reattach_window(&app, &st, &w, Some(x));
            if let Some(main) = app.get_webview_window(MAIN) {
                let _ = main.set_focus();
            }
            Ok(true)
        }
        "cancel" => {
            let _ = app.emit_to(MAIN, "tab-drag-hover", TabDragHover { x: None });
            Ok(false)
        }
        _ => Err(AppError::invalid("Invalid drag phase.")),
    }
}

/// Detached window -> back into a main-window tab (session untouched).
#[tauri::command]
pub async fn window_reattach(app: AppHandle, w: WebviewWindow, st: S<'_>) -> AppResult<()> {
    // Only detached terminal windows go back into a tab (from the main window this destroyed the
    // main window, which exits the app).
    if !st.detached.lock().unwrap_or_else(|e| e.into_inner()).contains_key(w.label()) {
        return Err(AppError::Forbidden);
    }
    reattach_window(&app, &st, &w, None);
    Ok(())
}

// ------------------------------------------------------------------ "separate windows" mode

#[derive(Serialize, Clone)]
pub struct WindowModeEvent {
    enabled: bool,
}

/// Turn the "separate windows" mode on/off (remembered in the vault). Every window is told, so
/// detached terminal windows hide their re-attach handle while it is on.
#[tauri::command]
pub async fn ui_set_window_mode(app: AppHandle, w: WebviewWindow, st: S<'_>, enabled: bool) -> AppResult<()> {
    main_only(&w)?;
    st.mutate(|s| {
        s.window_mode = enabled;
        Ok(())
    })
    .await?;
    let _ = app.emit("window-mode", WindowModeEvent { enabled });
    Ok(())
}

/// The mode, for the main window and detached terminal windows.
#[tauri::command]
pub async fn window_mode_get(w: WebviewWindow, st: S<'_>) -> AppResult<bool> {
    if w.label() != MAIN && !st.detached.lock().unwrap_or_else(|e| e.into_inner()).contains_key(w.label()) {
        return Err(AppError::Forbidden);
    }
    st.read(|s| s.window_mode).await
}

/// Main window size: only the sidebar (`width` logical pixels wide) or the normal layout.
/// Each layout comes back where it was: the normal one as it was before narrowing (or, after a
/// restart, as remembered), the narrow one as remembered (`main:windows`). Works while locked
/// (the lock screen uses the normal layout). No lock is held while the window is changed (its
/// move/resize events record the geometry on the main thread).
#[tauri::command]
pub async fn main_window_layout(app: AppHandle, w: WebviewWindow, st: S<'_>, sidebar_only: bool, width: f64) -> AppResult<()> {
    use std::sync::atomic::Ordering;
    main_only(&w)?;
    let sf = w.scale_factor().unwrap_or(1.0);
    let size = w.inner_size().ok().map(|s| s.to_logical::<f64>(sf));
    let pos = w.outer_position().ok().map(|p| p.to_logical::<f64>(sf));
    if sidebar_only {
        if st.main_narrow.swap(true, Ordering::SeqCst) {
            return Ok(());
        }
        let maximized = w.is_maximized().unwrap_or(false);
        if let (Some(s), Some(p)) = (size, pos) {
            let normal = crate::winstate::Geo { x: p.x, y: p.y, w: s.width, h: s.height, max: maximized, auto: false };
            *st.main_normal.lock().unwrap_or_else(|e| e.into_inner()) = Some(normal);
        }
        if maximized {
            let _ = w.unmaximize();
        }
        let _ = w.set_min_size(Some(tauri::LogicalSize::new(220.0, 420.0)));
        match st.winstate.get(&["main:windows".to_string()]) {
            Some(g) => crate::winstate::apply_to_window(&app, &w, &crate::winstate::Geo { max: false, ..g }),
            None => {
                let width = if width.is_finite() { width.clamp(220.0, 900.0) } else { 280.0 };
                let _ = w.set_size(tauri::LogicalSize::new(width, size.map(|s| s.height).unwrap_or(760.0)));
            }
        }
    } else {
        let was_narrow = st.main_narrow.swap(false, Ordering::SeqCst);
        let _ = w.set_min_size(Some(tauri::LogicalSize::new(720.0, 420.0)));
        if !was_narrow {
            return Ok(());
        }
        let normal = st.main_normal.lock().unwrap_or_else(|e| e.into_inner()).take();
        match normal.or_else(|| st.winstate.get(&["main:tabs".to_string()])) {
            Some(g) => crate::winstate::apply_to_window(&app, &w, &g),
            None => {
                if let Some(s) = size.filter(|s| s.width < 720.0) {
                    let _ = w.set_size(tauri::LogicalSize::new(1200.0, s.height.max(760.0)));
                }
            }
        }
    }
    Ok(())
}

/// A window's outer rectangle in physical pixels.
fn outer_rect(w: &WebviewWindow) -> Option<crate::arrange::Rect> {
    let (p, s) = (w.outer_position().ok()?, w.outer_size().ok()?);
    Some(crate::arrange::Rect { x: p.x as f64, y: p.y as f64, w: s.width as f64, h: s.height as f64 })
}

fn area_of(m: &tauri::Monitor) -> crate::arrange::Area {
    let r = m.work_area();
    crate::arrange::Area {
        rect: crate::arrange::Rect { x: r.position.x as f64, y: r.position.y as f64, w: r.size.width as f64, h: r.size.height as f64 },
        scale: m.scale_factor(),
    }
}

/// Put a window exactly on a rectangle (physical pixels): position of the frame, size of the
/// content. On Windows the frame includes invisible resize borders (left, right, bottom), which
/// are allowed to overlap the neighbours so the visible edges touch.
/// Returns the geometry as `WinState::record` will measure it (logical: frame position, content
/// size), to recognise the window as placed by the app.
fn place_window(w: &WebviewWindow, r: crate::arrange::Rect) -> Option<crate::winstate::Geo> {
    if w.is_maximized().unwrap_or(false) {
        let _ = w.unmaximize();
    }
    let (Ok(outer), Ok(inner)) = (w.outer_size(), w.inner_size()) else { return None };
    let dw = outer.width.saturating_sub(inner.width) as f64;
    let dh = outer.height.saturating_sub(inner.height) as f64;
    let b = if cfg!(target_os = "windows") { (dw / 2.0).floor() } else { 0.0 };
    let (x, y) = ((r.x - b) as i32, r.y as i32);
    let (iw, ih) = ((r.w + 2.0 * b - dw).max(200.0) as u32, (r.h + b - dh).max(150.0) as u32);
    let _ = w.set_position(tauri::PhysicalPosition::new(x, y));
    let _ = w.set_size(tauri::PhysicalSize::new(iw, ih));
    let sf = w.scale_factor().unwrap_or(1.0);
    Some(crate::winstate::Geo {
        x: (x as f64 / sf).round(),
        y: (y as f64 / sf).round(),
        w: (iw as f64 / sf).round(),
        h: (ih as f64 / sf).round(),
        max: false,
        auto: true,
    })
}

/// Separate-windows mode: arrange the windows over the screens (DECISIONS D33). `all` ("Organize
/// windows"): the sidebar at the left of its monitor (full height, `sidebar_width` logical px)
/// and every terminal window in the grid. Otherwise: windows the user placed keep their place
/// (unless on top of another one); windows without a place, windows placed by the app and not
/// moved since, and duplicates share the free space (least dense grid with enough free cells,
/// other monitors, then cascade at distinct places). The sidebar only moves if it has no
/// remembered place in this mode. `order`: session ids in tab order. One arrangement at a time.
#[tauri::command]
pub async fn windows_arrange(app: AppHandle, w: WebviewWindow, st: S<'_>, all: bool, order: Vec<String>, sidebar_width: f64) -> AppResult<()> {
    use crate::arrange::{assign_free, Area, Rect};
    main_only(&w)?;
    st.require_unlocked()?;
    if !st.read(|s| s.window_mode).await? || order.len() > 10_000 {
        return Ok(());
    }
    let _one_at_a_time = st.arrange_lock.lock().await;
    let Some(mon) = w.current_monitor().ok().flatten() else { return Ok(()) };
    let home = area_of(&mon);
    let wa = home.rect;
    // The sidebar.
    let side = if all || st.winstate.get(&["main:windows".to_string()]).is_none() {
        let width = if sidebar_width.is_finite() { sidebar_width.clamp(220.0, 900.0) } else { 280.0 };
        let r = Rect { x: wa.x, y: wa.y, w: (width * home.scale).round(), h: wa.h };
        let _ = place_window(&w, r);
        r
    } else {
        outer_rect(&w).unwrap_or(Rect { x: wa.x, y: wa.y, w: 0.0, h: wa.h })
    };
    // Terminals on the sidebar's monitor go beside it (on the wider side).
    let mut first = wa;
    if side.x + side.w / 2.0 < wa.x + wa.w / 2.0 {
        let left = (side.x + side.w).clamp(wa.x, wa.x + wa.w);
        first = Rect { x: left, w: wa.x + wa.w - left, ..wa };
    } else {
        first.w = (side.x - wa.x).clamp(0.0, wa.w);
    }
    let mut areas = vec![Area { rect: first, scale: home.scale }];
    // The other monitors, left to right.
    let mut others: Vec<Area> = app
        .available_monitors()
        .unwrap_or_default()
        .iter()
        .filter(|m| m.position() != mon.position() || m.size() != mon.size())
        .map(area_of)
        .collect();
    others.sort_by(|a, b| a.rect.x.total_cmp(&b.rect.x).then(a.rect.y.total_cmp(&b.rect.y)));
    areas.extend(others);
    // Terminal windows in tab order (unknown ones last).
    let mut wins: Vec<(usize, String, WebviewWindow)> = st
        .detached
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .iter()
        .filter_map(|(label, sid)| {
            let i = order.iter().position(|o| o == sid).unwrap_or(usize::MAX);
            app.get_webview_window(label).map(|win| (i, label.clone(), win))
        })
        .collect();
    wins.sort_by(|a, b| a.0.cmp(&b.0).then(a.1.cmp(&b.1)));
    let needs = st.needs_place.lock().unwrap_or_else(|e| e.into_inner()).clone();
    // Kept: placed by the user and not on top of an earlier kept window. The rest flows.
    let tol = 24.0 * home.scale;
    let mut kept: Vec<Rect> = Vec::new();
    let mut flow = Vec::new();
    for (_, label, win) in &wins {
        let user_placed = !all && !needs.contains(label) && !st.winstate.is_auto(label);
        match outer_rect(win) {
            Some(r) if user_placed && !kept.iter().any(|k| k.same_place(&r, tol)) => kept.push(r),
            _ => flow.push((label, win)),
        }
    }
    let mut placed = Vec::new();
    for ((label, win), r) in flow.iter().zip(assign_free(&areas, &kept, flow.len())) {
        if let Some(g) = place_window(win, r) {
            st.winstate.placed_auto(label, g);
        }
        placed.push((*label).clone());
    }
    let mut n = st.needs_place.lock().unwrap_or_else(|e| e.into_inner());
    for l in placed {
        n.remove(&l);
    }
    Ok(())
}

/// Leaving the mode: every detached terminal window becomes a tab again.
#[tauri::command]
pub async fn windows_reattach_all(app: AppHandle, w: WebviewWindow, st: S<'_>) -> AppResult<()> {
    main_only(&w)?;
    st.require_unlocked()?;
    let labels: Vec<String> = st.detached.lock().unwrap_or_else(|e| e.into_inner()).keys().cloned().collect();
    for l in labels {
        if let Some(win) = app.get_webview_window(&l) {
            reattach_window(&app, &st, &win, None);
        }
    }
    Ok(())
}

// ------------------------------------------------------------------ dialog windows

/// What a dialog window shows (from its label) and the files to import it was opened with.
#[derive(Serialize)]
pub struct DialogInit {
    kind: String,
    id: Option<String>,
    paths: Vec<String>,
}

fn dialog_label(kind: &str, id: Option<&str>) -> AppResult<String> {
    let id_ok = |i: &str| !i.is_empty() && i.len() <= 64 && i.chars().all(|c| c.is_ascii_alphanumeric() || c == '-');
    match (kind, id) {
        ("settings" | "import", None) => Ok(format!("{DLG}{kind}")),
        ("host" | "profile", Some(i)) if id_ok(i) => Ok(format!("{DLG}{kind}-{i}")),
        _ => Err(AppError::invalid("Invalid dialog.")),
    }
}

/// Open (or bring to the front) a dialog window: Settings, Import (optionally with dropped
/// files, added to an open Import window), or the editor of a host / manual connection
/// (`id` = host id, manual connection id or "new"). One window per item.
#[tauri::command]
pub async fn dialog_open(
    app: AppHandle,
    w: WebviewWindow,
    st: S<'_>,
    kind: String,
    id: Option<String>,
    paths: Option<Vec<String>>,
) -> AppResult<()> {
    main_only(&w)?;
    st.require_unlocked()?;
    let label = dialog_label(&kind, id.as_deref())?;
    let paths: Vec<String> = paths.unwrap_or_default().into_iter().filter(|p| !p.is_empty() && p.len() <= 4096).take(1000).collect();
    let title = match (kind.as_str(), id.as_deref()) {
        ("settings", _) => "Settings".to_string(),
        ("import", _) => "Import hosts".to_string(),
        ("profile", Some("new")) => "New manual connection".to_string(),
        ("host", Some(i)) => st
            .read(|s| s.hosts.iter().find(|h| h.id == i).map(|h| format!("Edit {}", h.address)))
            .await?
            .ok_or_else(|| AppError::NotFound("host".into()))?,
        (_, Some(i)) => st
            .read(|s| s.profiles.iter().find(|p| p.id == i).map(|p| format!("Edit {}", p.name)))
            .await?
            .ok_or_else(|| AppError::NotFound("connection".into()))?,
        _ => return Err(AppError::invalid("Invalid dialog.")),
    };
    if let Some(existing) = app.get_webview_window(&label) {
        if !paths.is_empty() {
            // No payload (other windows could listen to it): the dialog takes them.
            st.dialog_paths.lock().unwrap_or_else(|e| e.into_inner()).entry(label.clone()).or_default().extend(paths);
            let _ = app.emit_to(label.as_str(), "import-paths", ());
        }
        let _ = existing.unminimize();
        let _ = existing.show();
        let _ = existing.set_focus();
        return Ok(());
    }
    st.dialog_paths.lock().unwrap_or_else(|e| e.into_inner()).insert(label.clone(), paths);
    let (width, height) = match kind.as_str() {
        "settings" => (880.0, 680.0),
        "import" => (820.0, 640.0),
        "profile" => (780.0, 700.0),
        _ => (600.0, 560.0),
    };
    // Where this kind of window was last time, else centred.
    let keys = vec![format!("dlg:{kind}")];
    let geo = st.winstate.get(&keys);
    let make = || {
        let b = tauri::WebviewWindowBuilder::new(&app, &label, tauri::WebviewUrl::App("index.html".into()))
            .title(format!("{title} - Cernux"))
            .inner_size(width, height)
            .min_inner_size(420.0, 320.0);
        match &geo {
            Some(g) => crate::winstate::apply_to_builder(&app, b, g, 0.0),
            None => b.center(),
        }
    };
    // Belongs to the visible main window (stays above it, placed over it).
    let b = match app.get_webview_window(MAIN).filter(|m| m.is_visible().unwrap_or(false)) {
        Some(main) => make().parent(&main).unwrap_or_else(|_| make()),
        None => make(),
    };
    match b.build() {
        Err(_) => {
            st.dialog_paths.lock().unwrap_or_else(|e| e.into_inner()).remove(&label);
            Err(AppError::Other("Could not open a new window.".into()))
        }
        Ok(win) if !st.is_unlocked() => {
            let _ = win.destroy();
            Err(AppError::Locked)
        }
        Ok(win) => {
            crate::brand::decorate(&app, &win);
            st.winstate.register(&label, keys);
            Ok(())
        }
    }
}

/// Called by a dialog window to learn what it shows.
#[tauri::command]
pub async fn dialog_init(w: WebviewWindow, st: S<'_>) -> AppResult<DialogInit> {
    st.require_unlocked()?;
    let rest = w.label().strip_prefix(DLG).ok_or(AppError::Forbidden)?;
    let (kind, id) = match rest.split_once('-') {
        Some((k, i)) => (k.to_string(), Some(i.to_string())),
        None => (rest.to_string(), None),
    };
    let paths = st.dialog_paths.lock().unwrap_or_else(|e| e.into_inner()).remove(w.label()).unwrap_or_default();
    Ok(DialogInit { kind, id, paths })
}

/// Files dropped on the main window while this Import dialog was open (see "import-paths").
#[tauri::command]
pub async fn dialog_take_paths(w: WebviewWindow, st: S<'_>) -> AppResult<Vec<String>> {
    st.require_unlocked()?;
    if !w.label().starts_with(DLG) {
        return Err(AppError::Forbidden);
    }
    Ok(st.dialog_paths.lock().unwrap_or_else(|e| e.into_inner()).remove(w.label()).unwrap_or_default())
}

/// Source files synced in the background since the last call (see "sources-synced").
#[tauri::command]
pub async fn sources_reports_take(w: WebviewWindow, st: S<'_>) -> AppResult<Vec<crate::sources::SyncReport>> {
    main_only(&w)?;
    st.require_unlocked()?;
    Ok(std::mem::take(&mut *st.sync_reports.lock().unwrap_or_else(|e| e.into_inner())))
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
    // Answering "Become root"'s one-time sudo prompt: the entry may be remembered for this
    // host once the root shell opens (D42).
    let sudo_prompt = s.sudo_prompt_shown();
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
    let sudo_prompt = sudo_prompt && s.sudo_prompt_shown();
    let mut line = zeroize::Zeroizing::new(Vec::with_capacity(r.password.len() + 1));
    line.extend_from_slice(r.password.as_bytes());
    line.push(b'\r');
    s.send(&line).await?;
    if sudo_prompt {
        let title: String = r.title.unwrap_or_else(|| "entry".into()).chars().filter(|c| !c.is_control()).take(120).collect();
        s.set_sudo_typed(Some(crate::ssh::TypedEntry { provider_id: provider_id.to_string(), credential_ref: credential_ref.to_string(), title }));
        s.set_sudo_ui(None);
    }
    Ok(())
}

/// Answer the "Become root" bar: remember the entry that opened the root shell for this host or
/// manual connection (`remember`), or just close the bar (D42).
#[tauri::command]
pub async fn session_sudo_answer(w: WebviewWindow, st: S<'_>, session_id: String, remember: bool) -> AppResult<()> {
    st.require_unlocked()?;
    session_window_ok(&st, &w, &session_id)?;
    sudo_answer(&st, &session_id, remember).await
}

pub(crate) async fn sudo_answer(st: &AppState, session_id: &str, remember: bool) -> AppResult<()> {
    let s = st.sessions.get(session_id)?;
    if remember {
        let Some(crate::ssh::SudoUi::Remember { provider_id, credential_ref, title, .. }) = s.sudo_ui() else {
            return Err(AppError::invalid("There is no entry to remember."));
        };
        if !s.meta.allowed.contains(&provider_id) {
            return Err(AppError::invalid("This password manager is not allowed for this host."));
        }
        let subject = s.meta.subject.clone();
        st.mutate(move |state| {
            let c = state.sudo_config_mut(&subject)?;
            c.source = SudoSource::ProviderRef { provider_id, credential_ref, title: Some(title) };
            Ok(())
        })
        .await?;
    }
    s.set_sudo_ui(None);
    Ok(())
}

// ------------------------------------------------------------------ AI assistants (D43)

/// The assistants' state of the tabs: every tab for the main window, its own session for a
/// detached terminal window. Never anything an assistant sent (commands are only in the bars).
#[tauri::command]
pub async fn ai_status(w: WebviewWindow, st: S<'_>) -> AppResult<Vec<crate::ai::TabStatus>> {
    st.require_unlocked()?;
    let all = st.ai.status(&st);
    if w.label() == MAIN {
        return Ok(all);
    }
    let own = st.detached.lock().unwrap_or_else(|e| e.into_inner()).get(w.label()).cloned();
    Ok(all.into_iter().filter(|t| own.as_deref() == Some(t.session_id.as_str())).collect())
}

/// The user's answer to an assistant's consent bar in a tab (allowed choices, and "never", are
/// saved in the host's settings for that assistant).
#[tauri::command]
pub async fn ai_consent(w: WebviewWindow, st: S<'_>, session_id: String, id: u64, answer: crate::ai::ConsentAnswer) -> AppResult<()> {
    st.require_unlocked()?;
    session_window_ok(&st, &w, &session_id)?;
    st.touch();
    let subject = st.sessions.get(&session_id)?.meta.subject.clone();
    if let Some((ai, cfg)) = st.ai.answer_consent(&session_id, id, answer)? {
        if !subject.is_empty() {
            // The host, manual connection or assistant may have been removed meanwhile.
            let _ = st
                .mutate(move |s| {
                    if s.ai_clients.iter().any(|c| c.id == ai) {
                        // "Open its terminal as root" is only set in the host's settings.
                        let root = cfg.access != AiAccess::Forbidden && s.ai_config(&subject, &ai).is_ok_and(|c| c.root);
                        s.set_ai_config(&subject, &ai, AiConfig { root, ..cfg })?;
                    }
                    Ok(())
                })
                .await;
        }
    }
    Ok(())
}

/// The main window's flow for a connection an AI assistant asked for ended (connected or not).
#[tauri::command]
pub fn ai_open_done(w: WebviewWindow, st: S<'_>, id: u64) -> AppResult<()> {
    if w.label() != MAIN {
        return Err(AppError::Forbidden);
    }
    st.ai.open_done(id);
    Ok(())
}

/// The user's answer to an approval bar.
#[tauri::command]
pub async fn ai_approve(w: WebviewWindow, st: S<'_>, session_id: String, id: u64, run: bool) -> AppResult<()> {
    st.require_unlocked()?;
    session_window_ok(&st, &w, &session_id)?;
    st.touch();
    st.ai.answer_approval(&session_id, id, run)
}

/// Tab button "Stop": refuse what is asked, Ctrl+C to what runs.
#[tauri::command]
pub async fn ai_stop(w: WebviewWindow, st: S<'_>, session_id: String) -> AppResult<()> {
    st.require_unlocked()?;
    session_window_ok(&st, &w, &session_id)?;
    st.ai.stop(&st, &session_id).await;
    Ok(())
}

/// Tab button "Revoke": the session is asked again next time.
#[tauri::command]
pub async fn ai_revoke(w: WebviewWindow, st: S<'_>, session_id: String) -> AppResult<()> {
    st.require_unlocked()?;
    session_window_ok(&st, &w, &session_id)?;
    st.ai.revoke(&st, &session_id);
    Ok(())
}

#[derive(Serialize)]
pub struct AiListening {
    listening: bool,
    error: Option<String>,
}

/// Settings › AI assistants: whether Cernux listens.
#[tauri::command]
pub async fn ai_listening(w: WebviewWindow, st: S<'_>) -> AppResult<AiListening> {
    data_window(&w)?;
    st.require_unlocked()?;
    let (listening, error) = st.ai.listening();
    Ok(AiListening { listening, error })
}

/// A registered assistant's name: shown in bars and tab titles, so short and plain.
fn clean_ai_name(s: &crate::model::State, name: &str, except: Option<&str>) -> AppResult<String> {
    let n = name.trim();
    if n.is_empty() || n.chars().count() > 40 {
        return Err(AppError::invalid("Give the assistant a name of at most 40 characters."));
    }
    if n.chars().any(|c| c.is_control() || crate::ai::screen::is_invisible(c)) {
        return Err(AppError::invalid("The name contains invisible or control characters."));
    }
    if s.ai_clients.iter().any(|c| Some(c.id.as_str()) != except && c.name.to_lowercase() == n.to_lowercase()) {
        return Err(AppError::invalid("Another assistant already has this name."));
    }
    Ok(n.to_string())
}

fn new_ai_key() -> Sensitive {
    Sensitive::new(hex::encode(crate::vault::rand_bytes::<32>()))
}

/// Register an assistant (it gets a new key). Returns its id.
#[tauri::command]
pub async fn ai_client_add(w: WebviewWindow, st: S<'_>, kind: AiKind, name: String) -> AppResult<String> {
    data_window(&w)?;
    st.require_unlocked()?;
    st.mutate(move |s| {
        if s.ai_clients.len() >= 32 {
            return Err(AppError::invalid("Too many assistants."));
        }
        let name = clean_ai_name(s, &name, None)?;
        let id = new_id();
        s.ai_clients.push(AiClient { id: id.clone(), name, kind, enabled: true });
        s.ai_secrets.insert(id.clone(), new_ai_key());
        Ok(id)
    })
    .await
}

/// Rename, turn on or off. Turning it off ends its connections now.
#[tauri::command]
pub async fn ai_client_update(w: WebviewWindow, st: S<'_>, id: String, name: Option<String>, enabled: Option<bool>) -> AppResult<()> {
    data_window(&w)?;
    st.require_unlocked()?;
    let id2 = id.clone();
    let renamed = st
        .mutate(move |s| {
            let name = match name {
                Some(n) => Some(clean_ai_name(s, &n, Some(&id2))?),
                None => None,
            };
            let c = s.ai_clients.iter_mut().find(|c| c.id == id2).ok_or_else(|| AppError::NotFound("assistant".into()))?;
            if let Some(n) = &name {
                c.name = n.clone();
            }
            if let Some(e) = enabled {
                c.enabled = e;
            }
            Ok(name)
        })
        .await?;
    if let Some(n) = renamed {
        st.ai.rename_ai(&id, &n);
    }
    if enabled == Some(false) {
        st.ai.disconnect_ai(&id);
    }
    Ok(())
}

/// A new key: the old one stops working (its connections end now); the assistant must be set
/// up again.
#[tauri::command]
pub async fn ai_client_new_key(w: WebviewWindow, st: S<'_>, id: String) -> AppResult<()> {
    data_window(&w)?;
    st.require_unlocked()?;
    let id2 = id.clone();
    st.mutate(move |s| {
        if !s.ai_clients.iter().any(|c| c.id == id2) {
            return Err(AppError::NotFound("assistant".into()));
        }
        s.ai_secrets.insert(id2, new_ai_key());
        Ok(())
    })
    .await?;
    st.ai.disconnect_ai(&id);
    Ok(())
}

/// Remove an assistant: its key, its settings on every host, its connections.
#[tauri::command]
pub async fn ai_client_remove(w: WebviewWindow, st: S<'_>, id: String) -> AppResult<()> {
    data_window(&w)?;
    st.require_unlocked()?;
    let id2 = id.clone();
    st.mutate(move |s| {
        s.ai_clients.retain(|c| c.id != id2);
        s.prune_ai_configs();
        Ok(())
    })
    .await?;
    st.ai.disconnect_ai(&id);
    Ok(())
}

#[derive(Serialize)]
pub struct AiSetupView {
    /// None: no key (restored from a backup without credentials): make a new one first.
    setup: Option<crate::ai::bundle::Setup>,
    /// The path of this program could not be found.
    no_program: bool,
}

/// How to set the assistant up (contains its key: shown on request, in Settings only).
#[tauri::command]
pub async fn ai_client_setup(w: WebviewWindow, st: S<'_>, id: String) -> AppResult<AiSetupView> {
    data_window(&w)?;
    st.require_unlocked()?;
    let (c, key) = st
        .read(move |s| {
            let c = s.ai_clients.iter().find(|c| c.id == id).cloned().ok_or_else(|| AppError::NotFound("assistant".into()))?;
            let key = s.ai_secrets.get(&c.id).map(|k| Sensitive::new(k.expose().to_string()));
            Ok::<_, AppError>((c, key))
        })
        .await??;
    let Some(key) = key.filter(|k| !k.is_empty()) else { return Ok(AiSetupView { setup: None, no_program: false }) };
    let setup = crate::ai::bundle::setup(&c, key.expose());
    Ok(AiSetupView { no_program: setup.is_none(), setup })
}

/// Save the Claude Desktop bundle (.mcpb, with the assistant's key) where the user chose.
#[tauri::command]
pub async fn ai_bundle_save(w: WebviewWindow, st: S<'_>, id: String, path: String) -> AppResult<()> {
    data_window(&w)?;
    st.require_unlocked()?;
    let p = std::path::PathBuf::from(clean_path(&path).ok_or_else(|| AppError::invalid("Choose where to save the file."))?);
    if !p.is_absolute() || p.extension().and_then(|e| e.to_str()) != Some("mcpb") {
        return Err(AppError::invalid("The file name must end with .mcpb."));
    }
    let key = st
        .read(move |s| s.ai_secrets.get(&id).filter(|k| !k.is_empty()).map(|k| Sensitive::new(k.expose().to_string())))
        .await?
        .ok_or_else(|| AppError::invalid("This assistant has no key: make a new one first."))?;
    tokio::task::spawn_blocking(move || crate::ai::bundle::write_bundle(&p, key.expose()))
        .await
        .map_err(|_| AppError::Other("internal error".into()))?
        .map_err(|e| AppError::Other(format!("Could not write the extension: {e}")))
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
    // Where this host's SFTP window was last time (else the last SFTP window).
    let subject = st.sftp.get(sftp_id).map(|c| c.subject.clone()).unwrap_or_default();
    let mut keys = vec!["sftp".to_string()];
    if !subject.is_empty() && subject.len() <= 80 {
        keys.insert(0, format!("sftp:{subject}"));
    }
    let mut b = tauri::WebviewWindowBuilder::new(app, &label, tauri::WebviewUrl::App("index.html".into()))
        .title(format!("SFTP - {title}"))
        .inner_size(1100.0, 680.0)
        .min_inner_size(640.0, 360.0);
    if let Some(g) = st.winstate.get(&keys) {
        b = crate::winstate::apply_to_builder(app, b, &g, 28.0 * st.winstate.open_with_key(&keys[0]).min(8) as f64);
    }
    st.winstate.register(&label, keys);
    b.build()
        .map_err(|_| {
            st.sftp_windows.lock().unwrap_or_else(|e| e.into_inner()).remove(&label);
            AppError::Other("Could not open the SFTP window.".into())
        })
        .and_then(|win| {
            if st.is_unlocked() {
                crate::brand::decorate(app, &win);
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
    // The main window, or the detached terminal window of that session (its SFTP button).
    st.require_unlocked()?;
    session_window_ok(&st, &w, &session_id)?;
    let epoch = st.epoch();
    let s = st.sessions.get(&session_id)?;
    let ch = s.open_channel().await?;
    let c = st.sftp.register(s.title.clone(), s.meta.subject.clone(), ch, None).await?;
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
    /// Folders shown last time for this host (None: start at home).
    remote_start: Option<String>,
    local_start: Option<String>,
    /// Recent folders for this host, most recent first.
    recent_remote: Vec<String>,
    recent_local: Vec<String>,
}

#[tauri::command]
pub async fn sftp_window_info(w: WebviewWindow, st: S<'_>) -> AppResult<SftpWindowInfo> {
    st.require_unlocked()?;
    let id = st.sftp_windows.lock().unwrap_or_else(|e| e.into_inner()).get(w.label()).cloned().ok_or(AppError::Forbidden)?;
    let c = st.sftp.get(&id)?;
    let saved = if c.subject.is_empty() { None } else { st.read(|s| s.sftp_paths.get(&c.subject).cloned()).await? };
    let saved = saved.unwrap_or_default();
    Ok(SftpWindowInfo {
        sftp_id: id,
        title: c.title.clone(),
        remote_home: c.home.clone(),
        local_home: crate::sftp::local_home(),
        remote_start: saved.remote,
        local_start: saved.local,
        recent_remote: saved.recent_remote,
        recent_local: saved.recent_local,
    })
}

fn clean_sftp_path(p: Option<String>) -> AppResult<Option<String>> {
    match p {
        Some(p) if p.len() > 4096 || p.chars().any(|c| c.is_control()) => Err(AppError::invalid("Invalid path.")),
        Some(p) if p.is_empty() => Ok(None),
        other => Ok(other),
    }
}

/// The SFTP window shows new folders: remember them for this host (encrypted vault). Only the
/// window of that SFTP session; folders of hosts that no longer exist are dropped.
#[tauri::command]
pub async fn sftp_save_paths(w: WebviewWindow, st: S<'_>, sftp_id: String, local: Option<String>, remote: Option<String>) -> AppResult<()> {
    st.require_unlocked()?;
    sftp_window_ok(&st, &w, &sftp_id)?;
    let (local, remote) = (clean_sftp_path(local)?, clean_sftp_path(remote)?);
    let subject = st.sftp.get(&sftp_id)?.subject.clone();
    if subject.is_empty() {
        return Ok(());
    }
    st.mutate_quiet(move |s| {
        let exists = |k: &str| match k.strip_prefix("p:") {
            Some(p) => s.profiles.iter().any(|x| x.id == p),
            None => s.hosts.iter().any(|h| h.id == k),
        };
        if !exists(&subject) {
            return Ok(());
        }
        let keep: Vec<String> = s.sftp_paths.keys().filter(|k| exists(k)).cloned().collect();
        s.sftp_paths.retain(|k, _| keep.contains(k));
        let e = s.sftp_paths.entry(subject).or_default();
        if local.is_some() {
            e.local = local;
        }
        if remote.is_some() {
            e.remote = remote;
        }
        Ok(())
    })
    .await
}

/// Add a folder to (or remove it from) this host's recent folders of one side ("local" or
/// "remote"), for the SFTP window of that session only. Returns the updated list.
#[tauri::command]
pub async fn sftp_recent(w: WebviewWindow, st: S<'_>, sftp_id: String, side: String, path: String, remove: bool) -> AppResult<Vec<String>> {
    st.require_unlocked()?;
    sftp_window_ok(&st, &w, &sftp_id)?;
    let Some(path) = clean_sftp_path(Some(path))? else { return Err(AppError::invalid("Invalid path.")) };
    if side != "local" && side != "remote" {
        return Err(AppError::invalid("Invalid side."));
    }
    let subject = st.sftp.get(&sftp_id)?.subject.clone();
    if subject.is_empty() {
        return Ok(vec![]);
    }
    st.mutate_quiet(move |s| {
        let known = match subject.strip_prefix("p:") {
            Some(p) => s.profiles.iter().any(|x| x.id == p),
            None => s.hosts.iter().any(|h| h.id == subject),
        };
        if !known {
            return Ok(vec![]);
        }
        let e = s.sftp_paths.entry(subject).or_default();
        let list = if side == "local" { &mut e.recent_local } else { &mut e.recent_remote };
        list.retain(|p| p != &path);
        if !remove {
            list.insert(0, path);
            list.truncate(crate::model::MAX_SFTP_RECENT);
        }
        Ok(list.clone())
    })
    .await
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
    transfer_id: String,
    on_event: Channel<crate::sftp::TransferEvent>,
) -> AppResult<()> {
    st.require_unlocked()?;
    sftp_window_ok(&st, &w, &sftp_id)?;
    let c = st.sftp.get(&sftp_id)?;
    let cancel = st.sftp.start_transfer(&sftp_id, &transfer_id)?;
    let r = crate::sftp::upload(&c, locals, &remote_dir, overwrite, &on_event, &cancel).await;
    st.sftp.end_transfer(&transfer_id);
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
    transfer_id: String,
    on_event: Channel<crate::sftp::TransferEvent>,
) -> AppResult<()> {
    st.require_unlocked()?;
    sftp_window_ok(&st, &w, &sftp_id)?;
    let c = st.sftp.get(&sftp_id)?;
    let remotes = names.iter().filter(|n| crate::sftp::safe_name(n)).map(|n| crate::sftp::remote_join(&remote_dir, n)).collect();
    let cancel = st.sftp.start_transfer(&sftp_id, &transfer_id)?;
    let r = crate::sftp::download(&c, remotes, &local_dir, overwrite, &on_event, &cancel).await;
    st.sftp.end_transfer(&transfer_id);
    r
}

/// Delete files of a local folder from the SFTP window (only SFTP windows): Delete = to the
/// Recycle Bin / Trash, Shift+Delete = permanently. The window asks first.
#[tauri::command]
pub async fn sftp_delete_local(w: WebviewWindow, st: S<'_>, dir: String, names: Vec<String>, permanent: bool) -> AppResult<()> {
    st.require_unlocked()?;
    if !st.sftp_windows.lock().unwrap_or_else(|e| e.into_inner()).contains_key(w.label()) {
        return Err(AppError::Forbidden);
    }
    crate::sftp::delete_local(&dir, &names, permanent).await
}

/// New folder in a local folder from the SFTP window (only SFTP windows).
#[tauri::command]
pub async fn sftp_mkdir_local(w: WebviewWindow, st: S<'_>, dir: String, name: String) -> AppResult<()> {
    st.require_unlocked()?;
    if !st.sftp_windows.lock().unwrap_or_else(|e| e.into_inner()).contains_key(w.label()) {
        return Err(AppError::Forbidden);
    }
    if !crate::sftp::safe_local_name(&name) {
        return Err(AppError::invalid("Invalid folder name."));
    }
    let base = std::path::PathBuf::from(crate::model::clean_path(&dir).ok_or_else(|| AppError::invalid("Invalid local folder."))?);
    let p = base.join(&name);
    std::fs::create_dir(&p).map_err(|e| AppError::Other(format!("{}: {e}", p.display())))
}

/// Rename a file/folder of a local folder from the SFTP window (only SFTP windows). Never
/// replaces an existing item.
#[tauri::command]
pub async fn sftp_rename_local(w: WebviewWindow, st: S<'_>, dir: String, from: String, to: String) -> AppResult<()> {
    st.require_unlocked()?;
    if !st.sftp_windows.lock().unwrap_or_else(|e| e.into_inner()).contains_key(w.label()) {
        return Err(AppError::Forbidden);
    }
    if !crate::sftp::safe_name(&from) || !crate::sftp::safe_local_name(&to) {
        return Err(AppError::invalid("Invalid name."));
    }
    let base = std::path::PathBuf::from(crate::model::clean_path(&dir).ok_or_else(|| AppError::invalid("Invalid local folder."))?);
    let (a, b) = (base.join(&from), base.join(&to));
    // Never replaces another item (also not between a check and the rename); a case-only rename
    // of the same file is allowed.
    match crate::sftp::rename_no_replace(&a, &b) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => Err(AppError::invalid(format!("{to} already exists."))),
        Err(e) => Err(AppError::Other(format!("{}: {e}", a.display()))),
    }
}

/// Stop a running transfer of this SFTP window (the file being copied is deleted).
#[tauri::command]
pub async fn sftp_cancel(w: WebviewWindow, st: S<'_>, sftp_id: String, transfer_id: String) -> AppResult<bool> {
    sftp_window_ok(&st, &w, &sftp_id)?;
    Ok(st.sftp.cancel_transfer(&sftp_id, &transfer_id))
}

/// Window destroyed (user closed a detached window): give the session back to main.
pub fn on_window_destroyed(app: &AppHandle, label: &str) {
    let st = app.state::<Arc<AppState>>();
    if label.starts_with(DLG) {
        st.dialog_paths.lock().unwrap_or_else(|e| e.into_inner()).remove(label);
        return;
    }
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
            let _ = app.emit_to(MAIN, "session-reattach", ReattachEvent { session_id: sid, x: None });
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
            ai: Default::default(),
        };
        s.hosts.push(mk("a", &["i1"]));
        s.hosts.push(mk("bb", &["i1", "i2"]));
        detach_hosts(&mut s, "i1", None);
        assert_eq!(s.hosts.len(), 1);
        assert_eq!(s.hosts[0].inventory_ids, vec!["i2".to_string()]);
    }

    #[test]
    fn tokens_of_deleted_live_sources_are_pruned() {
        let mut s = crate::model::State::new_default();
        let spec = LiveSourceSpec {
            id: None,
            inventory_id: None,
            context_id: None,
            new_context_name: None,
            list_name: None,
            kind: LiveSourceKind::Zabbix,
            name: "Zabbix".into(),
            url: "https://zbx.example.test".into(),
            token_id: None,
            filter: vec![],
            ca_cert_path: None,
            cert_sha256: None,
            sync_minutes: 30,
        };
        let live = live_from_spec(&spec, None);
        let id = live.id.clone();
        s.inventories.push(Inventory {
            id: "i".into(),
            context_id: "c".into(),
            name: "inv".into(),
            sources: vec![],
            created_at: 0,
            updated_at: 0,
            source_files: vec![],
            kept: vec![],
            live_sources: vec![live],
        });
        s.source_secrets.insert(id.clone(), Sensitive::new("t".into()));
        s.source_secrets.insert("left-behind".into(), Sensitive::new("old".into()));
        prune_source_secrets(&mut s);
        assert_eq!(s.source_secrets.keys().collect::<Vec<_>>(), vec![&id], "only the token of a source that still exists");
        s.inventories.clear();
        prune_source_secrets(&mut s);
        assert!(s.source_secrets.is_empty());
    }
}
