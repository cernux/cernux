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
use crate::model::{LiveSource, State};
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
    /// What the password managers found out, to write in the vault.
    learned: providers::SharedLearned,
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
    /// Background sync results waiting for the main window. Events only say "something new":
    /// any window may listen to any event name, so data goes through main-only commands.
    pub sync_reports: std::sync::Mutex<Vec<crate::sources::SyncReport>>,
    last_activity: std::sync::Mutex<Instant>,
    /// Failed master-password checks (unlock and re-authentication): progressive delay.
    failures: std::sync::Mutex<u32>,
    /// Serializes lock / unlock / create so they can never interleave (an unlock finishing in the
    /// middle of a lock left `unlocked = true` with no vault). A restore replaces the data under
    /// the vault's own lock, and a lock meanwhile makes the rest of it stop (`rebuild_provider`).
    lifecycle: Mutex<()>,
    /// Master-password checks run one at a time (parallel attempts would skip the delay).
    password_checks: Mutex<()>,
    /// Interface-only changes (collapsed groups, SFTP folders) waiting to be written.
    dirty: AtomicBool,
    save_scheduled: AtomicBool,
    pub app: OnceLock<AppHandle>,
    /// The data was copied from SSH Client's folder at this start (legacy.rs, D35).
    pub legacy_imported: AtomicBool,
    /// AI assistants' access to the sessions (D43).
    pub ai: crate::ai::AiHub,
    /// SSH tunnels (D52).
    pub tunnels: crate::tunnels::TunnelManager,
}

/// A typed password the user may choose to save (D34).
pub struct PendingSave {
    pub profile_id: String,
    pub context_id: Option<String>,
    pub username: String,
    pub address: String,
    pub port: u16,
    pub title: String,
    pub password: zeroize::Zeroizing<String>,
    created: Instant,
}

const SAVE_OFFER_TTL: Duration = Duration::from_secs(300);
/// Longest the inactivity lock waits for SFTP transfers still running.
const TRANSFER_GRACE: Duration = Duration::from_secs(8 * 3600);
/// Longest `end_session` waits (Windows complains after 5 s).
const SESSION_END_LIMIT: Duration = Duration::from_secs(2);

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
            learned: Default::default(),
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
            sync_reports: std::sync::Mutex::new(Vec::new()),
            last_activity: std::sync::Mutex::new(Instant::now()),
            failures: std::sync::Mutex::new(0),
            lifecycle: Mutex::new(()),
            password_checks: Mutex::new(()),
            dirty: AtomicBool::new(false),
            save_scheduled: AtomicBool::new(false),
            app: OnceLock::new(),
            legacy_imported: AtomicBool::new(false),
            ai: crate::ai::AiHub::default(),
            tunnels: Default::default(),
        }
    }

    /// Keep a typed password until the user answers the "save it?" question (or 5 minutes).
    #[allow(clippy::too_many_arguments)]
    pub fn offer_save(&self, token: &str, profile_id: &str, context_id: Option<String>, username: &str, address: &str, port: u16, title: &str, password: zeroize::Zeroizing<String>) {
        // A connection task that finishes after a lock must not keep the typed password.
        if !self.is_unlocked() {
            return;
        }
        let mut m = self.pending_saves.lock().unwrap_or_else(|e| e.into_inner());
        m.retain(|_, p| p.created.elapsed() < SAVE_OFFER_TTL);
        m.insert(
            token.to_string(),
            PendingSave {
                profile_id: profile_id.into(),
                context_id,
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
        let mut m = self.pending_saves.lock().unwrap_or_else(|e| e.into_inner());
        m.retain(|_, p| p.created.elapsed() < SAVE_OFFER_TTL);
        m.remove(token)
    }

    /// Put an offer back (saving in the password manager failed: the user may retry), unless the
    /// app was locked meanwhile (`epoch` is the one seen when the offer was taken).
    pub fn restore_save(&self, token: &str, offer: PendingSave, epoch: u64) {
        let mut m = self.pending_saves.lock().unwrap_or_else(|e| e.into_inner());
        if self.is_unlocked() && self.epoch() == epoch && offer.created.elapsed() < SAVE_OFFER_TTL {
            m.insert(token.to_string(), offer);
        }
    }

    /// Wipe offers older than SAVE_OFFER_TTL (called periodically: nobody may answer them).
    fn prune_saves(&self) {
        self.pending_saves.lock().unwrap_or_else(|e| e.into_inner()).retain(|_, p| p.created.elapsed() < SAVE_OFFER_TTL);
    }

    /// Write what the password managers found out: a remembered master password that was rejected
    /// is deleted (D18), unless another one was saved meanwhile, and the KeePassXC database of
    /// each entry is kept. Returns whether something changed (then to be saved).
    fn take_learned(&self, s: &mut State) -> bool {
        let learned = std::mem::take(&mut *self.learned.lock().unwrap_or_else(|e| e.into_inner()));
        let mut changed = false;
        for (id, m) in &learned.rejected_masters {
            if let Some(sec) = s.provider_secrets.get_mut(id).filter(|x| x.remembers(m)) {
                changed |= sec.forget_master_password();
            }
        }
        for ((id, entry), key) in &learned.entry_databases {
            if let Some(crate::model::ProviderSecret::Keepass { associations }) = s.provider_secrets.get_mut(id) {
                changed |= crate::model::KeePassAssociation::place_entry(associations, entry, key.expose());
            }
        }
        changed
    }

    async fn save_learned(&self) {
        if self.learned.lock().unwrap_or_else(|e| e.into_inner()).is_empty() || !self.is_unlocked() {
            return;
        }
        let _ = self
            .mutate(|s| {
                self.take_learned(s);
                Ok(())
            })
            .await;
    }

    pub fn runtime_dir(&self) -> PathBuf {
        self.data_dir.join("runtime")
    }

    /// Something needs the user (an AI assistant's bar, a question of a connection): the window
    /// showing `session` (its own window in separate-windows mode, else the main window) flashes
    /// in the taskbar until it gets the focus, unless it already has it.
    pub fn attention(&self, session: Option<&str>) {
        let Some(app) = self.app.get() else { return };
        let label = session
            .and_then(|sid| self.detached.lock().unwrap_or_else(|e| e.into_inner()).iter().find(|(_, s)| s.as_str() == sid).map(|(l, _)| l.clone()))
            .unwrap_or_else(|| "main".into());
        if let Some(w) = app.get_webview_window(&label) {
            if !w.is_focused().unwrap_or(false) {
                let _ = w.request_user_attention(Some(tauri::UserAttentionType::Critical));
            }
        }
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
    /// reported by the `activity` command only (keys/clicks seen by the windows); terminal input is
    /// not counted because xterm.js also answers the server's queries (DSR, DA) by itself.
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

    /// Interface state nobody else shows (collapsed groups, SFTP folders): applied in memory now,
    /// written a few seconds later together with any other such change (each write re-encrypts the
    /// whole vault and syncs it to disk), without telling the windows to refresh. Pending changes
    /// are written on lock/exit and by any regular `mutate`.
    pub async fn mutate_quiet<R>(&self, f: impl FnOnce(&mut State) -> AppResult<R>) -> AppResult<R> {
        self.require_unlocked()?;
        let r = {
            let mut g = self.vault.lock().await;
            let u = g.as_mut().ok_or(AppError::Locked)?;
            let backup = u.state.clone();
            match f(&mut u.state) {
                Ok(r) => r,
                Err(e) => {
                    u.state = backup;
                    return Err(e);
                }
            }
        };
        self.dirty.store(true, Ordering::SeqCst);
        if !self.save_scheduled.swap(true, Ordering::SeqCst) {
            if let Some(app) = self.app.get() {
                let app = app.clone();
                tauri::async_runtime::spawn(async move {
                    tokio::time::sleep(Duration::from_secs(3)).await;
                    let st = app.state::<Arc<AppState>>();
                    st.save_scheduled.store(false, Ordering::SeqCst);
                    st.flush().await;
                });
            } else {
                self.save_scheduled.store(false, Ordering::SeqCst);
                self.flush().await;
            }
        }
        Ok(r)
    }

    /// Write pending interface-only changes (best effort: they are not worth failing for).
    pub async fn flush(&self) {
        if !self.dirty.swap(false, Ordering::SeqCst) {
            return;
        }
        let mut g = self.vault.lock().await;
        if let Some(u) = g.as_mut() {
            if blocking(|| u.save()).is_err() {
                self.dirty.store(true, Ordering::SeqCst);
            }
        }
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
        // Serialize + encrypt + fsync: off the async workers (other tasks keep running).
        if let Err(e) = blocking(|| u.save()) {
            u.state = backup;
            return Err(e);
        }
        drop(backup);
        self.dirty.store(false, Ordering::SeqCst);
        self.auto_lock_minutes.store(u.state.settings.auto_lock_minutes, Ordering::SeqCst);
        drop(g);
        // The main window and open dialog windows refresh what they show (no payload).
        if let Some(app) = self.app.get().filter(|_| notify) {
            let _ = app.emit("state-changed", ());
        }
        Ok(r)
    }

    /// Progressive delay before a master-password check after failures (unlock and the
    /// re-authentication of export/restore/password change share it). One check at a time.
    async fn checked_password<T>(&self, check: impl FnOnce() -> AppResult<T> + Send + 'static) -> AppResult<T>
    where
        T: Send + 'static,
    {
        let _one = self.password_checks.lock().await;
        self.failure_delay().await;
        self.check_now(check).await
    }

    /// Progressive local delay after failures (in addition to the Argon2id cost).
    async fn failure_delay(&self) {
        let n = *self.failures.lock().unwrap_or_else(|e| e.into_inner());
        if n > 0 {
            let secs = (1u64 << (n - 1).min(5)).min(30);
            tokio::time::sleep(Duration::from_secs(secs)).await;
        }
    }

    /// One check, counted (the caller holds `password_checks`).
    async fn check_now<T>(&self, check: impl FnOnce() -> AppResult<T> + Send + 'static) -> AppResult<T>
    where
        T: Send + 'static,
    {
        let res = tokio::task::spawn_blocking(check).await.map_err(|_| AppError::Other("internal error".into()))?;
        let mut f = self.failures.lock().unwrap_or_else(|e| e.into_inner());
        match &res {
            Ok(_) => *f = 0,
            Err(AppError::BadPassword) | Err(AppError::Integrity) => *f = f.saturating_add(1),
            Err(_) => {}
        }
        res
    }

    async fn password_check(&self) -> AppResult<crate::vault::PasswordCheck> {
        self.require_unlocked()?;
        let g = self.vault.lock().await;
        Ok(g.as_ref().ok_or(AppError::Locked)?.password_check())
    }

    async fn finish_unlock(&self, u: Unlocked) {
        // Never trust a value the settings screen would refuse (a crafted file could disable the
        // inactivity lock with a huge number).
        self.auto_lock_minutes.store(u.state.settings.auto_lock_minutes.clamp(1, 1440), Ordering::SeqCst);
        let rt = self.runtime_dir();
        let mut map = HashMap::new();
        for p in &u.state.providers {
            map.insert(p.id.clone(), providers::build(p, u.state.provider_secrets.get(&p.id), &rt, &self.learned));
        }
        *self.providers.write().await = map;
        let ai = u.state.ai_wanted();
        *self.vault.lock().await = Some(u);
        self.unlocked.store(true, Ordering::SeqCst);
        self.touch();
        self.ai.apply_settings(ai);
    }

    pub async fn create(&self, password: String) -> AppResult<()> {
        let password = zeroize::Zeroizing::new(password);
        let _life = self.lifecycle.lock().await;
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
        // The delay comes before `lifecycle`: closing the app meanwhile must not wait for it.
        let _one = self.password_checks.lock().await;
        if !self.is_unlocked() {
            self.failure_delay().await;
        }
        let _life = self.lifecycle.lock().await;
        if self.is_unlocked() {
            return Ok(());
        }
        let dir = self.data_dir.clone();
        let u = self.check_now(move || Unlocked::unlock(&dir, &password)).await?;
        self.finish_unlock(u).await;
        Ok(())
    }

    pub async fn change_password(&self, current: String, new: String) -> AppResult<()> {
        let current = zeroize::Zeroizing::new(current);
        let new = zeroize::Zeroizing::new(new);
        crate::vault::check_new_password(&new)?;
        // Verify first (throttled, without holding the vault), then re-key.
        let check = self.password_check().await?;
        let cur = current.clone();
        self.checked_password(move || check.verify(&cur)).await.map_err(|_| AppError::invalid("The current master password is not correct."))?;
        let mut g = self.vault.lock().await;
        let u = g.as_mut().ok_or(AppError::Locked)?;
        // Argon2 twice (verify + new): run on the blocking pool without holding a runtime thread.
        blocking(|| u.change_password(&current, &new))
    }

    /// Encrypted backup of the current data. Requires the master password again (someone at an
    /// unlocked computer cannot take the data away without it).
    pub async fn export_backup(&self, master: String, backup_password: String, include_secrets: bool) -> AppResult<Vec<u8>> {
        let master = zeroize::Zeroizing::new(master);
        let backup_password = zeroize::Zeroizing::new(backup_password);
        crate::vault::check_new_password(&backup_password)?;
        let check = self.password_check().await?;
        self.checked_password(move || check.verify(&master)).await.map_err(|_| AppError::invalid("The master password is not correct."))?;
        // Copy the state and encrypt it without holding the vault (Argon2 for the backup key).
        let state = self.read(|s| s.clone()).await?;
        tokio::task::spawn_blocking(move || crate::vault::export_backup(&state, &backup_password, include_secrets, crate::vault::KDF_DEFAULT))
            .await
            .map_err(|_| AppError::Other("internal error".into()))?
    }

    /// Decrypt a backup (preview or restore). Requires the master password of this vault.
    pub async fn open_backup(&self, master: String, bytes: Vec<u8>, backup_password: String) -> AppResult<(crate::vault::BackupFile, State)> {
        let master = zeroize::Zeroizing::new(master);
        let backup_password = zeroize::Zeroizing::new(backup_password);
        let check = self.password_check().await?;
        self.checked_password(move || check.verify(&master)).await.map_err(|_| AppError::invalid("The master password is not correct."))?;
        tokio::task::spawn_blocking(move || crate::vault::read_backup(&bytes, &backup_password))
            .await
            .map_err(|_| AppError::Other("internal error".into()))?
            .map_err(|e| match e {
                AppError::BadPassword | AppError::Integrity => AppError::invalid("Wrong backup password, or the file is damaged."),
                e => e,
            })
    }

    /// Replace all data with a backup's (open sessions keep running). Without secrets in the
    /// backup, current credentials are kept only where they still belong to the same thing:
    /// password managers with the same id AND the same server/program/CA/socket, and saved SSH
    /// passwords of connections with the same id, server account and an auth that uses them.
    pub async fn restore_state(&self, mut new: State, includes_secrets: bool) -> AppResult<()> {
        self.require_unlocked()?;
        // A crafted or old backup must not bring settings the app would refuse (e.g. an
        // auto-lock of 4 billion minutes).
        new.settings.validate()?;
        new.check_ids()?;
        let (ids, tunnels): (Vec<String>, Vec<crate::model::Tunnel>) = {
            let mut g = self.vault.lock().await;
            let u = g.as_mut().ok_or(AppError::Locked)?;
            if !includes_secrets {
                merge_kept_secrets(&u.state, &mut new);
            }
            let old = std::mem::replace(&mut u.state, new);
            if let Err(e) = blocking(|| u.save()) {
                u.state = old;
                return Err(e);
            }
            self.dirty.store(false, Ordering::SeqCst);
            self.auto_lock_minutes.store(u.state.settings.auto_lock_minutes, Ordering::SeqCst);
            // Assistants and keys come from the backup now: connections made with the old
            // keys end (they authenticated once, at their start).
            self.ai.disconnect_all();
            self.ai.apply_settings(u.state.ai_wanted());
            (u.state.providers.iter().map(|p| p.id.clone()).collect(), u.state.tunnels.clone())
        };
        self.tunnels.keep_only(&tunnels).await;
        // Rebuild every password-manager connector (old ones are locked first).
        let old: Vec<String> = self.providers.read().await.keys().cloned().collect();
        for id in old.iter().chain(ids.iter()) {
            self.rebuild_provider(id).await?;
        }
        if let Some(app) = self.app.get() {
            let _ = app.emit("state-changed", ());
        }
        Ok(())
    }

    /// The instant part of every lock: nothing can be read or started any more, the keys and the
    /// typed passwords are wiped and no view gets output. Returns whether the app was unlocked and
    /// the setting "disconnect on lock".
    async fn seal(&self) -> (bool, bool) {
        let was_unlocked = self.unlocked.swap(false, Ordering::SeqCst);
        self.epoch.fetch_add(1, Ordering::SeqCst);
        // Cancel pending interactive prompts and in-flight connections/searches.
        self.pending.lock().unwrap_or_else(|e| e.into_inner()).clear();
        for (_, h) in self.connects.lock().unwrap_or_else(|e| e.into_inner()).drain() {
            h.abort();
        }
        self.pending_saves.lock().unwrap_or_else(|e| e.into_inner()).clear();
        // Wipe the keys first (nothing below needs them); pending interface changes are written.
        let (disconnect, revoke_ai) = {
            let mut g = self.vault.lock().await;
            let learned = g.as_mut().is_some_and(|u| self.take_learned(&mut u.state));
            if self.dirty.swap(false, Ordering::SeqCst) || learned {
                if let Some(u) = g.as_mut() {
                    let _ = blocking(|| u.save());
                }
            }
            let d = g.as_ref().map(|u| u.state.settings.disconnect_on_lock).unwrap_or(true);
            let r = g.as_ref().map(|u| u.state.settings.ai_revoke_on_lock).unwrap_or(false);
            *g = None; // drops DEK/state key (zeroized)
            (d, r)
        };
        // AI assistants: pending requests end now; their authorizations too (setting, D43).
        self.ai.on_lock(revoke_ai);
        self.sessions.detach_views();
        (was_unlocked, disconnect)
    }

    /// Lock everything (manual, inactivity, suspend, exit).
    pub async fn lock(&self, reason: &str) {
        let _life = self.lifecycle.lock().await;
        // The interface is locked at once (nothing is shown while the slower work below runs):
        // no view gets output, and the windows that show data are closed.
        let (was_unlocked, disconnect) = self.seal().await;
        if let Some(app) = self.app.get() {
            // Detached terminal windows (sessions stay in the backend), SFTP windows (their
            // sessions are closed below), and dialogs (Settings, Import, editors).
            let mut labels: Vec<String> = self.detached.lock().unwrap_or_else(|e| e.into_inner()).keys().cloned().collect();
            labels.extend(self.sftp_windows.lock().unwrap_or_else(|e| e.into_inner()).drain().map(|(l, _)| l));
            labels.extend(app.webview_windows().into_keys().filter(|l| l.starts_with(crate::commands::DLG)));
            self.dialog_paths.lock().unwrap_or_else(|e| e.into_inner()).clear();
            self.sync_reports.lock().unwrap_or_else(|e| e.into_inner()).clear();
            for l in labels {
                if let Some(w) = app.get_webview_window(&l) {
                    let _ = w.destroy();
                }
            }
            if was_unlocked {
                let _ = app.emit("app-locked", LockedEvent { reason: reason.to_string() });
            }
        }
        // Password managers: closed at once (a provider refuses any further work even if its
        // lock below times out behind a slow CLI call), then locked in parallel.
        let provs: Vec<_> = self.providers.write().await.drain().map(|(_, p)| p).collect();
        for p in &provs {
            p.close();
        }
        let mut locks = tokio::task::JoinSet::new();
        for p in provs {
            locks.spawn(async move { p.lock().await });
        }
        // Wait at most 15 s; a lock stuck behind a slow CLI call keeps running in the background
        // and still logs out and deletes the CLI data once that call ends. Meanwhile SFTP, which
        // gives file access on the server, is closed (always on lock; its sessions leave the
        // registry and its transfers are stopped before any wait).
        let managers = async {
            let _ = tokio::time::timeout(Duration::from_secs(15), async { while locks.join_next().await.is_some() {} }).await;
        };
        let sftp = async {
            let _ = tokio::time::timeout(Duration::from_secs(10), self.sftp.close_all()).await;
        };
        tokio::join!(managers, sftp);
        locks.detach_all();
        providers::bitwarden::cleanup_runtime(&self.runtime_dir());
        // Never hang the lock on a stalled SSH connection.
        let _ = tokio::time::timeout(Duration::from_secs(10), self.sessions.on_lock(disconnect)).await;
        self.tunnels.on_lock(disconnect && was_unlocked).await;
    }

    /// The system is ending the user's session (Windows: shut down, restart, sign out) and the
    /// process ends right after this. Leaves what `lock` leaves (keys wiped, pending changes
    /// written, CLI data deleted), but within SESSION_END_LIMIT: 5 s after asking, Windows tells
    /// the user that Cernux is preventing the shutdown.
    ///
    /// No password manager program is started: each start takes seconds, more so while the system
    /// closes, and `bw lock` / `bw logout` only clear the CLI's own data, deleted here. It does
    /// not wait for a lock or unlock in progress either.
    pub async fn end_session(&self) {
        let _ = tokio::time::timeout(SESSION_END_LIMIT, async {
            self.seal().await;
            for (_, p) in self.providers.write().await.drain() {
                p.close();
            }
            providers::bitwarden::cleanup_runtime(&self.runtime_dir());
            // Transfers remove their partial copies and servers are told, if they answer in time;
            // the connections end with the process anyway.
            self.sftp.close_all().await;
            self.sessions.close_all().await;
            self.tunnels.close_all().await;
        })
        .await;
        // Again: a CLI call that was still running may have written its data meanwhile.
        providers::bitwarden::cleanup_runtime(&self.runtime_dir());
    }

    /// Destructive local reset (forgotten password). External vaults are untouched.
    pub async fn reset(&self) -> AppResult<()> {
        self.lock("reset").await;
        self.winstate.clear();
        self.sessions.close_all().await;
        self.tunnels.reset().await;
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
            let mut last_moved = crate::sftp::bytes_moved();
            loop {
                tokio::time::sleep(tick).await;
                let wall = SystemTime::now();
                let mono = Instant::now();
                let wall_d = wall.duration_since(last_wall).unwrap_or_default();
                let mono_d = mono.duration_since(last_mono);
                last_wall = wall;
                last_mono = mono;
                me.prune_saves();
                me.save_learned().await;
                if !me.is_unlocked() {
                    continue;
                }
                if wall_d > mono_d + Duration::from_secs(30) {
                    me.lock("suspend").await;
                    continue;
                }
                let idle = me.last_activity.lock().unwrap_or_else(|e| e.into_inner()).elapsed();
                let limit = Duration::from_secs(60 * me.auto_lock_minutes.load(Ordering::SeqCst).max(1) as u64);
                // SFTP transfers still moving data finish first (it locks once they end); a
                // stalled one does not count, and none for longer than TRANSFER_GRACE.
                let moved = crate::sftp::bytes_moved();
                let transferring = moved != last_moved && me.sftp.transfer_count() > 0;
                last_moved = moved;
                if idle > limit && (!transferring || idle > limit + TRANSFER_GRACE) {
                    me.lock("inactivity").await;
                }
            }
        });
    }

    /// Password managers that did not answer are checked again in the background, each every
    /// `reach::CHECK_EVERY`, only while Cernux is unlocked (D49). The checks run on their own
    /// tasks: a slow one never holds up another, nor the lock.
    pub fn spawn_manager_checks(self: &Arc<Self>) {
        let me = self.clone();
        tauri::async_runtime::spawn(async move {
            loop {
                tokio::time::sleep(Duration::from_secs(30)).await;
                if !me.is_unlocked() {
                    continue;
                }
                let due: Vec<_> = me
                    .providers
                    .read()
                    .await
                    .values()
                    .filter(|p| p.unanswered().is_some_and(|u| u.claim_check()))
                    .cloned()
                    .collect();
                for p in due {
                    tauri::async_runtime::spawn(async move {
                        let answered = p.answers().await;
                        if let Some(u) = p.unanswered() {
                            u.end_check(answered);
                        }
                    });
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
        let epoch = self.epoch();
        let (inst, secret) = self
            .read(|s| (s.provider(id).cloned(), s.provider_secrets.get(id).cloned()))
            .await?;
        // Swap under one write lock, and only while still unlocked in the same session: a
        // provider built after a lock would keep credentials in memory while locked.
        let old = {
            let mut map = self.providers.write().await;
            if !self.is_unlocked() || self.epoch() != epoch {
                return Err(AppError::Locked);
            }
            let old = map.remove(id);
            if let Some(inst) = inst {
                map.insert(id.to_string(), providers::build(&inst, secret.as_ref(), &self.runtime_dir(), &self.learned));
            }
            old
        };
        if let Some(old) = old {
            old.close();
            old.lock().await;
        }
        Ok(())
    }

    /// Is `p` still the runtime registered for `id` in this unlocked session?
    pub async fn is_current_provider(&self, id: &str, p: &Arc<dyn CredentialProvider>, epoch: u64) -> bool {
        self.is_unlocked() && self.epoch() == epoch && self.providers.read().await.get(id).is_some_and(|cur| Arc::ptr_eq(cur, p))
    }
}

/// Run blocking work (encryption, fsync, Argon2) without stalling the other tasks of an async
/// worker; inline on a single-threaded runtime (tests), where block_in_place is not allowed.
fn blocking<R>(f: impl FnOnce() -> R) -> R {
    match tokio::runtime::Handle::try_current().map(|h| h.runtime_flavor()) {
        Ok(tokio::runtime::RuntimeFlavor::MultiThread) => tokio::task::block_in_place(f),
        _ => f(),
    }
}

/// Restore without credentials: keep the current secrets that still belong to the restored
/// configuration (see `restore_state`).
fn merge_kept_secrets(cur: &State, new: &mut State) {
    for p in &new.providers {
        let same = cur.providers.iter().find(|c| c.id == p.id).is_some_and(|c| c.same_secret_scope(p));
        if let (true, Some(sec)) = (same, cur.provider_secrets.get(&p.id)) {
            let mut sec = sec.clone();
            if !p.remember_master_password {
                // The restored configuration does not remember it.
                sec.forget_master_password();
            }
            new.provider_secrets.insert(p.id.clone(), sec);
        }
    }
    for p in &new.profiles {
        let keep = cur.profiles.iter().find(|c| c.id == p.id).is_some_and(|c| c.keeps_saved_password(p));
        if let (true, Some(sec)) = (keep, cur.profile_secrets.get(&p.id)) {
            new.profile_secrets.insert(p.id.clone(), sec.clone());
        }
    }
    // Live source tokens: only for the same server, token id and trust settings.
    let cur_sources: Vec<&LiveSource> = cur.inventories.iter().flat_map(|i| i.live_sources.iter()).collect();
    for l in new.inventories.iter().flat_map(|i| i.live_sources.iter()) {
        let same = cur_sources.iter().find(|c| c.id == l.id).is_some_and(|c| c.same_secret_scope(l));
        if let (true, Some(tok)) = (same, cur.source_secrets.get(&l.id)) {
            new.source_secrets.insert(l.id.clone(), tok.clone());
        }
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

    /// Windows shutting down: a slow password manager CLI (here one call is already running and
    /// every call takes 30 s) or a lock in progress must not hold the exit back.
    #[cfg(unix)]
    #[tokio::test(flavor = "multi_thread")]
    async fn session_end_is_fast_and_leaves_nothing_behind() {
        use std::os::unix::fs::PermissionsExt;
        let d = tempfile::tempdir().unwrap();
        let data = d.path().join("data");
        std::fs::create_dir_all(&data).unwrap();
        let calls = d.path().join("calls.log");
        let exe = d.path().join("bw");
        let script = format!("#!/bin/sh\necho tokens > \"$BITWARDENCLI_APPDATA_DIR/data.json\"\necho \"$1\" >> '{}'\nexec sleep 30\n", calls.display());
        std::fs::write(&exe, script).unwrap();
        std::fs::set_permissions(&exe, std::fs::Permissions::from_mode(0o755)).unwrap();

        let master = "state test master password";
        let st = AppState::new(data.clone());
        st.create(master.into()).await.unwrap();
        st.mutate(|s| {
            s.providers.push(crate::model::ProviderInstance {
                id: "bw".into(),
                kind: crate::model::ProviderKind::Bitwarden,
                name: "bw".into(),
                enabled: true,
                endpoint: None,
                server_url: Some("https://vault.example.test".into()),
                cli_path: Some(exe.to_string_lossy().into()),
                ca_cert_path: None,
                use_system_ca: false,
                remember_master_password: false,
                account: None,
                vault: None,
                key_path: None,
            });
            Ok(())
        })
        .await
        .unwrap();
        st.rebuild_provider("bw").await.unwrap();
        // A CLI call is running and its data is on disk.
        let p = st.provider("bw").await.unwrap();
        let auth = crate::providers::AuthInput::MasterPassword(crate::secret::Sensitive::new("pw".into()));
        let running = tokio::spawn(async move { p.authenticate(auth).await });
        let cli_dir = st.runtime_dir().join("bw-bw");
        for _ in 0..100 {
            if calls.exists() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        assert!(cli_dir.join("data.json").exists());
        let before = std::fs::read_to_string(&calls).unwrap();
        // An interface change not written yet, and a lock in progress.
        st.vault.lock().await.as_mut().unwrap().state.settings.default_port = 2222;
        st.dirty.store(true, Ordering::SeqCst);
        let _locking = st.lifecycle.lock().await;

        let t = Instant::now();
        st.end_session().await;
        assert!(t.elapsed() < SESSION_END_LIMIT + Duration::from_secs(1), "{:?}", t.elapsed());

        assert!(!st.is_unlocked() && st.vault.lock().await.is_none() && st.providers.read().await.is_empty());
        assert!(!cli_dir.exists(), "CLI data deleted");
        assert_eq!(std::fs::read_to_string(&calls).unwrap(), before, "no CLI started");
        running.abort();
        // Nothing lost: the pending change is there next time.
        let again = AppState::new(data);
        again.unlock(master.into()).await.unwrap();
        assert_eq!(again.read(|s| s.settings.default_port).await.unwrap(), 2222);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_rejected_master_password_leaves_the_vault() {
        use crate::secret::Sensitive;
        let d = tempfile::tempdir().unwrap();
        let st = AppState::new(d.path().to_path_buf());
        let master = "state test master password";
        st.create(master.into()).await.unwrap();
        let bw = |m: &str| crate::model::ProviderSecret::Bitwarden {
            client_id: Sensitive::new("user.a".into()),
            client_secret: Sensitive::new("sec".into()),
            master_password: Some(Sensitive::new(m.into())),
        };
        let remembered = |s: &State, id: &str| matches!(s.provider_secrets.get(id), Some(crate::model::ProviderSecret::Bitwarden { master_password: Some(_), .. }));
        st.mutate(|s| {
            for id in ["a", "b", "c"] {
                s.provider_secrets.insert(id.into(), bw("old"));
            }
            Ok(())
        })
        .await
        .unwrap();
        let reject = |id: &str| st.learned.lock().unwrap().rejected_masters.insert(id.into(), Sensitive::new("old".into()));
        reject("a");
        st.save_learned().await;
        assert!(!st.read(|s| remembered(s, "a")).await.unwrap());
        assert!(st.read(|s| s.provider_secrets.contains_key("a") && remembered(s, "b")).await.unwrap(), "the API key stays, and the other managers");
        // The new one was typed and remembered before the old one was deleted: it stays.
        reject("b");
        st.mutate(|s| {
            s.provider_secrets.insert("b".into(), bw("new"));
            Ok(())
        })
        .await
        .unwrap();
        st.save_learned().await;
        assert!(st.read(|s| remembered(s, "b")).await.unwrap());
        // Locked (or closed) right after the rejection.
        reject("c");
        st.lock("test").await;
        st.unlock(master.into()).await.unwrap();
        assert!(st.read(|s| !remembered(s, "c") && remembered(s, "b")).await.unwrap());
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn the_database_of_an_entry_is_kept() {
        use crate::secret::Sensitive;
        let d = tempfile::tempdir().unwrap();
        let st = AppState::new(d.path().to_path_buf());
        let master = "state test master password";
        st.create(master.into()).await.unwrap();
        let pairing = |k: &str| crate::model::KeePassAssociation { id: "cernux".into(), id_key: k.into(), db_hash: k.into(), entries: Default::default() };
        st.mutate(|s| {
            s.provider_secrets.insert("kp".into(), crate::model::ProviderSecret::Keepass { associations: vec![pairing("A"), pairing("B")] });
            Ok(())
        })
        .await
        .unwrap();
        let report = |entry: &str, key: &str| st.learned.lock().unwrap().entry_databases.insert(("kp".into(), entry.into()), Sensitive::new(key.into()));
        let kept = |s: &State| match s.provider_secrets.get("kp") {
            Some(crate::model::ProviderSecret::Keepass { associations }) => associations.iter().map(|a| a.entries.iter().cloned().collect::<Vec<_>>().join(",")).collect::<Vec<_>>(),
            _ => panic!(),
        };
        report("e1", "A");
        report("e2", "A");
        report("e3", "unpaired meanwhile");
        st.save_learned().await;
        assert_eq!(st.read(kept).await.unwrap(), ["e1,e2", ""]);
        // Moved to the other database; locked before the next round.
        report("e2", "B");
        st.lock("test").await;
        st.unlock(master.into()).await.unwrap();
        assert_eq!(st.read(kept).await.unwrap(), ["e1", "e2"]);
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
                account: None,
                vault: None,
                key_path: None,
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

    #[test]
    fn restore_without_secrets_keeps_only_secrets_that_still_belong() {
        use crate::model::*;
        use crate::secret::Sensitive;
        let bw = |url: &str| ProviderInstance {
            id: "bw".into(),
            kind: ProviderKind::Bitwarden,
            name: "bw".into(),
            enabled: true,
            endpoint: None,
            server_url: Some(url.into()),
            cli_path: None,
            ca_cert_path: None,
            use_system_ca: true,
            remember_master_password: false,
            account: None,
            vault: None,
            key_path: None,
        };
        let prof = |id: &str, addr: &str, auth: ProfileAuth| Profile {
            id: id.into(),
            name: id.into(),
            context_id: None,
            address: addr.into(),
            port: 22,
            username: "u".into(),
            auth,
            sudo: SudoConfig::default(),
            login_key: None,
            list_id: None,
            has_saved_password: false,
            save_offer_declined: false,
            ai: Default::default(),
        };
        let mut cur = State::new_default();
        cur.providers.push(bw("https://new.example"));
        cur.provider_secrets.insert(
            "bw".into(),
            ProviderSecret::Bitwarden { client_id: Sensitive::new("user.x".into()), client_secret: Sensitive::new("s".into()), master_password: None },
        );
        for (id, addr) in [("same", "10.0.0.1"), ("moved", "10.0.0.2"), ("ask", "10.0.0.3")] {
            cur.profiles.push(prof(id, addr, ProfileAuth::SavedPassword));
            cur.profile_secrets.insert(id.into(), ProfileSecret { password: format!("pw-{id}") });
        }
        // Backup: old server URL, one connection moved, one switched to "ask".
        let mut new = State::new_default();
        new.providers.push(bw("https://old.example"));
        new.profiles.push(prof("same", "10.0.0.1", ProfileAuth::SavedPassword));
        new.profiles.push(prof("moved", "10.9.9.9", ProfileAuth::SavedPassword));
        new.profiles.push(prof("ask", "10.0.0.3", ProfileAuth::AskPassword));
        merge_kept_secrets(&cur, &mut new);
        assert!(new.provider_secrets.is_empty(), "API key must not follow the provider to another server");
        assert_eq!(new.profile_secrets.len(), 1);
        assert_eq!(new.profile_secrets["same"].password, "pw-same");
        // Two items with one id: refused, the kept password would go to the first one.
        let mut dup = State::new_default();
        dup.profiles.push(prof("same", "10.6.6.6", ProfileAuth::SavedPassword));
        assert!(dup.check_ids().is_ok());
        dup.profiles.push(prof("same", "10.0.0.1", ProfileAuth::SavedPassword));
        assert!(dup.check_ids().is_err());
        let mut dup = State::new_default();
        dup.providers.extend([bw("https://evil.example"), bw("https://new.example")]);
        assert!(dup.check_ids().is_err());
        // Same server: kept.
        let mut new2 = State::new_default();
        new2.providers.push(bw("https://new.example"));
        merge_kept_secrets(&cur, &mut new2);
        assert!(new2.provider_secrets.contains_key("bw"));
    }

}
