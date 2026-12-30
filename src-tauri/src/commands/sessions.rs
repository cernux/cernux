//! SSH sessions: connect, terminal input/output, close.

#[allow(unused_imports)]
use super::*;

#[tauri::command]
pub async fn connect_start(w: WebviewWindow, st: S<'_>, request: ConnectRequest, on_event: Channel<ConnectEvent>) -> AppResult<String> {
    main_only(&w)?;
    st.require_unlocked()?;
    let id = new_id();
    let ctx = Arc::new(Ctx { app: st.inner().clone(), events: on_event, epoch: st.epoch(), quiet: None });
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

/// Whether an SSH server answers at a saved host's or connection's address now (D50): a dropped
/// tab or a connection that could not reach it waits with this, nothing else is sent (no password
/// manager is asked, no login). `ok: false` with why; an error when the host no longer exists.
#[derive(Serialize)]
pub struct ProbeResult {
    ok: bool,
    message: String,
}

#[tauri::command]
pub async fn host_probe(w: WebviewWindow, st: S<'_>, target: connect::Target) -> AppResult<ProbeResult> {
    main_only(&w)?;
    let (address, port) = st.read(|s| connect::target_address(s, &target)).await??;
    Ok(match connect::probe(&address, port).await {
        Ok(()) => ProbeResult { ok: true, message: String::new() },
        Err(message) => ProbeResult { ok: false, message },
    })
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
    match s.filter_input(data.as_bytes()) {
        crate::ssh::InputGate::Send => s.send(data.as_bytes()).await,
        crate::ssh::InputGate::AiTyping => Err(AppError::invalid("An AI assistant is typing in this terminal: press Ctrl+C to stop it.")),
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
    let children = st.sessions.close(&session_id).await?;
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

/// "Become root" in a tab already open (D41/D42), as "Connect as root" would: the host's method
/// and password source. Only in the user's own tab, at an idle shell prompt; answers when it ends
/// (the bar above the terminal shows what it waits for meanwhile).
#[tauri::command]
/// `confirmed`: the user knows that this tab may be on another server.
pub async fn session_become_root(w: WebviewWindow, st: S<'_>, session_id: String, confirmed: bool) -> AppResult<String> {
    st.require_unlocked()?;
    session_window_ok(&st, &w, &session_id)?;
    let s = st.sessions.get(&session_id)?;
    let sum = s.summary();
    let refuse = if s.is_closed() {
        Some("This terminal is closed.")
    } else if s.parent.is_some() {
        Some("An assistant's terminal becomes root through the assistant.")
    } else if sum.elevated || sum.user == "root" {
        Some("This tab is already a root shell.")
    } else if s.sudo_busy() || s.sudo_watching() {
        Some("Becoming root already: see the bar above the terminal.")
    } else if s.input_held() {
        Some("An AI assistant is typing in this terminal.")
    } else if s.alt_screen() {
        Some("A full-screen program is open: leave it first.")
    } else if s.line_dirty() {
        Some("Clear the command line first (Ctrl+U), then try again.")
    } else {
        None
    };
    if let Some(m) = refuse {
        return Err(AppError::invalid(m));
    }
    // One at a time, claimed before anything waits.
    if !s.claim_elevation() {
        return Err(AppError::invalid("Becoming root already: see the bar above the terminal."));
    }
    struct Claim<'a>(&'a crate::ssh::Session);
    impl Drop for Claim<'_> {
        fn drop(&mut self) {
            self.0.end_elevation();
        }
    }
    let _claim = Claim(&s);
    // In a shell of another server (`ssh` typed in this tab) the password would go to that server.
    if !confirmed {
        use crate::ssh::foreground::Foreground;
        let what = match crate::ssh::foreground::check(&s).await {
            Foreground::LoginShell => None,
            Foreground::Program(p) => Some(format!("\u{201c}{p}\u{201d} is running in this tab, which may be on another server or account now.")),
            Foreground::Unknown => Some("Cernux could not check whether this tab is still on that server.".to_string()),
        };
        if let Some(what) = what {
            return Err(AppError::Confirm(format!("{what} Become root sends the sudo password of {}@{} to whatever asks for it in this tab.", sum.user, s.meta.address)));
        }
        if s.line_dirty() {
            return Err(AppError::invalid("Clear the command line first (Ctrl+U), then try again."));
        }
    }
    let (end, cmd, message) = crate::ssh::connect::become_root_in(st.inner(), &s).await;
    match end {
        crate::ssh::connect::SudoEnd::Root => Ok(format!("Root shell ({cmd}).")),
        crate::ssh::connect::SudoEnd::LeftToUser => Ok(message),
        _ => Err(AppError::Other(message)),
    }
}

