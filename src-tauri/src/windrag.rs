//! Re-attach a detached terminal window by dragging it by its own title bar onto the main
//! window's tab bar (Windows; Linux on X11). The operating system moves the window, so the app
//! only gets "moved" events: when one arrives while the left mouse button is down, a watcher
//! follows the mouse (position + button) and, when the button is released over the tab bar, the
//! session goes back to a tab at that place. Where this cannot work (Wayland: no global mouse
//! position; macOS: not implemented), detached windows keep their re-attach button.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use tauri::{AppHandle, Emitter, Manager};

use crate::state::AppState;

/// The main window's tab bar, in logical pixels from the top-left corner of its content
/// (reported by the main window; None when it shows no tabs).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TabBar {
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
}

#[derive(Default)]
pub struct WinDrag {
    tabbar: Mutex<Option<TabBar>>,
    /// Detached windows being watched, and when each window was created (moves right after
    /// creation are the app placing it, not the user).
    watching: Mutex<HashMap<String, ()>>,
    created: Mutex<HashMap<String, Instant>>,
}

static SUPPORTED: AtomicBool = AtomicBool::new(false);

/// Decide once, on the main thread at startup, whether the platform allows it.
pub fn init() {
    #[cfg(windows)]
    SUPPORTED.store(true, Ordering::SeqCst);
    #[cfg(target_os = "linux")]
    {
        use gtk::gdk;
        use gdk::prelude::*;
        let x11 = gdk::Display::default().is_some_and(|d| d.type_().name() == "GdkX11Display");
        SUPPORTED.store(x11, Ordering::SeqCst);
    }
}

pub fn supported() -> bool {
    SUPPORTED.load(Ordering::SeqCst)
}

impl WinDrag {
    pub fn set_tabbar(&self, t: Option<TabBar>) {
        *self.tabbar.lock().unwrap_or_else(|e| e.into_inner()) = t;
    }

    pub fn window_created(&self, label: &str) {
        self.created.lock().unwrap_or_else(|e| e.into_inner()).insert(label.to_string(), Instant::now());
    }

    pub fn window_gone(&self, label: &str) {
        self.created.lock().unwrap_or_else(|e| e.into_inner()).remove(label);
    }
}

/// Mouse position in physical screen pixels and whether the (primary) button is down.
#[cfg(windows)]
fn pointer_state(_app: &AppHandle) -> Option<(f64, f64, bool)> {
    use windows_sys::Win32::Foundation::POINT;
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::{GetAsyncKeyState, VK_LBUTTON, VK_RBUTTON};
    use windows_sys::Win32::UI::WindowsAndMessaging::{GetCursorPos, GetSystemMetrics, SM_SWAPBUTTON};
    let mut p = POINT { x: 0, y: 0 };
    // SAFETY: plain Win32 queries with a valid out-pointer; callable from any thread.
    unsafe {
        if GetCursorPos(&mut p) == 0 {
            return None;
        }
        let key = if GetSystemMetrics(SM_SWAPBUTTON) != 0 { VK_RBUTTON } else { VK_LBUTTON };
        let down = (GetAsyncKeyState(key as i32) as u16 & 0x8000) != 0;
        Some((p.x as f64, p.y as f64, down))
    }
}

/// X11 through GDK: must run on the GTK main thread.
#[cfg(target_os = "linux")]
fn gdk_pointer() -> Option<(f64, f64, bool)> {
    use gtk::gdk;
    use gdk::prelude::*;
    let display = gdk::Display::default()?;
    let pointer = display.default_seat()?.pointer()?;
    let root = display.default_screen().root_window()?;
    let (_, x, y, mask) = root.device_position(&pointer);
    // GDK gives scaled (application) pixels; window positions are device pixels.
    let sf = root.scale_factor() as f64;
    Some((x as f64 * sf, y as f64 * sf, mask.contains(gdk::ModifierType::BUTTON1_MASK)))
}

/// From the watcher thread: asks the main thread.
#[cfg(target_os = "linux")]
fn pointer_state(app: &AppHandle) -> Option<(f64, f64, bool)> {
    let (tx, rx) = std::sync::mpsc::channel();
    app.run_on_main_thread(move || {
        let _ = tx.send(gdk_pointer());
    })
    .ok()?;
    rx.recv_timeout(Duration::from_millis(300)).ok().flatten()
}

#[cfg(not(any(windows, target_os = "linux")))]
fn pointer_state(_app: &AppHandle) -> Option<(f64, f64, bool)> {
    None
}

/// On the main thread (window event handler).
fn pointer_now(app: &AppHandle) -> Option<(f64, f64, bool)> {
    #[cfg(target_os = "linux")]
    {
        let _ = app;
        gdk_pointer()
    }
    #[cfg(not(target_os = "linux"))]
    pointer_state(app)
}

/// Where the tab bar is on the screen now (physical pixels), with the main window's origin and
/// scale. Called on the main thread (window "moved" event).
fn target(app: &AppHandle, st: &AppState) -> Option<((f64, f64, f64, f64), (f64, f64), f64)> {
    let tb = (*st.windrag.tabbar.lock().unwrap_or_else(|e| e.into_inner()))?;
    let main = app.get_webview_window("main")?;
    if !main.is_visible().unwrap_or(false) || main.is_minimized().unwrap_or(true) {
        return None;
    }
    let pos = main.inner_position().ok()?;
    let sf = main.scale_factor().unwrap_or(1.0);
    let margin = 18.0 * sf; // a little forgiving above and below the tab bar
    let rect = (pos.x as f64 + tb.x * sf, pos.y as f64 + tb.y * sf - margin, tb.w * sf, tb.h * sf + 2.0 * margin);
    Some((rect, (pos.x as f64, pos.y as f64), sf))
}

#[derive(serde::Serialize, Clone)]
struct Hover {
    x: Option<f64>,
}

/// A window moved (main thread). For a detached terminal window dragged with the mouse, follow
/// the drag until the button is released.
pub fn on_moved(app: &AppHandle, label: &str) {
    if !label.starts_with("term-") || !supported() {
        return;
    }
    let st = app.state::<Arc<AppState>>().inner().clone();
    if !st.is_unlocked() || !st.detached.lock().unwrap_or_else(|e| e.into_inner()).contains_key(label) {
        return;
    }
    let just_created = st.windrag.created.lock().unwrap_or_else(|e| e.into_inner()).get(label).is_some_and(|t| t.elapsed() < Duration::from_millis(1000));
    if just_created {
        return;
    }
    let Some((rect, origin, sf)) = target(app, &st) else { return };
    // Only a real drag (button held), and one watcher per window.
    if !pointer_now(app).is_some_and(|p| p.2) {
        return;
    }
    if st.windrag.watching.lock().unwrap_or_else(|e| e.into_inner()).insert(label.to_string(), ()).is_some() {
        return;
    }
    let (app, label) = (app.clone(), label.to_string());
    std::thread::spawn(move || {
        let started = Instant::now();
        let mut last: Option<f64> = None;
        let mut hovering = false;
        while started.elapsed() < Duration::from_secs(120) {
            let Some((x, y, down)) = pointer_state(&app) else { break };
            let over = x >= rect.0 && x < rect.0 + rect.2 && y >= rect.1 && y < rect.1 + rect.3;
            let lx = over.then(|| (x - origin.0) / sf);
            if lx.map(|v| v.round()) != last.map(|v| v.round()) {
                let _ = app.emit_to("main", "tab-drag-hover", Hover { x: lx });
                hovering = lx.is_some();
                last = lx;
            }
            if !down {
                if let (Some(x), Some(win)) = (lx, app.get_webview_window(&label)) {
                    let st = app.state::<Arc<AppState>>();
                    if st.is_unlocked() {
                        crate::commands::reattach_window(&app, &st, &win, Some(x));
                        if let Some(main) = app.get_webview_window("main") {
                            let _ = main.set_focus();
                        }
                    }
                }
                break;
            }
            std::thread::sleep(Duration::from_millis(40));
        }
        if hovering {
            let _ = app.emit_to("main", "tab-drag-hover", Hover { x: None });
        }
        app.state::<Arc<AppState>>().windrag.watching.lock().unwrap_or_else(|e| e.into_inner()).remove(&label);
    });
}
