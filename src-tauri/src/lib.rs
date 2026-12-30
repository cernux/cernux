//! Cernux - backend (Rust / Tauri 2). Where hosts meet credentials.
//!
//! The backend owns secrets, lock state, SSH sessions and encrypted storage.
//! The WebView only receives metadata, states and terminal data.

mod arrange;
mod autostart;
mod brand;
#[cfg(test)]
mod brand_assets;
mod ai;
mod commands;
mod discovery;
mod error;
mod legacy;
mod live;
mod model;
mod net;
mod providers;
mod secret;
mod sftp;
mod sources;
mod ssh;
mod state;
mod tunnels;
mod update;
mod vault;
mod windrag;
mod winstate;
#[cfg(windows)]
mod winsec;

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
    let show = MenuItem::with_id(app, "show", "Open Cernux", true, None::<&str>)?;
    let tunnels = MenuItem::with_id(app, "tunnels", "Tunnels", true, None::<&str>)?;
    let lock = MenuItem::with_id(app, "lock", "Lock now", true, None::<&str>)?;
    let quit = MenuItem::with_id(app, "quit", "Quit (closes all sessions and tunnels)", true, None::<&str>)?;
    let menu = Menu::with_items(app, &[&show, &tunnels, &lock, &PredefinedMenuItem::separator(app)?, &quit])?;
    let mut b = TrayIconBuilder::with_id("main")
        .tooltip("Cernux - Where hosts meet credentials.")
        .menu(&menu)
        .show_menu_on_left_click(false)
        .on_menu_event(|app, e| match e.id.as_ref() {
            "show" => show_main(app),
            "lock" => {
                let st = app.state::<Arc<state::AppState>>().inner().clone();
                tauri::async_runtime::spawn(async move { st.lock("manual").await });
            }
            "tunnels" => {
                let app = app.clone();
                tauri::async_runtime::spawn(async move { commands::open_tunnels(&app).await });
            }
            "quit" => app.exit(0),
            _ => {}
        })
        .on_tray_icon_event(|tray, e| {
            if let TrayIconEvent::Click { button: MouseButton::Left, button_state: MouseButtonState::Up, .. } = e {
                show_main(tray.app_handle());
            }
        });
    // In the theme's colours (brand.rs); macOS: monochrome template that the menu bar tints.
    match brand::tray_initial(app.handle()) {
        Some((icon, true)) => b = b.icon_templated(icon),
        Some((icon, false)) => b = b.icon(icon),
        None => {
            if let Some(icon) = app.default_window_icon() {
                b = b.icon(icon.clone());
            }
        }
    }
    b.build(app)?;
    Ok(())
}

/// No core dumps of this process: they would contain decrypted vault data and session keys.
/// (Linux: also keeps other processes of the same user from attaching a debugger.)
fn harden_process() {
    #[cfg(unix)]
    {
        let zero = libc::rlimit { rlim_cur: 0, rlim_max: 0 };
        // SAFETY: plain syscalls with valid arguments; failure is harmless (best effort).
        unsafe {
            libc::setrlimit(libc::RLIMIT_CORE, &zero);
            #[cfg(target_os = "linux")]
            libc::prctl(libc::PR_SET_DUMPABLE, 0, 0, 0, 0);
        }
    }
}

/// Linux and macOS: the system asked Cernux to end (log-out, shutdown, `kill`).
#[cfg(unix)]
static TERMINATED: AtomicBool = AtomicBool::new(false);

/// Log-out, shutdown and `kill` send a signal, which would end the process at once: the CLI data
/// would stay on disk until the next start, and half-copied files on servers. Leave as when
/// Windows shuts down instead; a second signal, or an exit that does not finish, ends it anyway.
#[cfg(unix)]
fn exit_on_signals(app: tauri::AppHandle) {
    use tokio::signal::unix::{signal, SignalKind};
    tauri::async_runtime::spawn(async move {
        let (Ok(mut term), Ok(mut hup), Ok(mut int)) = (signal(SignalKind::terminate()), signal(SignalKind::hangup()), signal(SignalKind::interrupt())) else {
            return;
        };
        for first in [true, false] {
            tokio::select! { _ = term.recv() => {} _ = hup.recv() => {} _ = int.recv() => {} }
            if !first {
                std::process::exit(1);
            }
            TERMINATED.store(true, Ordering::SeqCst);
            std::thread::spawn(|| {
                std::thread::sleep(std::time::Duration::from_secs(8));
                std::process::exit(1);
            });
            app.exit(0);
        }
    });
}

/// Is the system ending the user's session? Windows (shutting down, restarting, signing out): the
/// event loop then goes straight to `RunEvent::Exit` (WM_ENDSESSION), without `CloseRequested` or
/// `ExitRequested`. Elsewhere: see `exit_on_signals`.
fn session_ending() -> bool {
    #[cfg(windows)]
    {
        use windows_sys::Win32::UI::WindowsAndMessaging::{GetSystemMetrics, SM_SHUTTINGDOWN};
        // SAFETY: plain query without pointers.
        unsafe { GetSystemMetrics(SM_SHUTTINGDOWN) != 0 }
    }
    #[cfg(not(windows))]
    TERMINATED.load(Ordering::SeqCst)
}

/// `cernux mcp`: the MCP server an AI assistant starts (D43). Returns the exit code.
pub fn mcp_main() -> i32 {
    ai::bridge::run()
}

pub fn run() {
    harden_process();
    // TLS for the updater's HTTP client (reqwest with rustls, no provider of its own): ring, as in
    // net.rs. Cernux's own HTTPS client passes its provider explicitly.
    let _ = rustls::crypto::ring::default_provider().install_default();
    tauri::Builder::default()
        // A second instance would race on the vault file: focus the first one instead.
        .plugin(tauri_plugin_single_instance::init(|app, _args, _cwd| {
            // Launching the app again shows the (possibly hidden) main window.
            show_main(app);
        }))
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_clipboard_manager::init())
        // Used from Rust only (update.rs); no capability grants its commands to the interface.
        .plugin(tauri_plugin_updater::Builder::new().build())
        .setup(|app| {
            let dir = app.path().app_data_dir()?;
            vault::ensure_private_dir(&dir)?;
            vault::remove_leftovers(&dir);
            // First start after the rename from "SSH Client": copy its data (D35).
            let imported = legacy::import(&dir);
            app.manage(brand::Brand::load(&dir));
            let st = Arc::new(state::AppState::new(dir));
            st.ai.init(Arc::downgrade(&st));
            st.legacy_imported.store(imported, Ordering::SeqCst);
            // Crash recovery: remove CLI runtime data left by a previous run.
            providers::bitwarden::cleanup_runtime(&st.runtime_dir());
            // Copies of server files opened last time (D45).
            if let Ok(root) = sftp::open_root(app.handle()) {
                sftp::cleanup_opened(&root);
            }
            let _ = st.app.set(app.handle().clone());
            st.spawn_auto_lock();
            st.spawn_manager_checks();
            #[cfg(unix)]
            exit_on_signals(app.handle().clone());
            sources::spawn_watcher(st.clone());
            app.manage(update::Updates::default());
            update::spawn_scheduler(app.handle().clone(), st.clone());
            windrag::init();
            // Window positions: written at most every 2 s, only when something moved.
            {
                let st = st.clone();
                tauri::async_runtime::spawn(async move {
                    loop {
                        tokio::time::sleep(std::time::Duration::from_secs(2)).await;
                        st.winstate.flush();
                    }
                });
            }
            // The main window starts hidden and appears where it was last time.
            if let Some(main) = app.get_webview_window("main") {
                if let Some(g) = st.winstate.get(&["main:tabs".to_string()]) {
                    winstate::apply_to_window(app.handle(), &main, &g);
                }
                let _ = main.show();
            }
            app.manage(st);
            // Without a tray (e.g. no indicator support), closing the main window quits.
            TRAY.store(build_tray(app).is_ok(), Ordering::SeqCst);
            // Icons in the colours of the theme used last time (the interface confirms them).
            brand::apply_all(app.handle());
            Ok(())
        })
        .on_window_event(|window, event| {
            // Remember where windows are (in memory; written by the flush task and at exit).
            if matches!(event, tauri::WindowEvent::Moved(_) | tauri::WindowEvent::Resized(_) | tauri::WindowEvent::CloseRequested { .. }) {
                let st = window.state::<Arc<state::AppState>>();
                st.winstate.record(window, st.main_narrow.load(Ordering::SeqCst));
            }
            // A detached terminal window dragged by its title bar onto the main window's tabs.
            if let tauri::WindowEvent::Moved(_) = event {
                windrag::on_moved(window.app_handle(), window.label());
            }
            // Main window X: keep running in the tray (sessions and terminal windows stay open).
            if let tauri::WindowEvent::CloseRequested { api, .. } = event {
                if window.label() == "main" && TRAY.load(Ordering::SeqCst) {
                    api.prevent_close();
                    let _ = window.hide();
                }
                return;
            }
            if let tauri::WindowEvent::Destroyed = event {
                window.state::<Arc<state::AppState>>().winstate.forget(window.label());
                window.state::<Arc<state::AppState>>().needs_place.lock().unwrap_or_else(|e| e.into_inner()).remove(window.label());
                window.state::<Arc<state::AppState>>().windrag.window_gone(window.label());
                brand::window_gone(window.app_handle(), window.label());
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
            commands::settings_patch,
            commands::profile_remember_entry,
            commands::ui_set_collapsed,
            commands::context_create,
            commands::context_update,
            commands::context_delete,
            commands::inventory_import,
            commands::inventory_import_path,
            commands::source_sync,
            commands::source_remove,
            commands::live_source_test,
            commands::live_source_save,
            commands::live_source_sync,
            commands::live_source_remove,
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
            commands::provider_retry,
            commands::provider_authenticate,
            commands::provider_lock,
            commands::profile_save,
            commands::profile_duplicate,
            commands::profile_delete,
            commands::profile_set_password,
            commands::password_save,
            commands::known_host_remove,
            commands::agent_identities,
            commands::connect_start,
            commands::host_probe,
            commands::connect_respond,
            commands::connect_cancel,
            commands::session_attach,
            commands::session_input,
            commands::session_ack,
            commands::dialog_take_paths,
            commands::sources_reports_take,
            commands::session_resize,
            commands::session_close,
            commands::session_become_root,
            commands::providers_detect,
            commands::inventory_apply,
            commands::session_list,
            commands::window_detach,
            commands::window_session,
            commands::window_reattach,
            commands::window_can_reconnect,
            commands::window_reconnect,
            commands::window_session_waiting,
            commands::window_session_swap,
            commands::window_close_self,
            commands::window_tab_drag,
            commands::main_tabbar_rect,
            commands::window_drag_support,
            commands::brand_apply,
            commands::ui_set_window_mode,
            commands::window_mode_get,
            commands::main_window_layout,
            commands::windows_reattach_all,
            commands::windows_arrange,
            commands::dialog_open,
            commands::dialog_init,
            commands::session_password_candidates,
            commands::session_send_password,
            commands::session_sudo_answer,
            commands::ai_status,
            commands::ai_consent,
            commands::ai_approve,
            commands::ai_stop,
            commands::ai_revoke,
            commands::ai_listening,
            commands::ai_client_add,
            commands::ai_client_update,
            commands::ai_client_new_key,
            commands::ai_client_remove,
            commands::ai_client_setup,
            commands::ai_open_done,
            commands::ai_bundle_save,
            commands::tunnels_list,
            commands::tunnel_save,
            commands::tunnel_remove,
            commands::tunnel_start,
            commands::tunnel_stop,
            commands::tunnel_answer,
            commands::tunnel_free_port,
            commands::autostart_get,
            commands::autostart_set,
            commands::sftp_from_session,
            commands::sftp_open_window,
            commands::sftp_discard,
            commands::sftp_window_info,
            commands::sftp_save_paths,
            commands::sftp_recent,
            commands::sftp_cancel,
            commands::sftp_delete_local,
            commands::sftp_rename_local,
            commands::sftp_mkdir_local,
            commands::sftp_list_remote,
            commands::sftp_list_local,
            commands::sftp_mkdir,
            commands::sftp_rename,
            commands::sftp_remove,
            commands::sftp_upload,
            commands::sftp_download,
            commands::sftp_open_local,
            commands::sftp_open_remote,
            update::update_status,
            update::update_check,
            update::update_install,
            update::update_open_work,
            update::update_take_failure,
        ])
        .build(tauri::generate_context!())
        .expect("error while building Cernux")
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
                st.winstate.flush();
                // Bounded: a stalled server or CLI must never keep the process alive (the
                // single-instance plugin would then focus a hung instance forever), and much
                // sooner when the system is waiting for Cernux to shut down.
                tauri::async_runtime::block_on(async move {
                    if session_ending() {
                        st.end_session().await;
                        return;
                    }
                    let _ = tokio::time::timeout(std::time::Duration::from_secs(20), async {
                        st.lock("exit").await;
                        st.sessions.close_all().await;
                        st.tunnels.close_all().await;
                    })
                    .await;
                });
                // Copies of opened server files (D45): after the lock, which stops SFTP (an "Open"
                // finishing during the exit cannot leave one behind).
                if let Ok(root) = sftp::open_root(app) {
                    sftp::cleanup_opened(&root);
                }
            }
        });
}
