//! Cernux brand (D35): the native icons follow the colours of the active theme.
//!
//! Geometry: the official icon (logo 01B, D46: brand/cernux-icon.svg and its transparent variant) is
//! compiled in and never redrawn. To colour it, its five official colours are swapped for the theme's and
//! its `<style>` block is dropped (native renderers do not resolve CSS variables); the result is
//! rendered with resvg at the size each surface needs:
//!   * Windows: title bar (ICON_SMALL) and taskbar / Alt+Tab (ICON_BIG) of every window, at the
//!     window's DPI, and the notification-area (tray) icon;
//!   * Linux: the window icon (X11; Wayland shells show the .desktop entry's icon) and the tray
//!     indicator;
//!   * macOS: the Dock icon (macOS windows have no icons). The menu bar icon is a monochrome
//!     template image that macOS colours itself for light/dark menu bars.
//! Installers, shortcuts and the bundle icons (.exe/.desktop/.app) keep the official icon
//! (src-tauri/icons, generated from the same SVG by scripts/gen-brand-assets.sh).
//! The last palette is remembered in `brand.json` (not secret) so the next start shows the themed
//! icon right away instead of switching after the interface has loaded.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use serde::{Deserialize, Deserializer, Serialize, Serializer};
use tauri::image::Image;
use tauri::{AppHandle, Manager, Runtime, WebviewWindow};

/// The official icons, byte for byte (brand/ holds the kit as delivered).
pub const OFFICIAL_ICON_SVG: &str = include_str!("../../brand/cernux-icon.svg");
pub const OFFICIAL_ICON_TRANSPARENT_SVG: &str = include_str!("../../brand/cernux-icon-transparent.svg");

/// Official colours as they appear in the SVG attributes, in the order of the CSS variables
/// --logo-background, --logo-hosts, --logo-credentials, --logo-face, --logo-face-fill.
const OFFICIAL_HEX: [&str; 5] = ["101915", "97D8A7", "DCC18D", "E4EFE6", "17231D"];

/// "Celtic green", the official palette (installers, website, GitHub, the Cernux theme).
pub const OFFICIAL: Palette = Palette {
    background: Rgb([0x10, 0x19, 0x15]),
    hosts: Rgb([0x97, 0xD8, 0xA7]),
    credentials: Rgb([0xDC, 0xC1, 0x8D]),
    face: Rgb([0xE4, 0xEF, 0xE6]),
    face_fill: Rgb([0x17, 0x23, 0x1D]),
};

const STATE_FILE: &str = "brand.json";

/// Transparent margin of macOS app icons (Apple grid: 824 px artwork in a 1024 px canvas).
#[cfg_attr(not(any(target_os = "macos", test)), allow(dead_code))]
pub const MACOS_MARGIN: f32 = 100.0 / 1024.0;

/// An sRGB colour, exchanged as "#rrggbb" (strictly: it is written into SVG markup).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Rgb(pub [u8; 3]);

impl Rgb {
    pub fn parse(s: &str) -> Option<Rgb> {
        let h = s.strip_prefix('#')?;
        if h.len() != 6 || !h.bytes().all(|b| b.is_ascii_hexdigit()) {
            return None;
        }
        let v = u32::from_str_radix(h, 16).ok()?;
        Some(Rgb([(v >> 16) as u8, (v >> 8) as u8, v as u8]))
    }

    pub fn hex(&self) -> String {
        format!("#{:02x}{:02x}{:02x}", self.0[0], self.0[1], self.0[2])
    }
}

impl Serialize for Rgb {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_str(&self.hex())
    }
}

impl<'de> Deserialize<'de> for Rgb {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let s = String::deserialize(d)?;
        Rgb::parse(&s).ok_or_else(|| serde::de::Error::custom("expected a #rrggbb colour"))
    }
}

/// The five colours of the logo (the SVG's CSS variables), resolved from the active theme by the
/// interface (src/brand.tsx `logoPalette`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Palette {
    pub background: Rgb,
    pub hosts: Rgb,
    pub credentials: Rgb,
    pub face: Rgb,
    pub face_fill: Rgb,
}

impl Palette {
    fn slots(&self) -> [Option<Rgb>; 5] {
        [Some(self.background), Some(self.hosts), Some(self.credentials), Some(self.face), Some(self.face_fill)]
    }
}

/// Remove the `<style>` element (CSS variables with official fallbacks). The presentation
/// attributes that remain carry the same official colours.
fn strip_style(svg: &str) -> String {
    match (svg.find("<style"), svg.find("</style>")) {
        (Some(a), Some(b)) if b > a => format!("{}{}", &svg[..a], &svg[b + "</style>".len()..]),
        _ => svg.to_string(),
    }
}

/// Swap every official colour for its slot (`None` = no paint). Single pass, so a palette colour
/// that happens to equal another official colour is never swapped twice. Geometry is untouched.
fn recolor(svg: &str, slots: [Option<Rgb>; 5]) -> String {
    let b = svg.as_bytes();
    let mut out = String::with_capacity(svg.len());
    let mut i = 0;
    while i < b.len() {
        // `get`: never slices inside a multi-byte character (the SVGs are ASCII today).
        if let Some(cand) = svg.get(i + 1..i + 7).filter(|_| b[i] == b'#') {
            if let Some(k) = OFFICIAL_HEX.iter().position(|h| h.eq_ignore_ascii_case(cand)) {
                match slots[k] {
                    Some(c) => out.push_str(&c.hex()),
                    None => out.push_str("none"),
                }
                i += 7;
                continue;
            }
        }
        let ch = svg[i..].chars().next().unwrap_or(' ');
        out.push(ch);
        i += ch.len_utf8();
    }
    out
}

/// The square icon (with its rounded background) in the given colours.
pub fn icon_svg(p: &Palette) -> String {
    recolor(&strip_style(OFFICIAL_ICON_SVG), p.slots())
}

/// The icon without its background, in the given colours.
#[cfg(test)]
pub fn transparent_svg(p: &Palette) -> String {
    recolor(&strip_style(OFFICIAL_ICON_TRANSPARENT_SVG), p.slots())
}

/// macOS menu bar template: black strokes on transparency (only alpha counts; macOS tints it),
/// face left unfilled so the eyes and nose stay visible.
pub fn template_svg() -> String {
    let k = Some(Rgb([0, 0, 0]));
    recolor(&strip_style(OFFICIAL_ICON_TRANSPARENT_SVG), [None, k, k, k, None])
}

/// Thinnest stroke, in pixels at the size the icon is shown, for small native icons ("optical
/// size"): the official strokes (5 and 4.2 units of 280) are under a pixel at 16-32 px, where
/// the antlers fade into the background. Only `stroke-width` values grow; paths, proportions and
/// colours stay the official ones. From ~80 px up the official weights are kept.
pub const MIN_STROKE_PX: f32 = 1.25;
const VIEWBOX: f32 = 280.0;

/// The SVG with its strokes thickened, if needed, for an icon shown at `display_px`.
pub fn optical(svg: &str, display_px: u32) -> String {
    let min_units = MIN_STROKE_PX * VIEWBOX / display_px.max(1) as f32;
    let key = "stroke-width=\"";
    let mut out = String::with_capacity(svg.len());
    let mut rest = svg;
    while let Some(i) = rest.find(key) {
        let v = &rest[i + key.len()..];
        let Some(end) = v.find('"') else { break };
        out.push_str(&rest[..i + key.len()]);
        match v[..end].parse::<f32>() {
            Ok(w) if w < min_units => out.push_str(&format!("{:.2}", min_units)),
            _ => out.push_str(&v[..end]),
        }
        rest = &v[end..];
    }
    out.push_str(rest);
    out
}

/// Render an SVG into a `size`×`size` straight-alpha RGBA buffer. `pad` is the transparent
/// margin on each side as a fraction of `size` (macOS icons sit inside a margin).
pub fn render(svg: &str, size: u32, pad: f32) -> Option<Vec<u8>> {
    let pm = pixmap(svg, size, pad)?;
    Some(
        pm.pixels()
            .iter()
            .flat_map(|p| {
                let c = p.demultiply();
                [c.red(), c.green(), c.blue(), c.alpha()]
            })
            .collect(),
    )
}

/// Same, PNG-encoded (macOS Dock).
#[cfg_attr(not(any(target_os = "macos", test)), allow(dead_code))]
pub fn render_png(svg: &str, size: u32, pad: f32) -> Option<Vec<u8>> {
    pixmap(svg, size, pad)?.encode_png().ok()
}

fn pixmap(svg: &str, size: u32, pad: f32) -> Option<resvg::tiny_skia::Pixmap> {
    use resvg::{tiny_skia, usvg};
    let tree = usvg::Tree::from_str(svg, &usvg::Options::default(), &usvg::Resolvers::default()).ok()?;
    let mut pm = tiny_skia::Pixmap::new(size, size)?;
    let s = size as f32 * (1.0 - 2.0 * pad) / tree.size().width().max(tree.size().height());
    let off = size as f32 * pad;
    resvg::render(&tree, tiny_skia::Transform::from_row(s, 0.0, 0.0, s, off, off), &mut pm.as_mut());
    Some(pm)
}

/// Rendered icons of one recolouring pass, by (pixels, display size).
type Cache = HashMap<(u32, u32), Vec<u8>>;

/// The square icon in `p`'s colours, `px` pixels wide, drawn for display at `display` pixels.
fn icon_rgba(cache: &mut Cache, p: &Palette, px: u32, display: u32) -> Option<Vec<u8>> {
    if !cache.contains_key(&(px, display)) {
        cache.insert((px, display), render(&optical(&icon_svg(p), display), px, 0.0)?);
    }
    cache.get(&(px, display)).cloned()
}

/// Tray icon: Windows draws it at the small-icon size of the system DPI; Linux indicators show
/// it at about 22-24 px (rendered at 2x for HiDPI panels).
fn tray_sizes() -> (u32, u32) {
    #[cfg(windows)]
    {
        let s = win::tray_size();
        (s, s)
    }
    #[cfg(not(windows))]
    {
        (48, 24)
    }
}

/// Native icon state: the palette in use and (Windows) the icon handles we own per window.
pub struct Brand {
    file: PathBuf,
    palette: Mutex<Option<Palette>>,
    #[cfg(windows)]
    icons: Mutex<HashMap<String, [usize; 2]>>,
}

impl Brand {
    /// Load the palette remembered by the previous run (ignored if missing or invalid).
    pub fn load(data_dir: &Path) -> Brand {
        let file = data_dir.join(STATE_FILE);
        let palette = std::fs::read(&file).ok().and_then(|b| serde_json::from_slice::<Palette>(&b).ok());
        Brand {
            file,
            palette: Mutex::new(palette),
            #[cfg(windows)]
            icons: Mutex::new(HashMap::new()),
        }
    }

    pub fn palette(&self) -> Option<Palette> {
        *self.palette.lock().unwrap_or_else(|e| e.into_inner())
    }
}

/// The interface resolved a (new) theme: recolour every native icon. Repeated calls with the same
/// palette (every window applies the theme) do nothing.
pub fn set_palette<R: Runtime>(app: &AppHandle<R>, p: Palette) {
    let brand = app.state::<Brand>();
    {
        let mut cur = brand.palette.lock().unwrap_or_else(|e| e.into_inner());
        if *cur == Some(p) {
            return;
        }
        *cur = Some(p);
    }
    if let Ok(json) = serde_json::to_vec(&p) {
        let _ = crate::vault::atomic_write(&brand.file, &json);
    }
    apply_all(app);
}

/// Apply the remembered palette to every window, the tray and the Dock (on the main thread:
/// window handles, GTK and AppKit belong to it).
pub fn apply_all<R: Runtime>(app: &AppHandle<R>) {
    if app.state::<Brand>().palette().is_none() {
        return;
    }
    let handle = app.clone();
    let _ = app.run_on_main_thread(move || {
        // Latest palette (a newer call may have changed it since this was queued).
        let Some(p) = handle.state::<Brand>().palette() else { return };
        let mut cache = Cache::new();
        for w in handle.webview_windows().values() {
            window_icons(&handle, w, &p, &mut cache);
        }
        tray_icon(&handle, &p, &mut cache);
        dock_icon(&p);
    });
}

/// A window was just created: give it the current icon.
pub fn decorate<R: Runtime>(app: &AppHandle<R>, w: &WebviewWindow<R>) {
    if app.state::<Brand>().palette().is_none() {
        return;
    }
    let (handle, label) = (app.clone(), w.label().to_string());
    let _ = app.run_on_main_thread(move || {
        let Some(p) = handle.state::<Brand>().palette() else { return };
        if let Some(w) = handle.get_webview_window(&label) {
            window_icons(&handle, &w, &p, &mut Cache::new());
        }
    });
}

/// A window was destroyed: free the icon handles made for it.
pub fn window_gone<R: Runtime>(app: &AppHandle<R>, label: &str) {
    #[cfg(windows)]
    if let Some(old) = app.state::<Brand>().icons.lock().unwrap_or_else(|e| e.into_inner()).remove(label) {
        win::destroy(old);
    }
    #[cfg(not(windows))]
    let _ = (app, label);
}

/// Windows: title bar (ICON_SMALL) and taskbar / Alt+Tab (ICON_BIG) at the window's DPI. Set
/// directly: Tauri's set_icon only sets the small one, from a single size.
#[cfg(windows)]
fn window_icons<R: Runtime>(app: &AppHandle<R>, w: &WebviewWindow<R>, p: &Palette, cache: &mut Cache) {
    let Ok(hwnd) = w.hwnd() else { return };
    let hwnd = hwnd.0 as usize;
    let (small, big) = win::icon_sizes(hwnd);
    let (Some(s), Some(b)) = (icon_rgba(cache, p, small, small), icon_rgba(cache, p, big, big)) else { return };
    let new = [win::make_icon(&s, small), win::make_icon(&b, big)];
    if new.contains(&0) {
        win::destroy(new);
        return;
    }
    win::set(hwnd, new);
    let old = app.state::<Brand>().icons.lock().unwrap_or_else(|e| e.into_inner()).insert(w.label().to_string(), new);
    if let Some(old) = old {
        win::destroy(old);
    }
}

/// macOS windows have no icon of their own (the Dock icon represents the app).
#[cfg(target_os = "macos")]
fn window_icons<R: Runtime>(_app: &AppHandle<R>, _w: &WebviewWindow<R>, _p: &Palette, _cache: &mut Cache) {}

/// Linux (X11): one image per common size, each drawn for its size, so the window manager picks
/// a sharp one for the title bar, task list and Alt+Tab. Wayland shells use the .desktop icon.
#[cfg(not(any(windows, target_os = "macos")))]
fn window_icons<R: Runtime>(_app: &AppHandle<R>, w: &WebviewWindow<R>, p: &Palette, cache: &mut Cache) {
    use gtk::gdk_pixbuf::{Colorspace, Pixbuf};
    use gtk::prelude::GtkWindowExt;
    let Ok(gw) = w.gtk_window() else { return };
    let list: Vec<Pixbuf> = [16u32, 24, 32, 48, 64, 128]
        .into_iter()
        .filter_map(|s| {
            let rgba = icon_rgba(cache, p, s, s)?;
            let bytes = gtk::glib::Bytes::from_owned(rgba);
            Some(Pixbuf::from_bytes(&bytes, Colorspace::Rgb, true, 8, s as i32, s as i32, s as i32 * 4))
        })
        .collect();
    if !list.is_empty() {
        gw.set_icon_list(&list);
    }
}

/// Windows / Linux tray icon in the theme's colours (macOS keeps its template image).
fn tray_icon<R: Runtime>(app: &AppHandle<R>, p: &Palette, cache: &mut Cache) {
    if cfg!(target_os = "macos") {
        return;
    }
    let (px, display) = tray_sizes();
    if let (Some(tray), Some(rgba)) = (app.tray_by_id("main"), icon_rgba(cache, p, px, display)) {
        let _ = tray.set_icon(Some(Image::new_owned(rgba, px, px)));
    }
}

/// Initial tray icon: in the remembered theme's colours, else the official ones; on macOS the
/// monochrome template (`icon_templated`), 22 pt at 2x.
pub fn tray_initial<R: Runtime>(app: &AppHandle<R>) -> Option<(Image<'static>, bool)> {
    if cfg!(target_os = "macos") {
        let rgba = render(&optical(&template_svg(), 22), 44, 0.0)?;
        return Some((Image::new_owned(rgba, 44, 44), true));
    }
    let p = app.state::<Brand>().palette().unwrap_or(OFFICIAL);
    let (px, display) = tray_sizes();
    let rgba = icon_rgba(&mut Cache::new(), &p, px, display)?;
    Some((Image::new_owned(rgba, px, px), false))
}

/// macOS Dock icon (shown at 64-256 px: the official stroke weights hold), inside the same margin
/// as the bundle's .icns (scripts/gen-brand-assets.sh): 100 px of 1024.
#[cfg(target_os = "macos")]
fn dock_icon(p: &Palette) {
    use objc2::{AllocAnyThread, MainThreadMarker};
    use objc2_app_kit::{NSApplication, NSImage};
    use objc2_foundation::NSData;
    let Some(png) = render_png(&icon_svg(p), 512, MACOS_MARGIN) else { return };
    let Some(mtm) = MainThreadMarker::new() else { return };
    let app = NSApplication::sharedApplication(mtm);
    let data = NSData::with_bytes(&png);
    if let Some(img) = NSImage::initWithData(NSImage::alloc(), &data) {
        unsafe { app.setApplicationIconImage(Some(&img)) };
    }
}

#[cfg(not(target_os = "macos"))]
fn dock_icon(_p: &Palette) {}

/// Win32 icon handles. Handles are kept as `usize` (raw pointers are not `Send`).
#[cfg(windows)]
mod win {
    use windows_sys::Win32::UI::HiDpi::{GetDpiForWindow, GetSystemMetricsForDpi};
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        CreateIcon, DestroyIcon, GetSystemMetrics, SendMessageW, ICON_BIG, ICON_SMALL, SM_CXICON, SM_CXSMICON, WM_SETICON,
    };

    /// Title bar and taskbar icon sizes at the window's DPI (16/32 px at 100 %).
    pub fn icon_sizes(hwnd: usize) -> (u32, u32) {
        let dpi = unsafe { GetDpiForWindow(hwnd as _) };
        let dpi = if dpi == 0 { 96 } else { dpi };
        let small = unsafe { GetSystemMetricsForDpi(SM_CXSMICON, dpi) };
        let big = unsafe { GetSystemMetricsForDpi(SM_CXICON, dpi) };
        (small.clamp(16, 256) as u32, big.clamp(32, 256) as u32)
    }

    /// Notification-area icon size at the system DPI.
    pub fn tray_size() -> u32 {
        (unsafe { GetSystemMetrics(SM_CXSMICON) }).clamp(16, 256) as u32
    }

    /// 32-bit icon with alpha from straight RGBA (0 on failure).
    pub fn make_icon(rgba: &[u8], size: u32) -> usize {
        let mut bgra = rgba.to_vec();
        for px in bgra.chunks_exact_mut(4) {
            px.swap(0, 2);
        }
        // 1-bit AND mask, rows padded to 16 bits; all zero: the alpha channel decides.
        let mask = vec![0u8; size.div_ceil(16) as usize * 2 * size as usize];
        let h = unsafe { CreateIcon(std::ptr::null_mut(), size as i32, size as i32, 1, 32, mask.as_ptr(), bgra.as_ptr()) };
        h as usize
    }

    pub fn set(hwnd: usize, icons: [usize; 2]) {
        unsafe {
            SendMessageW(hwnd as _, WM_SETICON, ICON_SMALL as usize, icons[0] as isize);
            SendMessageW(hwnd as _, WM_SETICON, ICON_BIG as usize, icons[1] as isize);
        }
    }

    pub fn destroy(icons: [usize; 2]) {
        for h in icons {
            if h != 0 {
                unsafe { DestroyIcon(h as _) };
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn paths(svg: &str) -> Vec<String> {
        // Every geometry attribute value, in document order.
        let mut out = vec![];
        for attr in [" d=\"", " cx=\"", " cy=\"", " r=\"", " transform=\"", " width=\"", " height=\"", " rx=\"", " viewBox=\"", "stroke-width=\""] {
            let mut rest = svg;
            while let Some(i) = rest.find(attr) {
                let v = &rest[i + attr.len()..];
                let end = v.find('"').unwrap();
                out.push(format!("{attr}{}", &v[..end]));
                rest = &v[end..];
            }
        }
        out
    }

    const THEME: Palette = Palette {
        background: Rgb([0xf3, 0xf5, 0xf8]),
        hosts: Rgb([0x09, 0x69, 0xda]),
        credentials: Rgb([0x9a, 0x67, 0x00]),
        face: Rgb([0x1d, 0x24, 0x30]),
        face_fill: Rgb([0xff, 0xff, 0xff]),
    };

    #[test]
    fn recolouring_keeps_the_official_geometry() {
        for (official, themed) in [
            (OFFICIAL_ICON_SVG, icon_svg(&THEME)),
            (OFFICIAL_ICON_TRANSPARENT_SVG, transparent_svg(&THEME)),
            (OFFICIAL_ICON_TRANSPARENT_SVG, template_svg()),
        ] {
            assert_eq!(paths(official), paths(&themed));
            assert!(paths(official).len() >= 10, "geometry attributes found");
            assert!(!themed.contains("<style") && !themed.contains("var(--"));
            for h in OFFICIAL_HEX {
                assert!(!themed.to_ascii_uppercase().contains(&format!("#{h}")), "official {h} left in themed icon");
            }
        }
        let s = icon_svg(&THEME);
        for c in [THEME.background, THEME.hosts, THEME.credentials, THEME.face, THEME.face_fill] {
            assert!(s.contains(&c.hex()), "{} missing", c.hex());
        }
        // The official palette reproduces the official colours.
        let o = icon_svg(&OFFICIAL).to_ascii_uppercase();
        for h in OFFICIAL_HEX {
            assert!(o.contains(&format!("#{h}")));
        }
        assert!(template_svg().contains("fill=\"none\""));
    }

    #[test]
    fn recolour_is_single_pass() {
        // Hosts painted with the official credentials colour must not become the theme's
        // credentials colour.
        let p = Palette { hosts: Rgb([0xdc, 0xc1, 0x8d]), credentials: Rgb([0x11, 0x22, 0x33]), ..OFFICIAL };
        let s = icon_svg(&p);
        assert!(s.contains("class=\"hosts\" color=\"#dcc18d\""));
        assert!(s.contains("class=\"credentials\" color=\"#112233\""));
    }

    #[test]
    fn palette_json_is_strict() {
        let ok = r##"{"background":"#101915","hosts":"#97D8A7","credentials":"#dcc18d","face":"#E4EFE6","face_fill":"#17231d"}"##;
        assert_eq!(serde_json::from_str::<Palette>(ok).unwrap(), OFFICIAL);
        for bad in [
            r##"{"background":"#10191","hosts":"#97D8A7","credentials":"#dcc18d","face":"#E4EFE6","face_fill":"#17231d"}"##,
            r##"{"background":"red","hosts":"#97D8A7","credentials":"#dcc18d","face":"#E4EFE6","face_fill":"#17231d"}"##,
            r##"{"background":"#101915\"/><script/>","hosts":"#97D8A7","credentials":"#dcc18d","face":"#E4EFE6","face_fill":"#17231d"}"##,
            r##"{"background":"#101915","hosts":"#97D8A7","credentials":"#dcc18d","face":"#E4EFE6"}"##,
            r##"{"background":"#101915","hosts":"#97D8A7","credentials":"#dcc18d","face":"#E4EFE6","face_fill":"#17231d","x":"#000000"}"##,
        ] {
            assert!(serde_json::from_str::<Palette>(bad).is_err(), "{bad}");
        }
    }

    /// Mean colour of the pixels that are close to `c` (anti-aliasing aside).
    fn has_colour(rgba: &[u8], c: Rgb) -> bool {
        rgba.chunks_exact(4)
            .any(|p| p[3] == 255 && p[..3].iter().zip(c.0).all(|(a, b)| (*a as i32 - b as i32).abs() <= 6))
    }

    #[test]
    fn renders_every_part_in_the_theme_colours() {
        for size in [16u32, 24, 32, 48, 256] {
            let px = render(&optical(&icon_svg(&THEME), size), size, 0.0).unwrap();
            assert_eq!(px.len(), (size * size * 4) as usize);
            assert!(has_colour(&px, THEME.background), "{size}: background");
            // Both antlers and the face stay visible down to 16 px (optical stroke weight).
            for c in [THEME.hosts, THEME.credentials, THEME.face] {
                assert!(has_colour(&px, c), "{size}: {}", c.hex());
            }
            if size >= 32 {
                assert!(has_colour(&px, THEME.face_fill), "{size}: face fill");
            }
        }
        // Corners are transparent (rounded background), the centre is not.
        let px = render(&icon_svg(&OFFICIAL), 64, 0.0).unwrap();
        assert_eq!(px[3], 0);
        assert_eq!(px[(32 * 64 + 32) * 4 + 3], 255);
        // Template: only black with alpha.
        let t = render(&optical(&template_svg(), 22), 44, 0.0).unwrap();
        assert!(t.chunks_exact(4).all(|p| p[3] == 0 || p[..3] == [0, 0, 0]));
        assert!(t.chunks_exact(4).any(|p| p[3] == 255));
        // macOS margin.
        let m = render(&icon_svg(&OFFICIAL), 512, MACOS_MARGIN).unwrap();
        assert_eq!(m[(256 * 512 + 40) * 4 + 3], 0);
        assert!(render_png(&icon_svg(&OFFICIAL), 64, 0.0).unwrap().starts_with(b"\x89PNG"));
    }

    #[test]
    fn optical_size_only_thickens_strokes() {
        let official = icon_svg(&OFFICIAL);
        // Large icons keep the official weights.
        assert_eq!(optical(&official, 128), official);
        let small = optical(&official, 16);
        assert_ne!(small, official);
        let no_width = |s: &str| paths(s).into_iter().filter(|a| !a.starts_with("stroke-width")).collect::<Vec<_>>();
        assert_eq!(no_width(&small), no_width(&official));
        let widths: Vec<f32> = paths(&small)
            .iter()
            .filter_map(|a| a.strip_prefix("stroke-width=\"").and_then(|v| v.parse().ok()))
            .collect();
        assert_eq!(widths.len(), 3, "antlers, face outline, eyes");
        for w in widths {
            assert!(w * 16.0 / 280.0 >= MIN_STROKE_PX - 0.01, "{w}");
        }
    }

    #[test]
    fn remembered_palette_round_trip() {
        let d = tempfile::tempdir().unwrap();
        assert!(Brand::load(d.path()).palette().is_none());
        std::fs::write(d.path().join(STATE_FILE), serde_json::to_vec(&THEME).unwrap()).unwrap();
        assert_eq!(Brand::load(d.path()).palette(), Some(THEME));
        std::fs::write(d.path().join(STATE_FILE), b"{\"background\":\"nope\"}").unwrap();
        assert!(Brand::load(d.path()).palette().is_none());
    }

    /// BRAND_DUMP=<dir> cargo test --lib brand::tests::dump -- --ignored: PNG previews.
    #[test]
    #[ignore]
    fn dump() {
        let dir = std::env::var("BRAND_DUMP").expect("BRAND_DUMP");
        for (name, p) in [("official", OFFICIAL), ("light", THEME)] {
            for size in [16u32, 20, 24, 32, 48, 64, 256] {
                std::fs::write(format!("{dir}/{name}-{size}.png"), render_png(&icon_svg(&p), size, 0.0).unwrap()).unwrap();
                let png = render_png(&optical(&icon_svg(&p), size), size, 0.0).unwrap();
                std::fs::write(format!("{dir}/{name}-optical-{size}.png"), png).unwrap();
            }
        }
        std::fs::write(format!("{dir}/template-44.png"), render_png(&optical(&template_svg(), 22), 44, 0.0).unwrap()).unwrap();
    }
}
