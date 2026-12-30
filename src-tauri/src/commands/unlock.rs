//! Vault: create, unlock, lock, password change, export.

#[allow(unused_imports)]
use super::*;

#[derive(Serialize)]
pub struct VaultStatus {
    pub(super) exists: bool,
    pub(super) unlocked: bool,
    pub(super) version: String,
    pub(super) min_password_chars: usize,
    /// The data was copied from SSH Client (the app's former name) at this start (D35).
    pub(super) legacy_imported: bool,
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
    st.create(password).await?;
    crate::tunnels::after_unlock(st.inner()).await;
    Ok(())
}

#[tauri::command]
pub async fn vault_unlock(w: WebviewWindow, st: S<'_>, password: String) -> AppResult<()> {
    main_only(&w)?;
    st.unlock(password).await?;
    crate::tunnels::after_unlock(st.inner()).await;
    Ok(())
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
pub(super) fn backup_path(st: &AppState, path: &str) -> AppResult<std::path::PathBuf> {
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
    pub(super) created_at: u64,
    pub(super) includes_secrets: bool,
    pub(super) contexts: usize,
    pub(super) inventories: usize,
    pub(super) hosts: usize,
    pub(super) profiles: usize,
    pub(super) providers: usize,
    pub(super) known_hosts: usize,
    /// What it would change here that deserves a look (see `backup_review`).
    pub(super) review: Vec<String>,
    /// SHA-256 of the file: only the file that was checked is restored.
    pub(super) digest: String,
}

/// What a backup brings that is not here now and could send credentials elsewhere, run a program
/// or trust a server: shown before it replaces everything. (Names are the backup's: cleaned.)
pub(super) fn backup_review(cur: &crate::model::State, new: &crate::model::State) -> Vec<String> {
    use crate::model::{AiAccess, AiConfig};
    let c = |x: &str| crate::ai::screen::clean_display(x, 200);
    let mut out = Vec::new();
    for p in &new.providers {
        if cur.providers.iter().any(|o| o.id == p.id && o.same_secret_scope(p)) {
            continue;
        }
        let parts = [
            ("server", &p.server_url),
            ("program", &p.cli_path),
            ("socket", &p.endpoint),
            ("CA file", &p.ca_cert_path),
            ("account", &p.account),
            ("key file", &p.key_path),
        ];
        let parts: Vec<String> = parts.iter().filter_map(|(k, v)| v.as_ref().map(|v| format!("{k} {}", c(v)))).collect();
        out.push(format!("Password manager \u{201c}{}\u{201d}: {}", c(&p.name), if parts.is_empty() { "default settings".into() } else { parts.join(", ") }));
    }
    for i in &new.inventories {
        let old = cur.inventories.iter().find(|o| o.id == i.id);
        for l in &i.live_sources {
            if !cur.inventories.iter().flat_map(|o| o.live_sources.iter()).any(|o| o.id == l.id && o.same_secret_scope(l)) {
                out.push(format!("List \u{201c}{}\u{201d} is filled from {}", c(&i.name), c(&l.url)));
            }
        }
        for f in &i.source_files {
            if !old.is_some_and(|o| o.source_files.iter().any(|x| x.path == f.path)) {
                out.push(format!("List \u{201c}{}\u{201d} reads the file {}", c(&i.name), c(&f.path)));
            }
        }
    }
    let same_place = |a: &KnownHostKey, b: &KnownHostKey| a.scope == b.scope && a.port == b.port && a.host.eq_ignore_ascii_case(&b.host);
    let mut added = 0;
    for k in &new.known_hosts {
        if cur.known_hosts.iter().any(|o| same_place(o, k) && o.public_key == k.public_key) {
            continue;
        }
        if cur.known_hosts.iter().any(|o| same_place(o, k)) {
            out.push(format!("Another server key for {}:{} ({})", c(&k.host), k.port, c(&k.fingerprint)));
        } else {
            added += 1;
        }
    }
    if added > 0 {
        out.push(format!("Server keys trusted without asking you, not known here: {added}"));
    }
    for a in &new.ai_clients {
        let known = cur.ai_clients.iter().any(|o| o.id == a.id && (o.enabled || !a.enabled));
        let subjects = new.hosts.iter().map(|h| (h.id.clone(), &h.ai)).chain(new.profiles.iter().map(|p| (format!("p:{}", p.id), &p.ai)));
        let now = |s: &str| cur.ai_config(s, &a.id).unwrap_or_default();
        let wider = |s: &str, x: &AiConfig| (x.access == AiAccess::Free && now(s).access != AiAccess::Free) || (x.root && !now(s).root) || (x.access == AiAccess::Approve && !matches!(now(s).access, AiAccess::Approve | AiAccess::Free));
        let n = subjects.filter_map(|(s, m)| m.get(&a.id).map(|x| (s, x))).filter(|(s, x)| wider(s, x)).count();
        if !known || n > 0 {
            out.push(format!("AI assistant \u{201c}{}\u{201d}{}: allowed more than now on {n} hosts and connections", c(&a.name), if a.enabled { "" } else { " (off)" }));
        }
    }
    for t in new.tunnels.iter().filter(|t| t.autostart && !cur.tunnels.contains(t)) {
        out.push(format!(
            "Tunnel started with Cernux: 127.0.0.1:{} to {}:{} through {}",
            t.local_port,
            c(&t.dest_host),
            t.dest_port,
            new.subject_name(&t.target).map(|n| c(&n)).unwrap_or_else(|| "a server that no longer exists".into())
        ));
    }
    let (o, n) = (&cur.settings, &new.settings);
    if n.auto_lock_minutes > o.auto_lock_minutes {
        out.push(format!("Locks by itself after {} minutes (now {})", n.auto_lock_minutes, o.auto_lock_minutes));
    }
    if o.disconnect_on_lock && !n.disconnect_on_lock {
        out.push("Sessions no longer end when Cernux locks".into());
    }
    if o.check_updates && !n.check_updates {
        out.push("No longer checks for updates".into());
    }
    out
}

pub(super) const MAX_BACKUP_BYTES: u64 = 64 * 1024 * 1024;

pub(super) fn read_backup_file(path: &std::path::Path) -> AppResult<Vec<u8>> {
    let meta = std::fs::metadata(path).map_err(|_| AppError::invalid("Cannot read the file."))?;
    if !meta.is_file() || meta.len() > MAX_BACKUP_BYTES {
        return Err(AppError::invalid("This is not a Cernux backup file."));
    }
    std::fs::read(path).map_err(|_| AppError::invalid("Cannot read the file."))
}

/// Decrypt a backup and describe it, or replace all data with it (`restore`, with the `digest` of
/// the file described before: it could be another one by now).
#[tauri::command]
pub async fn backup_restore(
    w: WebviewWindow,
    st: S<'_>,
    master_password: String,
    backup_password: String,
    path: String,
    restore: bool,
    digest: Option<String>,
) -> AppResult<BackupSummary> {
    data_window(&w)?;
    let p = std::path::PathBuf::from(clean_path(&path).ok_or_else(|| AppError::invalid("Choose a file."))?);
    let bytes = read_backup_file(&p)?;
    let found = hex::encode(<sha2::Sha256 as sha2::Digest>::digest(&bytes));
    if restore && digest.as_deref() != Some(found.as_str()) {
        return Err(AppError::invalid("The file changed since you checked it: check it again."));
    }
    let (meta, state) = st.open_backup(master_password, bytes, backup_password).await?;
    state.check_ids()?;
    let (state, review) = st.read(move |cur| {
        let r = backup_review(cur, &state);
        (state, r)
    }).await?;
    let summary = BackupSummary {
        review,
        digest: found,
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

/// A real key or click in a window. Terminal and SFTP windows (which show a server's output)
/// count only while focused, so nothing but the user at the keyboard keeps Cernux unlocked.
#[tauri::command]
pub async fn activity(w: WebviewWindow, st: S<'_>) -> AppResult<()> {
    st.require_unlocked()?;
    if data_window(&w).is_err() && !w.is_focused().unwrap_or(false) {
        return Ok(());
    }
    st.touch();
    Ok(())
}
