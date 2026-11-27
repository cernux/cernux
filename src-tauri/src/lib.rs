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

use std::sync::Arc;

use tauri::Manager;

pub fn run() {
    tauri::Builder::default()
        // A second instance would race on the vault file: focus the first one instead.
        .plugin(tauri_plugin_single_instance::init(|app, _args, _cwd| {
            if let Some(w) = app.get_webview_window("main") {
                let _ = w.set_focus();
            }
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
            Ok(())
        })
        .on_window_event(|window, event| {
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
            if let tauri::RunEvent::Exit = event {
                let st = app.state::<Arc<state::AppState>>().inner().clone();
                tauri::async_runtime::block_on(async move {
                    st.lock("exit").await;
                    st.sessions.close_all().await;
                });
            }
        });
}
