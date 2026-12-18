//! Windows: detach, reattach, focus.

#[allow(unused_imports)]
use super::*;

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
        if let Some((x, y, left, top)) = cursor_logical(&app) {
            // Within the monitor under the mouse (one left of or above the main one has negative
            // coordinates).
            b = b.position((x - 120.0).max(left), (y - 20.0).max(top));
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

/// The session a terminal window shows, if it can connect again (D50): a user's own terminal on a
/// host or connection (not an AI assistant's).
fn own_reconnectable(st: &AppState, label: &str) -> Option<SessionInfo> {
    let sid = st.detached.lock().unwrap_or_else(|e| e.into_inner()).get(label).cloned()?;
    st.sessions.list().into_iter().find(|s| s.id == sid && s.ai_of.is_none() && !s.subject.is_empty())
}

/// Whether this terminal window's session can connect again when it ends (Enter, D50).
#[tauri::command]
pub async fn window_can_reconnect(w: WebviewWindow, st: S<'_>) -> AppResult<bool> {
    if w.label() == MAIN {
        return Ok(false);
    }
    st.require_unlocked()?;
    Ok(own_reconnectable(&st, w.label()).is_some())
}

#[derive(Serialize, Clone)]
pub struct WindowReconnect {
    session_id: String,
    /// Enter: connect again at once. Otherwise the connection was lost: wait for the server.
    now: bool,
}

/// A terminal window's ended session connects again (D50) through the main window, where the
/// connections, their dialogs and the wait for a server that does not answer are: `now` (Enter)
/// connects at once; otherwise the connection was lost and the main window tries every 30 s. The
/// new session then takes this window (`window_session_swap`).
#[tauri::command]
pub async fn window_reconnect(app: AppHandle, w: WebviewWindow, st: S<'_>, now: bool) -> AppResult<()> {
    st.require_unlocked()?;
    let s = own_reconnectable(&st, w.label()).ok_or(AppError::Forbidden)?;
    if s.closed {
        let _ = app.emit_to(MAIN, "window-reconnect", WindowReconnect { session_id: s.id, now });
    }
    Ok(())
}

#[derive(Serialize, Clone)]
pub struct SessionWaiting {
    session_id: String,
    waiting: bool,
}

/// The main window tells a terminal window whether its ended session is trying to connect again
/// (D50): the terminal says so below its last line.
#[tauri::command]
pub async fn window_session_waiting(app: AppHandle, w: WebviewWindow, st: S<'_>, session_id: String, waiting: bool) -> AppResult<()> {
    main_only(&w)?;
    let label = st.detached.lock().unwrap_or_else(|e| e.into_inner()).iter().find(|(_, s)| **s == session_id).map(|(l, _)| l.clone());
    if let Some(label) = label {
        let _ = app.emit_to(label.as_str(), "session-waiting", SessionWaiting { session_id, waiting });
    }
    Ok(())
}

#[derive(Serialize, Clone)]
pub struct WindowSession {
    session_id: String,
}

/// The session that connected again in place of a terminal window's ended one (D50) takes that
/// window: same place, the new terminal below the old output. False when the window is gone (the
/// main window then shows the new session as usual).
#[tauri::command]
pub async fn window_session_swap(app: AppHandle, w: WebviewWindow, st: S<'_>, old_id: String, new_id: String) -> AppResult<bool> {
    main_only(&w)?;
    st.require_unlocked()?;
    let list = st.sessions.list();
    let (Some(old), Some(new)) = (list.iter().find(|s| s.id == old_id), list.iter().find(|s| s.id == new_id)) else {
        return Ok(false);
    };
    // Only a fresh session of the same host, not shown anywhere yet, replacing one that ended.
    if !old.closed || new.closed || old.subject != new.subject || new.ai_of.is_some() || new.window.is_some() {
        return Err(AppError::Forbidden);
    }
    let label = {
        let mut detached = st.detached.lock().unwrap_or_else(|e| e.into_inner());
        if detached.values().any(|s| *s == new_id) {
            return Err(AppError::Forbidden);
        }
        let Some(label) = detached.iter().find(|(_, s)| **s == old_id).map(|(l, _)| l.clone()) else {
            return Ok(false);
        };
        detached.insert(label.clone(), new_id.clone());
        label
    };
    let _ = app.emit_to(label.as_str(), "window-session", WindowSession { session_id: new_id });
    Ok(true)
}

#[derive(Serialize, Clone)]
pub struct ReattachEvent {
    pub(super) session_id: String,
    /// Where it was dropped, in logical pixels from the main window's top-left corner (tab
    /// dragged onto the main window); None = append.
    pub(super) x: Option<f64>,
}

/// Mouse position on the screen, in logical pixels.
pub(super) fn cursor_logical(app: &AppHandle) -> Option<(f64, f64, f64, f64)> {
    let p = app.cursor_position().ok()?;
    let m = app.monitor_from_point(p.x, p.y).ok().flatten();
    let (sf, left, top) = m.map_or((1.0, 0.0, 0.0), |m| (m.scale_factor(), m.position().x as f64, m.position().y as f64));
    Some((p.x / sf, p.y / sf, left / sf, top / sf))
}

/// Mouse position relative to the main window's content, in logical pixels, if the mouse is
/// over the (visible) main window.
pub(super) fn cursor_over_main(app: &AppHandle) -> Option<(f64, f64)> {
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
    pub(super) x: Option<f64>,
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
