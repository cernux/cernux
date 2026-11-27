//! SSH Client - backend (Rust / Tauri 2).
//!
//! The backend owns secrets, lock state, SSH sessions and encrypted storage.
//! The WebView only receives metadata, states and terminal data.

mod commands;
mod discovery;
mod error;
mod model;
mod providers;
mod secret;
mod sftp;
mod sources;
mod ssh;
mod state;
mod vault;

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use tauri::menu::{Menu, MenuItem, PredefinedMenuItem};
use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
use tauri::{AppHandle, Manager};

/// True when the tray icon exists: closing the main window then only hides it.
static TRAY: AtomicBool = AtomicBool::new(false);

/// Bring the main window back (tray, second launch, macOS dock click).
fn show_main(app: &AppHandle) {
    if let Some(w) = app.get_webview_window("main") {
        let _ = w.show();
        let _ = w.unminimize();
        let _ = w.set_focus();
    }
}

/// System tray / menu bar icon. Right click: menu; left click (Windows/macOS): open the window.
fn build_tray(app: &tauri::App) -> tauri::Result<()> {
    let show = MenuItem::with_id(app, "show", "Open SSH Client", true, None::<&str>)?;
    let lock = MenuItem::with_id(app, "lock", "Lock now", true, None::<&str>)?;
    let quit = MenuItem::with_id(app, "quit", "Quit (closes all sessions)", true, None::<&str>)?;
    let menu = Menu::with_items(app, &[&show, &lock, &PredefinedMenuItem::separator(app)?, &quit])?;
    let mut b = TrayIconBuilder::with_id("main")
        .tooltip("SSH Client")
        .menu(&menu)
        .show_menu_on_left_click(false)
        .on_menu_event(|app, e| match e.id.as_ref() {
            "show" => show_main(app),
            "lock" => {
                let st = app.state::<Arc<state::AppState>>().inner().clone();
                tauri::async_runtime::spawn(async move { st.lock("manual").await });
            }
            "quit" => app.exit(0),
            _ => {}
        })
        .on_tray_icon_event(|tray, e| {
            if let TrayIconEvent::Click { button: MouseButton::Left, button_state: MouseButtonState::Up, .. } = e {
                show_main(tray.app_handle());
            }
        });
    if let Some(icon) = app.default_window_icon() {
        b = b.icon(icon.clone());
    }
    b.build(app)?;
    Ok(())
}

pub fn run() {
    tauri::Builder::default()
        // A second instance would race on the vault file: focus the first one instead.
        .plugin(tauri_plugin_single_instance::init(|app, _args, _cwd| {
            // Launching the app again shows the (possibly hidden) main window.
            show_main(app);
        }))
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_clipboard_manager::init())
        .setup(|app| {
            let dir = app.path().app_data_dir()?;
            vault::ensure_private_dir(&dir)?;
            let st = Arc::new(state::AppState::new(dir));
            // Crash recovery: remove CLI runtime data left by a previous run.
            providers::bitwarden::cleanup_runtime(&st.runtime_dir());
            let _ = st.app.set(app.handle().clone());
            st.spawn_auto_lock();
            sources::spawn_watcher(st.clone());
            app.manage(st);
            // Without a tray (e.g. no indicator support), closing the main window quits.
            TRAY.store(build_tray(app).is_ok(), Ordering::SeqCst);
            Ok(())
        })
        .on_window_event(|window, event| {
            // Main window X: keep running in the tray (sessions and terminal windows stay open).
            if let tauri::WindowEvent::CloseRequested { api, .. } = event {
                if window.label() == "main" && TRAY.load(Ordering::SeqCst) {
                    api.prevent_close();
                    let _ = window.hide();
                }
                return;
            }
            if let tauri::WindowEvent::Destroyed = event {
                if window.label() == "main" {
                    // Closing the main window quits the app (sessions end, keys wiped).
                    window.app_handle().exit(0);
                } else {
                    commands::on_window_destroyed(window.app_handle(), window.label());
                }
            }
        })
        .invoke_handler(tauri::generate_handler![
            commands::vault_status,
            commands::vault_create,
            commands::vault_unlock,
            commands::vault_lock,
            commands::vault_change_password,
            commands::vault_reset,
            commands::backup_export,
            commands::backup_restore,
            commands::activity,
            commands::state_get,
            commands::settings_update,
            commands::context_create,
            commands::context_update,
            commands::context_delete,
            commands::inventory_import,
            commands::inventory_import_path,
            commands::source_sync,
            commands::source_remove,
            commands::hosts_keep,
            commands::inventory_rename,
            commands::inventory_delete,
            commands::inventory_remove_hosts,
            commands::host_update,
            commands::host_set_sudo,
            commands::host_remove,
            commands::host_clear_associations,
            commands::association_confirm,
            commands::credentials_search,
            commands::provider_save,
            commands::provider_delete,
            commands::provider_forget_pairing,
            commands::provider_status,
            commands::provider_authenticate,
            commands::provider_lock,
            commands::profile_save,
            commands::profile_duplicate,
            commands::profile_delete,
            commands::known_host_remove,
            commands::agent_identities,
            commands::connect_start,
            commands::connect_respond,
            commands::connect_cancel,
            commands::session_attach,
            commands::session_input,
            commands::session_resize,
            commands::session_close,
            commands::session_list,
            commands::window_detach,
            commands::window_session,
            commands::window_reattach,
            commands::window_close_self,
            commands::session_password_candidates,
            commands::session_send_password,
            commands::sftp_from_session,
            commands::sftp_open_window,
            commands::sftp_window_info,
            commands::sftp_list_remote,
            commands::sftp_list_local,
            commands::sftp_mkdir,
            commands::sftp_rename,
            commands::sftp_remove,
            commands::sftp_upload,
            commands::sftp_download,
        ])
        .build(tauri::generate_context!())
        .expect("error while building SSH Client")
        .run(|app, event| {
            // macOS: clicking the Dock icon brings the window back.
            #[cfg(target_os = "macos")]
            if let tauri::RunEvent::Reopen { .. } = event {
                show_main(app);
            }
            // Last window closed while in the tray: keep running.
            if let tauri::RunEvent::ExitRequested { api, code, .. } = &event {
                if code.is_none() && TRAY.load(Ordering::SeqCst) {
                    api.prevent_exit();
                }
            }
            if let tauri::RunEvent::Exit = event {
                let st = app.state::<Arc<state::AppState>>().inner().clone();
                tauri::async_runtime::block_on(async move {
                    st.lock("exit").await;
                    st.sessions.close_all().await;
                });
            }
        });
}
