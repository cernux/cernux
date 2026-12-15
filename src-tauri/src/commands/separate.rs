//! "Separate windows" mode.

#[allow(unused_imports)]
use super::*;

#[derive(Serialize, Clone)]
pub struct WindowModeEvent {
    pub(super) enabled: bool,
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
            let now = crate::winstate::Geo { x: p.x, y: p.y, w: s.width, h: s.height, max: maximized, auto: false, scale: Some(sf) };
            // Maximized: the size to come back to is the remembered one, not the whole screen.
            let normal = if maximized { st.winstate.get(&["main:tabs".to_string()]).map_or(now, |g| crate::winstate::Geo { max: true, ..g }) } else { now };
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
pub(super) fn outer_rect(w: &WebviewWindow) -> Option<crate::arrange::Rect> {
    let (p, s) = (w.outer_position().ok()?, w.outer_size().ok()?);
    Some(crate::arrange::Rect { x: p.x as f64, y: p.y as f64, w: s.width as f64, h: s.height as f64 })
}

pub(super) fn area_of(m: &tauri::Monitor) -> crate::arrange::Area {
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
pub(super) fn place_window(w: &WebviewWindow, r: crate::arrange::Rect) -> Option<crate::winstate::Geo> {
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
        scale: Some(sf),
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
