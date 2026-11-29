//! Global application state and lock lifecycle (spec §7.3).
//!
//! The backend is the single authority: every privileged command checks the lock state
//! here (hiding a window is never enough). Locking cancels pending prompts/connections,
//! locks provider sessions owned by the app, wipes the DEK (zeroized on drop) and detaches
//! every terminal view.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant, SystemTime};

use tauri::{AppHandle, Emitter, Manager};
use tokio::sync::{oneshot, Mutex, RwLock};

use crate::error::{AppError, AppResult};
use crate::model::State;
use crate::providers::{self, CredentialProvider};
use crate::ssh::connect::ConnectResponse;
use crate::ssh::SessionManager;
use crate::vault::{self, Unlocked};

pub struct AppState {
    pub data_dir: PathBuf,
    vault: Mutex<Option<Unlocked>>,
    unlocked: Arc<AtomicBool>,
    epoch: AtomicU64,
    auto_lock_minutes: AtomicU32,
    pub providers: RwLock<HashMap<String, Arc<dyn CredentialProvider>>>,
    pub sessions: SessionManager,
    pub pending: std::sync::Mutex<HashMap<String, oneshot::Sender<ConnectResponse>>>,
    pub connects: std::sync::Mutex<HashMap<String, tokio::task::AbortHandle>>,
    /// Detached window label -> session id.
    pub detached: std::sync::Mutex<HashMap<String, String>>,
    pub sftp: crate::sftp::SftpManager,
    /// SFTP window label -> SFTP session id.
    pub sftp_windows: std::sync::Mutex<HashMap<String, String>>,
    /// Main window geometry before it was narrowed to the sidebar ("separate windows" mode).
    pub main_normal: std::sync::Mutex<Option<crate::winstate::Geo>>,
    /// The main window is narrowed to the sidebar (its geometry is remembered as `main:windows`).
    pub main_narrow: AtomicBool,
    /// Window positions and sizes remembered between sessions.
    pub winstate: crate::winstate::WinState,
    /// Terminal windows opened in the separate-windows mode without a remembered place of their
    /// own (or a second window of the same host): "Organize windows" places them in free cells.
    pub needs_place: std::sync::Mutex<std::collections::HashSet<String>>,
    /// One window arrangement at a time (connections opened in quick succession).
    pub arrange_lock: Mutex<()>,
    /// Typed passwords waiting for the user's "save it?" answer (token -> offer), at most
    /// SAVE_OFFER_TTL, cleared on lock.
    pending_saves: std::sync::Mutex<HashMap<String, PendingSave>>,
    /// Detached windows dragged by their title bar onto the main window's tabs.
    pub windrag: crate::windrag::WinDrag,
    /// Files to show in an Import dialog window that is being opened (label -> paths).
    pub dialog_paths: std::sync::Mutex<HashMap<String, Vec<String>>>,
    last_activity: std::sync::Mutex<Instant>,
    failures: std::sync::Mutex<u32>,
    pub app: OnceLock<AppHandle>,
    /// The data was copied from SSH Client's folder at this start (legacy.rs, D35).
    pub legacy_imported: AtomicBool,
}

/// A typed password the user may choose to save (D34).
pub struct PendingSave {
    pub profile_id: String,
    pub username: String,
    pub address: String,
    pub port: u16,
    pub title: String,
    pub password: zeroize::Zeroizing<String>,
    created: Instant,
}

const SAVE_OFFER_TTL: Duration = Duration::from_secs(300);

#[derive(serde::Serialize, Clone)]
pub struct LockedEvent {
    pub reason: String,
}

impl AppState {
    pub fn new(data_dir: PathBuf) -> Self {
        let unlocked = Arc::new(AtomicBool::new(false));
        let winstate = crate::winstate::WinState::load(&data_dir);
        AppState {
            data_dir,
            vault: Mutex::new(None),
            sessions: SessionManager::new(unlocked.clone()),
            unlocked,
            epoch: AtomicU64::new(0),
            auto_lock_minutes: AtomicU32::new(15),
            providers: RwLock::new(HashMap::new()),
            pending: std::sync::Mutex::new(HashMap::new()),
            connects: std::sync::Mutex::new(HashMap::new()),
            detached: std::sync::Mutex::new(HashMap::new()),
            sftp: crate::sftp::SftpManager::default(),
            sftp_windows: std::sync::Mutex::new(HashMap::new()),
            main_normal: std::sync::Mutex::new(None),
            main_narrow: AtomicBool::new(false),
            winstate,
            needs_place: std::sync::Mutex::new(std::collections::HashSet::new()),
            arrange_lock: Mutex::new(()),
            pending_saves: std::sync::Mutex::new(HashMap::new()),
            windrag: crate::windrag::WinDrag::default(),
            dialog_paths: std::sync::Mutex::new(HashMap::new()),
            last_activity: std::sync::Mutex::new(Instant::now()),
            failures: std::sync::Mutex::new(0),
            app: OnceLock::new(),
            legacy_imported: AtomicBool::new(false),
        }
    }

    /// Keep a typed password until the user answers the "save it?" question (or 5 minutes).
    #[allow(clippy::too_many_arguments)]
    pub fn offer_save(&self, token: &str, profile_id: &str, username: &str, address: &str, port: u16, title: &str, password: zeroize::Zeroizing<String>) {
        let mut m = self.pending_saves.lock().unwrap_or_else(|e| e.into_inner());
        m.retain(|_, p| p.created.elapsed() < SAVE_OFFER_TTL);
        m.insert(
            token.to_string(),
            PendingSave {
                profile_id: profile_id.into(),
                username: username.into(),
                address: address.into(),
                port,
                title: title.into(),
                password,
                created: Instant::now(),
            },
        );
    }

    /// The offer for this token (removed), if not expired.
    pub fn take_save(&self, token: &str) -> Option<PendingSave> {
        let p = self.pending_saves.lock().unwrap_or_else(|e| e.into_inner()).remove(token)?;
        (p.created.elapsed() < SAVE_OFFER_TTL).then_some(p)
    }

    /// Put an offer back (saving in the password manager failed: the user may retry).
    pub fn restore_save(&self, token: &str, offer: PendingSave) {
        self.pending_saves.lock().unwrap_or_else(|e| e.into_inner()).insert(token.to_string(), offer);
    }

    pub fn runtime_dir(&self) -> PathBuf {
        self.data_dir.join("runtime")
    }

    pub fn is_unlocked(&self) -> bool {
        self.unlocked.load(Ordering::SeqCst)
    }

    pub fn epoch(&self) -> u64 {
        self.epoch.load(Ordering::SeqCst)
    }

    pub fn touch(&self) {
        *self.last_activity.lock().unwrap_or_else(|e| e.into_inner()) = Instant::now();
    }

    /// Authorization only. It does NOT count as user activity: background tasks (source-file
    /// watcher...) go through here too and must never keep the app unlocked. User activity is
    /// reported by the `activity` command and terminal input.
    pub fn require_unlocked(&self) -> AppResult<()> {
        if self.is_unlocked() {
            Ok(())
        } else {
            Err(AppError::Locked)
        }
    }

    /// Read-only access to the decrypted state.
    pub async fn read<R>(&self, f: impl FnOnce(&State) -> R) -> AppResult<R> {
        self.require_unlocked()?;
        let g = self.vault.lock().await;
        let u = g.as_ref().ok_or(AppError::Locked)?;
        Ok(f(&u.state))
    }

    /// Transactional mutation: applied in memory, persisted atomically; rolled back if
    /// the closure or the save fails.
    pub async fn mutate<R>(&self, f: impl FnOnce(&mut State) -> AppResult<R>) -> AppResult<R> {
        self.mutate_inner(f, true).await
    }

    /// Same as `mutate`, without telling the windows to refresh (interface state nobody else
    /// shows: collapsed groups, SFTP folders).
    pub async fn mutate_quiet<R>(&self, f: impl FnOnce(&mut State) -> AppResult<R>) -> AppResult<R> {
        self.mutate_inner(f, false).await
    }

    async fn mutate_inner<R>(&self, f: impl FnOnce(&mut State) -> AppResult<R>, notify: bool) -> AppResult<R> {
        self.require_unlocked()?;
        let mut g = self.vault.lock().await;
        let u = g.as_mut().ok_or(AppError::Locked)?;
        let backup = u.state.clone();
        let r = match f(&mut u.state) {
            Ok(r) => r,
            Err(e) => {
                u.state = backup;
                return Err(e);
            }
        };
        if let Err(e) = u.save() {
            u.state = backup;
            return Err(e);
        }
        self.auto_lock_minutes.store(u.state.settings.auto_lock_minutes, Ordering::SeqCst);
        drop(g);
        // The main window and open dialog windows refresh what they show (no payload).
        if let Some(app) = self.app.get().filter(|_| notify) {
            let _ = app.emit("state-changed", ());
        }
        Ok(r)
    }

    async fn finish_unlock(&self, u: Unlocked) {
        self.auto_lock_minutes.store(u.state.settings.auto_lock_minutes, Ordering::SeqCst);
        let rt = self.runtime_dir();
        let mut map = HashMap::new();
        for p in &u.state.providers {
            map.insert(p.id.clone(), providers::build(p, u.state.provider_secrets.get(&p.id), &rt));
        }
        *self.providers.write().await = map;
        *self.vault.lock().await = Some(u);
        self.unlocked.store(true, Ordering::SeqCst);
        self.touch();
    }

    pub async fn create(&self, password: String) -> AppResult<()> {
        let password = zeroize::Zeroizing::new(password);
        if vault::exists(&self.data_dir) {
            return Err(AppError::AlreadyExists);
        }
        let dir = self.data_dir.clone();
        let u = tokio::task::spawn_blocking(move || Unlocked::create(&dir, &password))
            .await
            .map_err(|_| AppError::Other("internal error".into()))??;
        self.finish_unlock(u).await;
        Ok(())
    }

    pub async fn unlock(&self, password: String) -> AppResult<()> {
        let password = zeroize::Zeroizing::new(password);
        if self.is_unlocked() {
            return Ok(());
        }
        // Progressive local delay after failures (in addition to the Argon2id cost).
        let n = *self.failures.lock().unwrap_or_else(|e| e.into_inner());
        if n > 0 {
            let secs = (1u64 << (n - 1).min(5)).min(30);
            tokio::time::sleep(Duration::from_secs(secs)).await;
        }
        let dir = self.data_dir.clone();
        let res = tokio::task::spawn_blocking(move || Unlocked::unlock(&dir, &password))
            .await
            .map_err(|_| AppError::Other("internal error".into()))?;
        match res {
            Ok(u) => {
                *self.failures.lock().unwrap_or_else(|e| e.into_inner()) = 0;
                self.finish_unlock(u).await;
                Ok(())
            }
            Err(e) => {
                *self.failures.lock().unwrap_or_else(|e| e.into_inner()) += 1;
                Err(e)
            }
        }
    }

    pub async fn change_password(&self, current: String, new: String) -> AppResult<()> {
        let current = zeroize::Zeroizing::new(current);
        let new = zeroize::Zeroizing::new(new);
        self.require_unlocked()?;
        let mut g = self.vault.lock().await;
        let u = g.as_mut().ok_or(AppError::Locked)?;
        // Argon2 twice (verify + new): run on the blocking pool without holding a runtime thread.
        tokio::task::block_in_place(|| u.change_password(&current, &new))
    }

    /// Encrypted backup of the current data. Requires the master password again (someone at an
    /// unlocked computer cannot take the data away without it).
    pub async fn export_backup(&self, master: String, backup_password: String, include_secrets: bool) -> AppResult<Vec<u8>> {
        let master = zeroize::Zeroizing::new(master);
        let backup_password = zeroize::Zeroizing::new(backup_password);
        self.require_unlocked()?;
        let g = self.vault.lock().await;
        let u = g.as_ref().ok_or(AppError::Locked)?;
        tokio::task::block_in_place(|| {
            u.verify_password(&master).map_err(|_| AppError::invalid("The master password is not correct."))?;
            crate::vault::export_backup(&u.state, &backup_password, include_secrets, crate::vault::KDF_DEFAULT)
        })
    }

    /// Decrypt a backup (preview or restore). Requires the master password of this vault.
    pub async fn open_backup(&self, master: String, bytes: Vec<u8>, backup_password: String) -> AppResult<(crate::vault::BackupFile, State)> {
        let master = zeroize::Zeroizing::new(master);
        let backup_password = zeroize::Zeroizing::new(backup_password);
        self.require_unlocked()?;
        {
            let g = self.vault.lock().await;
            let u = g.as_ref().ok_or(AppError::Locked)?;
            tokio::task::block_in_place(|| u.verify_password(&master)).map_err(|_| AppError::invalid("The master password is not correct."))?;
        }
        tokio::task::block_in_place(|| crate::vault::read_backup(&bytes, &backup_password)).map_err(|e| match e {
            AppError::BadPassword | AppError::Integrity => AppError::invalid("Wrong backup password, or the file is damaged."),
            e => e,
        })
    }

    /// Replace all data with a backup's (open sessions keep running). Without secrets in the
    /// backup, the current credentials of password managers with the same id are kept.
    pub async fn restore_state(&self, mut new: State, includes_secrets: bool) -> AppResult<()> {
        self.require_unlocked()?;
        let ids: Vec<String> = {
            let mut g = self.vault.lock().await;
            let u = g.as_mut().ok_or(AppError::Locked)?;
            if !includes_secrets {
                for p in &new.providers {
                    if let Some(sec) = u.state.provider_secrets.get(&p.id) {
                        new.provider_secrets.insert(p.id.clone(), sec.clone());
                    }
                }
            }
            let old = std::mem::replace(&mut u.state, new);
            if let Err(e) = u.save() {
                u.state = old;
                return Err(e);
            }
            self.auto_lock_minutes.store(u.state.settings.auto_lock_minutes, Ordering::SeqCst);
            u.state.providers.iter().map(|p| p.id.clone()).collect()
        };
        // Rebuild every password-manager connector (old ones are locked first).
        let old: Vec<String> = self.providers.read().await.keys().cloned().collect();
        for id in old.iter().chain(ids.iter()) {
            self.rebuild_provider(id).await?;
        }
        Ok(())
    }

    /// Lock everything (manual, inactivity, suspend, exit).
    pub async fn lock(&self, reason: &str) {
        let was_unlocked = self.unlocked.swap(false, Ordering::SeqCst);
        self.epoch.fetch_add(1, Ordering::SeqCst);
        // Cancel pending interactive prompts and in-flight connections/searches.
        self.pending.lock().unwrap_or_else(|e| e.into_inner()).clear();
        for (_, h) in self.connects.lock().unwrap_or_else(|e| e.into_inner()).drain() {
            h.abort();
        }
        let provs: Vec<_> = self.providers.write().await.drain().map(|(_, p)| p).collect();
        for p in provs {
            let _ = tokio::time::timeout(Duration::from_secs(15), p.lock()).await;
        }
        providers::bitwarden::cleanup_runtime(&self.runtime_dir());
        let disconnect = {
            let mut g = self.vault.lock().await;
            let d = g.as_ref().map(|u| u.state.settings.disconnect_on_lock).unwrap_or(true);
            *g = None; // drops DEK/state key (zeroized)
            d
        };
        self.sessions.on_lock(disconnect).await;
        self.pending_saves.lock().unwrap_or_else(|e| e.into_inner()).clear();
        // SFTP gives file access on the server: always closed on lock.
        self.sftp.close_all().await;
        if let Some(app) = self.app.get() {
            // Close detached terminal windows (sessions stay in the backend) and SFTP windows.
            let mut labels: Vec<String> = self.detached.lock().unwrap_or_else(|e| e.into_inner()).keys().cloned().collect();
            labels.extend(self.sftp_windows.lock().unwrap_or_else(|e| e.into_inner()).drain().map(|(l, _)| l));
            // Dialog windows (Settings, Import, editors) show and change app data.
            labels.extend(app.webview_windows().into_keys().filter(|l| l.starts_with(crate::commands::DLG)));
            self.dialog_paths.lock().unwrap_or_else(|e| e.into_inner()).clear();
            for l in labels {
                if let Some(w) = app.get_webview_window(&l) {
                    let _ = w.destroy();
                }
            }
            if was_unlocked {
                let _ = app.emit("app-locked", LockedEvent { reason: reason.to_string() });
            }
        }
    }

    /// Destructive local reset (forgotten password). External vaults are untouched.
    pub async fn reset(&self) -> AppResult<()> {
        self.lock("reset").await;
        self.winstate.clear();
        self.sessions.close_all().await;
        vault::destroy(&self.data_dir)?;
        let _ = std::fs::remove_dir_all(self.runtime_dir());
        Ok(())
    }

    /// Auto-lock on inactivity and on detected system suspend (best effort: the
    /// monotonic clock does not advance during suspend on Linux/macOS).
    pub fn spawn_auto_lock(self: &Arc<Self>) {
        let me = self.clone();
        tauri::async_runtime::spawn(async move {
            let tick = Duration::from_secs(10);
            let mut last_wall = SystemTime::now();
            let mut last_mono = Instant::now();
            loop {
                tokio::time::sleep(tick).await;
                let wall = SystemTime::now();
                let mono = Instant::now();
                let wall_d = wall.duration_since(last_wall).unwrap_or_default();
                let mono_d = mono.duration_since(last_mono);
                last_wall = wall;
                last_mono = mono;
                if !me.is_unlocked() {
                    continue;
                }
                if wall_d > mono_d + Duration::from_secs(30) {
                    me.lock("suspend").await;
                    continue;
                }
                let idle = me.last_activity.lock().unwrap_or_else(|e| e.into_inner()).elapsed();
                let limit = Duration::from_secs(60 * me.auto_lock_minutes.load(Ordering::SeqCst).max(1) as u64);
                if idle > limit {
                    me.lock("inactivity").await;
                }
            }
        });
    }

    pub async fn provider(&self, id: &str) -> AppResult<Arc<dyn CredentialProvider>> {
        self.require_unlocked()?;
        self.providers
            .read()
            .await
            .get(id)
            .cloned()
            .ok_or_else(|| AppError::NotFound("password manager".into()))
    }

    /// Replace (or remove) the runtime of one provider after a config change.
    pub async fn rebuild_provider(&self, id: &str) -> AppResult<()> {
        let (inst, secret) = self
            .read(|s| (s.provider(id).cloned(), s.provider_secrets.get(id).cloned()))
            .await?;
        let old = self.providers.write().await.remove(id);
        if let Some(old) = old {
            old.lock().await;
        }
        if let Some(inst) = inst {
            let p = providers::build(&inst, secret.as_ref(), &self.runtime_dir());
            self.providers.write().await.insert(id.to_string(), p);
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Background reads (source-file watcher) must not count as user activity, otherwise the
    /// inactivity lock never fires.
    #[tokio::test]
    async fn background_reads_do_not_postpone_auto_lock() {
        let d = tempfile::tempdir().unwrap();
        let st = AppState::new(d.path().to_path_buf());
        st.create("state test master password".into()).await.unwrap();
        let past = Instant::now() - Duration::from_secs(600);
        *st.last_activity.lock().unwrap() = past;
        st.read(|s| s.hosts.len()).await.unwrap();
        st.mutate(|_| Ok(())).await.unwrap();
        st.require_unlocked().unwrap();
        assert_eq!(*st.last_activity.lock().unwrap(), past);
        st.touch();
        assert!(st.last_activity.lock().unwrap().elapsed() < Duration::from_secs(5));
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn backup_export_restore_requires_master_and_keeps_current_credentials() {
        let d = tempfile::tempdir().unwrap();
        let st = AppState::new(d.path().to_path_buf());
        let master = "state test master password";
        st.create(master.into()).await.unwrap();
        st.mutate(|s| {
            s.settings.default_port = 2201;
            s.recent = vec!["x".into()];
            s.provider_secrets.insert(
                "bw".into(),
                crate::model::ProviderSecret::Bitwarden {
                    client_id: crate::secret::Sensitive::new("user.a".into()),
                    client_secret: crate::secret::Sensitive::new("sec".into()),
                    master_password: None,
                },
            );
            s.providers.push(crate::model::ProviderInstance {
                id: "bw".into(),
                kind: crate::model::ProviderKind::Bitwarden,
                name: "bw".into(),
                enabled: false,
                endpoint: None,
                server_url: None,
                cli_path: None,
                ca_cert_path: None,
                use_system_ca: true,
                remember_master_password: false,
            });
            Ok(())
        })
        .await
        .unwrap();
        assert!(st.export_backup("wrong master pw".into(), "backup password 12".into(), false).await.is_err());
        let bytes = st.export_backup(master.into(), "backup password 12".into(), false).await.unwrap();
        st.mutate(|s| {
            s.settings.default_port = 22;
            Ok(())
        })
        .await
        .unwrap();
        assert!(st.open_backup("wrong master pw".into(), bytes.clone(), "backup password 12".into()).await.is_err());
        let (meta, state) = st.open_backup(master.into(), bytes, "backup password 12".into()).await.unwrap();
        assert!(!meta.includes_secrets && state.provider_secrets.is_empty());
        st.restore_state(state, meta.includes_secrets).await.unwrap();
        let (port, has_secret) = st.read(|s| (s.settings.default_port, s.provider_secrets.contains_key("bw"))).await.unwrap();
        assert_eq!(port, 2201);
        assert!(has_secret, "current credentials kept when the backup has none");
    }
}
