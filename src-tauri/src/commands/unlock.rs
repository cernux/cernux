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
}

pub(super) const MAX_BACKUP_BYTES: u64 = 64 * 1024 * 1024;

pub(super) fn read_backup_file(path: &std::path::Path) -> AppResult<Vec<u8>> {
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
