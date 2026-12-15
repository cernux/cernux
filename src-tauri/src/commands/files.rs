//! SFTP.

#[allow(unused_imports)]
use super::*;

pub(super) fn sftp_window_ok(st: &AppState, w: &WebviewWindow, sftp_id: &str) -> AppResult<()> {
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

pub(super) fn open_sftp_window(app: &AppHandle, st: &AppState, sftp_id: &str, title: &str) -> AppResult<()> {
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
    show_sftp(&app, &st, &c.id, &c.title).await
}

/// Open its window; without one the SFTP session would stay open with nobody to close it.
async fn show_sftp(app: &AppHandle, st: &AppState, sftp_id: &str, title: &str) -> AppResult<()> {
    let r = open_sftp_window(app, st, sftp_id, title);
    if r.is_err() {
        st.sftp.close(sftp_id).await;
    }
    r
}

/// Window for an SFTP connection opened by the connection flow (purpose "sftp").
#[tauri::command]
pub async fn sftp_open_window(app: AppHandle, w: WebviewWindow, st: S<'_>, sftp_id: String) -> AppResult<()> {
    main_only(&w)?;
    st.require_unlocked()?;
    let c = st.sftp.get(&sftp_id)?;
    show_sftp(&app, &st, &c.id, &c.title).await
}

/// An SFTP connection whose window will not be opened after all (cancelled just as it became
/// ready): closed. Never one that a window shows.
#[tauri::command]
pub async fn sftp_discard(w: WebviewWindow, st: S<'_>, sftp_id: String) -> AppResult<()> {
    main_only(&w)?;
    if !st.sftp_windows.lock().unwrap_or_else(|e| e.into_inner()).values().any(|s| s == &sftp_id) {
        st.sftp.close(&sftp_id).await;
    }
    Ok(())
}

#[derive(Serialize)]
pub struct SftpWindowInfo {
    pub(super) sftp_id: String,
    pub(super) title: String,
    pub(super) remote_home: String,
    pub(super) local_home: String,
    /// Folders shown last time for this host (None: start at home).
    pub(super) remote_start: Option<String>,
    pub(super) local_start: Option<String>,
    /// Recent folders for this host, most recent first.
    pub(super) recent_remote: Vec<String>,
    pub(super) recent_local: Vec<String>,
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

pub(super) fn clean_sftp_path(p: Option<String>) -> AppResult<Option<String>> {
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
    crate::sftp::off_thread(move || crate::sftp::list_local(&path)).await
}

#[tauri::command]
pub async fn sftp_mkdir(w: WebviewWindow, st: S<'_>, sftp_id: String, dir: String, name: String) -> AppResult<()> {
    st.require_unlocked()?;
    sftp_window_ok(&st, &w, &sftp_id)?;
    if !crate::sftp::safe_remote_name(&name) {
        return Err(AppError::invalid("Invalid folder name."));
    }
    let c = st.sftp.get(&sftp_id)?;
    let p = crate::sftp::remote_join(&dir, &name);
    c.sftp.create_dir(crate::sftp::resolve_remote(&c, &dir).await.join(&name)).await.map_err(|e| AppError::Other(format!("{p}: {e}")))
}

#[tauri::command]
pub async fn sftp_rename(w: WebviewWindow, st: S<'_>, sftp_id: String, dir: String, from: String, to: String) -> AppResult<()> {
    st.require_unlocked()?;
    sftp_window_ok(&st, &w, &sftp_id)?;
    if !crate::sftp::safe_remote_name(&from) || !crate::sftp::safe_remote_name(&to) {
        return Err(AppError::invalid("Invalid name."));
    }
    let c = st.sftp.get(&sftp_id)?;
    let a = crate::sftp::remote_join(&dir, &from);
    let (old, new) = (crate::sftp::resolve_remote(&c, &a).await, crate::sftp::resolve_remote(&c, &dir).await.join(&to));
    c.sftp.rename(old, new).await.map_err(|e| AppError::Other(format!("{a}: {e}")))
}

#[tauri::command]
pub async fn sftp_remove(w: WebviewWindow, st: S<'_>, sftp_id: String, dir: String, names: Vec<String>) -> AppResult<()> {
    st.require_unlocked()?;
    sftp_window_ok(&st, &w, &sftp_id)?;
    let c = st.sftp.get(&sftp_id)?;
    if let Some(bad) = names.iter().find(|n| !crate::sftp::safe_remote_name(n)) {
        return Err(AppError::invalid(format!("Invalid name: {bad}")));
    }
    for n in &names {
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
    let t = st.sftp.begin(&sftp_id, &transfer_id)?;
    crate::sftp::upload(&c, locals, &remote_dir, overwrite, &on_event, &t.cancel).await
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
    if let Some(bad) = names.iter().find(|n| !crate::sftp::safe_remote_name(n)) {
        return Err(AppError::invalid(format!("Invalid name: {bad}")));
    }
    let remotes = names.iter().map(|n| crate::sftp::remote_join(&remote_dir, n)).collect();
    let t = st.sftp.begin(&sftp_id, &transfer_id)?;
    crate::sftp::download(&c, remotes, &local_dir, overwrite, &on_event, &t.cancel).await
}

/// Open a file of this computer with its default application (only SFTP windows: double-click,
/// Enter or "Open"; the window asks first for types that run programs).
#[tauri::command]
pub async fn sftp_open_local(w: WebviewWindow, st: S<'_>, dir: String, name: String) -> AppResult<()> {
    st.require_unlocked()?;
    if !st.sftp_windows.lock().unwrap_or_else(|e| e.into_inner()).contains_key(w.label()) {
        return Err(AppError::Forbidden);
    }
    if !crate::sftp::safe_local_item(&name) {
        return Err(AppError::invalid("Invalid name."));
    }
    let p = crate::sftp::off_thread(move || {
        let base = crate::sftp::local_path(&dir).ok_or_else(|| AppError::invalid("Invalid local folder."))?;
        crate::sftp::local_item(&base, &name).filter(|p| p.is_file()).ok_or_else(|| AppError::invalid(format!("{name} is not a file.")))
    })
    .await?;
    crate::sftp::open_with_system(&p).await
}

/// What "Open" did with a server file (D45).
#[derive(Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum OpenOutcome {
    Opened,
    Cancelled,
    /// A folder (or a link to one): the window shows it instead.
    Folder,
    /// Bigger than `OPEN_ASK_ABOVE` and than what the user agreed to: nothing copied; asked again
    /// with `allow_up_to` = this size once the user agrees.
    TooBig { size: u64 },
}

/// Open a server file (D45): copied like a download (progress, cancel) into a private folder on
/// this computer, read-only, then opened with its default application. The size checked is the
/// file's own (a link is followed); a big file is copied only up to the size the user agreed to.
#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub async fn sftp_open_remote(
    app: AppHandle,
    w: WebviewWindow,
    st: S<'_>,
    sftp_id: String,
    dir: String,
    name: String,
    allow_up_to: u64,
    transfer_id: String,
    on_event: Channel<crate::sftp::TransferEvent>,
) -> AppResult<OpenOutcome> {
    st.require_unlocked()?;
    sftp_window_ok(&st, &w, &sftp_id)?;
    if !crate::sftp::safe_remote_name(&name) {
        return Err(AppError::invalid("Invalid name."));
    }
    let c = st.sftp.get(&sftp_id)?;
    // Registered before anything is asked to the server: × works from the first moment.
    let t = st.sftp.begin(&sftp_id, &transfer_id)?;
    let cancelled = || t.cancel.load(std::sync::atomic::Ordering::SeqCst);
    let src = crate::sftp::remote_join(&dir, &name);
    let size = match crate::sftp::open_target(&c, &src).await? {
        crate::sftp::OpenTarget::Folder => return Ok(OpenOutcome::Folder),
        crate::sftp::OpenTarget::File { size } => size,
    };
    if cancelled() {
        return Ok(OpenOutcome::Cancelled);
    }
    if size > crate::sftp::OPEN_ASK_ABOVE && size > allow_up_to {
        return Ok(OpenOutcome::TooBig { size });
    }
    let limit = allow_up_to.max(crate::sftp::OPEN_ASK_ABOVE);
    let root = crate::sftp::open_root(&app)?;
    let epoch = st.epoch();
    let Some(copy) = crate::sftp::fetch_copy(&c, &src, size, limit, &root, &on_event, &t.cancel).await? else { return Ok(OpenOutcome::Cancelled) };
    // Locked meanwhile, or no application opened it: the copy goes at once.
    if !st.is_unlocked() || st.epoch() != epoch {
        crate::sftp::discard_copy(&copy);
        return Err(AppError::Locked);
    }
    if let Err(e) = crate::sftp::open_with_system(&copy).await {
        crate::sftp::discard_copy(&copy);
        return Err(e);
    }
    Ok(OpenOutcome::Opened)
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
    crate::sftp::off_thread(move || {
        let p = crate::sftp::local_path(&dir).ok_or_else(|| AppError::invalid("Invalid local folder."))?.join(&name);
        std::fs::create_dir(&p).map_err(|e| AppError::Other(format!("{}: {e}", p.display())))
    })
    .await
}

/// Rename a file/folder of a local folder from the SFTP window (only SFTP windows). Never
/// replaces an existing item.
#[tauri::command]
pub async fn sftp_rename_local(w: WebviewWindow, st: S<'_>, dir: String, from: String, to: String) -> AppResult<()> {
    st.require_unlocked()?;
    if !st.sftp_windows.lock().unwrap_or_else(|e| e.into_inner()).contains_key(w.label()) {
        return Err(AppError::Forbidden);
    }
    if !crate::sftp::safe_local_item(&from) || !crate::sftp::safe_local_name(&to) {
        return Err(AppError::invalid("Invalid name."));
    }
    crate::sftp::off_thread(move || {
        let base = crate::sftp::local_path(&dir).ok_or_else(|| AppError::invalid("Invalid local folder."))?;
        let a = crate::sftp::local_item(&base, &from).ok_or_else(|| AppError::invalid(format!("{from} no longer exists.")))?;
        // Never replaces another item (also not between a check and the rename); a case-only
        // rename of the same file is allowed.
        match crate::sftp::rename_no_replace(&a, &base.join(&to)) {
            Ok(()) => Ok(()),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => Err(AppError::invalid(format!("{to} already exists."))),
            Err(e) => Err(AppError::Other(format!("{}: {e}", a.display()))),
        }
    })
    .await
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
        // The main window may wait for it (quick connect: the new connection, once saved).
        let _ = app.emit_to(MAIN, "dialog-closed", label.to_string());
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
