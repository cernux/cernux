//! Window positions and sizes remembered between sessions (not secret, not encrypted: it must be
//! readable before unlock so the main window opens where it was). Stored in
//! `window-state.json` in the app data folder; keys are opaque (window kind, mode and host /
//! manual-connection id), never names or addresses.
//!
//! Keys: `main:tabs`, `main:windows` (main window in each layout), `term:<mode>:<subject>` and
//! `term:<mode>` (terminal windows per host and the last one, per "separate windows" mode),
//! `dlg:<kind>` (Settings, Import, editors), `sftp:<subject>` and `sftp`.

use std::collections::{BTreeMap, HashMap};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;

use serde::{Deserialize, Serialize};
use tauri::{AppHandle, LogicalPosition, LogicalSize, Manager, Runtime, WebviewWindow};

const FILE: &str = "window-state.json";
const MAX_ENTRIES: usize = 400;

/// Logical pixels; `max` = maximized (x/y/w/h keep the last normal geometry).
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq)]
pub struct Geo {
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
    #[serde(default)]
    pub max: bool,
    /// Placed by "organize windows" (not by the user): may be re-arranged when windows open.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub auto: bool,
    /// Scale of the monitor it was on: with different scales, the same logical position can be
    /// on two monitors.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scale: Option<f64>,
}

impl Geo {
    /// Nearly the same place and size (logical pixels).
    pub fn near(&self, o: &Geo, tol: f64) -> bool {
        (self.x - o.x).abs() <= tol && (self.y - o.y).abs() <= tol && (self.w - o.w).abs() <= tol && (self.h - o.h).abs() <= tol
    }

    fn valid(&self) -> bool {
        [self.x, self.y, self.w, self.h].iter().all(|v| v.is_finite() && v.abs() < 100_000.0) && self.w >= 100.0 && self.h >= 100.0
    }
}

pub struct WinState {
    path: PathBuf,
    map: Mutex<BTreeMap<String, Geo>>,
    /// Window label -> keys its geometry is saved under (the main window's key depends on its layout).
    labels: Mutex<HashMap<String, Vec<String>>>,
    /// Windows placed by the app (label -> target geometry, when): they stay "automatic" until the
    /// user moves or resizes them (after a short grace period for the app's own move events).
    auto: Mutex<HashMap<String, (Geo, std::time::Instant)>>,
    dirty: AtomicBool,
}

impl WinState {
    pub fn load(dir: &std::path::Path) -> Self {
        let path = dir.join(FILE);
        let map: BTreeMap<String, Geo> = std::fs::read(&path)
            .ok()
            .filter(|b| b.len() < 256 * 1024)
            .and_then(|b| serde_json::from_slice(&b).ok())
            .unwrap_or_default();
        let map = map.into_iter().filter(|(k, g)| k.len() <= 120 && g.valid()).take(MAX_ENTRIES).collect();
        WinState { path, map: Mutex::new(map), labels: Mutex::new(HashMap::new()), auto: Mutex::new(HashMap::new()), dirty: AtomicBool::new(false) }
    }

    /// First remembered geometry among `keys`.
    pub fn get(&self, keys: &[String]) -> Option<Geo> {
        let m = self.map.lock().unwrap_or_else(|e| e.into_inner());
        keys.iter().find_map(|k| m.get(k).copied())
    }

    /// The window `label` saves its geometry under `keys` from now on.
    pub fn register(&self, label: &str, keys: Vec<String>) {
        self.labels.lock().unwrap_or_else(|e| e.into_inner()).insert(label.to_string(), keys);
    }

    pub fn forget(&self, label: &str) {
        self.labels.lock().unwrap_or_else(|e| e.into_inner()).remove(label);
        self.auto.lock().unwrap_or_else(|e| e.into_inner()).remove(label);
    }

    /// The app placed this window at `target` (logical, as `record` measures it).
    pub fn placed_auto(&self, label: &str, target: Geo) {
        self.auto.lock().unwrap_or_else(|e| e.into_inner()).insert(label.to_string(), (Geo { auto: true, ..target }, std::time::Instant::now()));
    }

    /// Placed by the app and not moved by the user since.
    pub fn is_auto(&self, label: &str) -> bool {
        self.auto.lock().unwrap_or_else(|e| e.into_inner()).contains_key(label)
    }

    /// Number of open windows saving under `key` (to cascade a second window of the same host).
    pub fn open_with_key(&self, key: &str) -> usize {
        self.labels.lock().unwrap_or_else(|e| e.into_inner()).values().filter(|k| k.first().is_some_and(|f| f == key)).count()
    }

    fn keys_for(&self, label: &str, main_narrow: bool) -> Vec<String> {
        if label == "main" {
            return vec![if main_narrow { "main:windows" } else { "main:tabs" }.to_string()];
        }
        self.labels.lock().unwrap_or_else(|e| e.into_inner()).get(label).cloned().unwrap_or_default()
    }

    /// The window moved or was resized: remember where it is now (in memory; written by `flush`).
    pub fn record<R: Runtime>(&self, w: &tauri::Window<R>, main_narrow: bool) {
        let keys = self.keys_for(w.label(), main_narrow);
        if keys.is_empty() || w.is_minimized().unwrap_or(true) || !w.is_visible().unwrap_or(false) {
            return;
        }
        let max = w.is_maximized().unwrap_or(false);
        let sf = w.scale_factor().unwrap_or(1.0);
        let mut m = self.map.lock().unwrap_or_else(|e| e.into_inner());
        let prev = m.get(&keys[0]).copied();
        let mut g = if max {
            // Keep the normal geometry to come back to, on the monitor it is maximized on now
            // (Win+Shift+Arrow moves a maximized window to another one).
            match prev {
                Some(p) => Geo { max: true, ..w.current_monitor().ok().flatten().map_or(p, |m| moved_to(&p, &Screen::of(&m))) },
                None => return,
            }
        } else {
            let (Ok(pos), Ok(size)) = (w.outer_position(), w.inner_size()) else { return };
            let (pos, size) = (pos.to_logical::<f64>(sf), size.to_logical::<f64>(sf));
            Geo { x: pos.x.round(), y: pos.y.round(), w: size.width.round(), h: size.height.round(), max: false, auto: false, scale: Some(sf) }
        };
        // Still where the app put it (or the app's own move events): automatic; otherwise the
        // user moved/resized it and it keeps its place from now on.
        {
            let mut auto = self.auto.lock().unwrap_or_else(|e| e.into_inner());
            if let Some((t, at)) = auto.get(w.label()).copied() {
                if !max && (at.elapsed() < std::time::Duration::from_millis(1500) || g.near(&t, 24.0)) {
                    g.auto = true;
                } else {
                    auto.remove(w.label());
                }
            }
        }
        if !g.valid() || prev == Some(g) {
            return;
        }
        let fresh: Vec<String> = keys.into_iter().collect();
        for k in &fresh {
            m.insert(k.clone(), g);
        }
        while m.len() > MAX_ENTRIES {
            // Over the limit (many hosts): drop the last other key in sort order (per-host terminal
            // keys), never the one just saved.
            let Some(k) = m.keys().rev().find(|k| !fresh.contains(k)).cloned() else { break };
            m.remove(&k);
        }
        self.dirty.store(true, Ordering::SeqCst);
    }

    /// Write the file if something changed (atomic write in the private app folder).
    pub fn flush(&self) {
        if !self.dirty.swap(false, Ordering::SeqCst) {
            return;
        }
        let data = {
            let m = self.map.lock().unwrap_or_else(|e| e.into_inner());
            serde_json::to_vec_pretty(&*m).unwrap_or_default()
        };
        if crate::vault::atomic_write(&self.path, &data).is_err() {
            self.dirty.store(true, Ordering::SeqCst);
        }
    }

    /// Forget everything (local data reset).
    pub fn clear(&self) {
        self.map.lock().unwrap_or_else(|e| e.into_inner()).clear();
        self.dirty.store(false, Ordering::SeqCst);
        let _ = std::fs::remove_file(&self.path);
    }
}

/// A monitor: physical position and size, and its scale.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Screen {
    x: f64,
    y: f64,
    w: f64,
    h: f64,
    scale: f64,
}

impl Screen {
    fn of(m: &tauri::Monitor) -> Screen {
        let (p, s) = (m.position(), m.size());
        Screen { x: p.x as f64, y: p.y as f64, w: s.width as f64, h: s.height as f64, scale: m.scale_factor() }
    }

    /// The title bar of a window at this logical position (in this monitor's scale) is on it.
    fn holds(&self, g: &Geo) -> bool {
        let (px, py) = ((g.x + 60.0) * self.scale, (g.y + 12.0) * self.scale);
        px >= self.x && py >= self.y && px < self.x + self.w && py < self.y + self.h
    }
}

/// The monitor a remembered geometry is on: one with the scale it was measured in, then the one
/// whose corner is nearest.
fn screen_for(screens: &[Screen], g: &Geo) -> Option<Screen> {
    let far = |s: &Screen| (g.x * s.scale - s.x).powi(2) + (g.y * s.scale - s.y).powi(2);
    let other_scale = |s: &Screen| g.scale.is_some_and(|k| (k - s.scale).abs() > 0.01);
    screens.iter().filter(|s| s.holds(g)).min_by(|a, b| other_scale(a).cmp(&other_scale(b)).then(far(a).total_cmp(&far(b)))).copied()
}

/// `g` on `to`: unchanged when it is already there, otherwise near that monitor's corner.
fn moved_to(g: &Geo, to: &Screen) -> Geo {
    if to.holds(g) && g.scale.is_none_or(|k| (k - to.scale).abs() <= 0.01) {
        return *g;
    }
    Geo { x: (to.x / to.scale + 40.0).round(), y: (to.y / to.scale + 40.0).round(), scale: Some(to.scale), ..*g }
}

fn screens<R: Runtime>(app: &AppHandle<R>) -> Vec<Screen> {
    app.available_monitors().map(|m| m.iter().map(Screen::of).collect()).unwrap_or_default()
}

/// Is a window at this logical position reachable (its title bar on some monitor)?
pub fn on_screen<R: Runtime>(app: &AppHandle<R>, g: &Geo) -> bool {
    screen_for(&screens(app), g).is_some()
}

/// Apply a remembered geometry to a window builder: size always, position only if reachable.
pub fn apply_to_builder<'a, R: Runtime, M: Manager<R>>(
    app: &AppHandle<R>,
    b: tauri::WebviewWindowBuilder<'a, R, M>,
    g: &Geo,
    offset: f64,
) -> tauri::WebviewWindowBuilder<'a, R, M> {
    let mut b = b.inner_size(g.w, g.h);
    let moved = Geo { x: g.x + offset, y: g.y + offset, ..*g };
    if on_screen(app, &moved) {
        b = b.position(moved.x, moved.y);
    }
    if g.max {
        b = b.maximized(true);
    }
    b
}

/// Apply a remembered geometry to an existing window.
pub fn apply_to_window<R: Runtime>(app: &AppHandle<R>, w: &WebviewWindow<R>, g: &Geo) {
    // The place first: the size then uses the scale of the monitor it is on.
    if let Some(s) = screen_for(&screens(app), g) {
        // Windows converts a logical position with the scale of the monitor the window is on now,
        // not of the one it goes to. (macOS and GTK positions are logical for all monitors.)
        if cfg!(windows) {
            let _ = w.set_position(tauri::PhysicalPosition::new((g.x * s.scale).round() as i32, (g.y * s.scale).round() as i32));
        } else {
            let _ = w.set_position(LogicalPosition::new(g.x, g.y));
        }
    }
    let _ = w.set_size(LogicalSize::new(g.w, g.h));
    if g.max {
        let _ = w.maximize();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn load_ignores_bad_files_and_values() {
        let d = tempfile::tempdir().unwrap();
        std::fs::write(d.path().join(FILE), b"not json").unwrap();
        assert!(WinState::load(d.path()).get(&["main:tabs".into()]).is_none());
        std::fs::write(
            d.path().join(FILE),
            br#"{"main:tabs":{"x":10,"y":20,"w":900,"h":600},"bad":{"x":1,"y":1,"w":5,"h":5},"inf":{"x":1e300,"y":0,"w":800,"h":600}}"#,
        )
        .unwrap();
        let ws = WinState::load(d.path());
        assert_eq!(ws.get(&["main:tabs".into()]), Some(Geo { x: 10.0, y: 20.0, w: 900.0, h: 600.0, max: false, auto: false, scale: None }));
        assert!(ws.get(&["bad".into()]).is_none());
        assert!(ws.get(&["inf".into()]).is_none());
        assert_eq!(ws.get(&["missing".into(), "main:tabs".into()]).map(|g| g.w), Some(900.0));
    }

    #[test]
    fn the_right_monitor_is_found_when_scales_differ() {
        let at = |x: f64, scale: Option<f64>| Geo { x, y: 100.0, w: 900.0, h: 600.0, max: false, auto: false, scale };
        // Primary at 100 %, second at 150 % to its right: physical 2000 was saved as 1333.
        let (a, b) = (Screen { x: 0.0, y: 0.0, w: 1920.0, h: 1080.0, scale: 1.0 }, Screen { x: 1920.0, y: 0.0, w: 3840.0, h: 2160.0, scale: 1.5 });
        assert_eq!(screen_for(&[a, b], &at(1333.0, Some(1.5))), Some(b));
        assert_eq!(screen_for(&[a, b], &at(1333.0, Some(1.0))), Some(a));
        // Saved before the scale was: the monitor whose corner is nearest.
        assert_eq!(screen_for(&[a, b], &at(1333.0, None)), Some(b));
        assert_eq!(screen_for(&[a, b], &at(100.0, None)), Some(a));
        // The monitor is gone: nowhere.
        assert_eq!(screen_for(&[a], &at(2500.0, Some(1.5))), None);
        // Left of the primary.
        let left = Screen { x: -1920.0, y: 0.0, w: 1920.0, h: 1080.0, scale: 1.0 };
        assert_eq!(screen_for(&[a, left], &at(-1800.0, Some(1.0))), Some(left));
        // A maximized window moved to the other monitor comes back there.
        let m = moved_to(&at(100.0, Some(1.0)), &b);
        assert_eq!((m.x, m.y, m.scale), (1320.0, 40.0, Some(1.5)));
        assert_eq!(moved_to(&at(100.0, Some(1.0)), &a), at(100.0, Some(1.0)));
    }

    #[test]
    fn main_key_follows_layout_and_labels_are_registered() {
        let d = tempfile::tempdir().unwrap();
        let ws = WinState::load(d.path());
        assert_eq!(ws.keys_for("main", false), vec!["main:tabs".to_string()]);
        assert_eq!(ws.keys_for("main", true), vec!["main:windows".to_string()]);
        ws.register("term-1", vec!["term:windows:h1".into(), "term:windows".into()]);
        ws.register("term-2", vec!["term:windows:h1".into(), "term:windows".into()]);
        assert_eq!(ws.open_with_key("term:windows:h1"), 2);
        ws.forget("term-1");
        assert_eq!(ws.open_with_key("term:windows:h1"), 1);
        assert!(ws.keys_for("term-9", false).is_empty());
        // Placed by the app: automatic until forgotten (or moved by the user, see record()).
        ws.placed_auto("term-2", Geo { x: 0.0, y: 0.0, w: 800.0, h: 600.0, max: false, auto: false, scale: None });
        assert!(ws.is_auto("term-2"));
        ws.forget("term-2");
        assert!(!ws.is_auto("term-2"));
    }
}
