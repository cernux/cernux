//! Dialog windows (Settings, Import, editors).

#[allow(unused_imports)]
use super::*;

/// What a dialog window shows (from its label) and the files to import it was opened with.
#[derive(Serialize)]
pub struct DialogInit {
    pub(super) kind: String,
    pub(super) id: Option<String>,
    pub(super) paths: Vec<String>,
}

pub(super) fn dialog_label(kind: &str, id: Option<&str>) -> AppResult<String> {
    let id_ok = |i: &str| !i.is_empty() && i.len() <= 64 && i.chars().all(|c| c.is_ascii_alphanumeric() || c == '-');
    match (kind, id) {
        ("settings" | "import" | "tunnels", None) => Ok(format!("{DLG}{kind}")),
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
    open_dialog(&app, st.inner(), kind, id, paths).await
}

/// The Tunnels window from the tray icon's menu; locked, the main window asks for the password.
pub async fn open_tunnels(app: &AppHandle) {
    let st = app.state::<Arc<AppState>>().inner().clone();
    if open_dialog(app, &st, "tunnels".into(), None, None).await.is_err() {
        crate::show_main(app);
    }
}

async fn open_dialog(app: &AppHandle, st: &Arc<AppState>, kind: String, id: Option<String>, paths: Option<Vec<String>>) -> AppResult<()> {
    st.require_unlocked()?;
    let label = dialog_label(&kind, id.as_deref())?;
    let paths: Vec<String> = paths.unwrap_or_default().into_iter().filter(|p| !p.is_empty() && p.len() <= 4096).take(1000).collect();
    let title = match (kind.as_str(), id.as_deref()) {
        ("settings", _) => "Settings".to_string(),
        ("import", _) => "Import hosts".to_string(),
        ("tunnels", _) => "Tunnels".to_string(),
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
        "tunnels" => (820.0, 480.0),
        "profile" => (780.0, 700.0),
        _ => (600.0, 560.0),
    };
    // Where this kind of window was last time, else centred.
    let keys = vec![format!("dlg:{kind}")];
    let geo = st.winstate.get(&keys);
    let make = || {
        let b = tauri::WebviewWindowBuilder::new(app, &label, tauri::WebviewUrl::App("index.html".into()))
            .title(format!("{title} - Cernux"))
            .inner_size(width, height)
            .min_inner_size(420.0, 320.0);
        match &geo {
            Some(g) => crate::winstate::apply_to_builder(app, b, g, 0.0),
            None => b.center(),
        }
    };
    // Belongs to the visible main window (stays above it, placed over it). The Tunnels window is
    // on its own: it stays when the main one is minimised or closed to the tray.
    let b = match app.get_webview_window(MAIN).filter(|m| kind != "tunnels" && m.is_visible().unwrap_or(false)) {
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
            crate::brand::decorate(app, &win);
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
