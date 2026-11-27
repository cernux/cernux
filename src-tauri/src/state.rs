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
    last_activity: std::sync::Mutex<Instant>,
    failures: std::sync::Mutex<u32>,
    pub app: OnceLock<AppHandle>,
}

#[derive(serde::Serialize, Clone)]
pub struct LockedEvent {
    pub reason: String,
}

impl AppState {
    pub fn new(data_dir: PathBuf) -> Self {
        let unlocked = Arc::new(AtomicBool::new(false));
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
            last_activity: std::sync::Mutex::new(Instant::now()),
            failures: std::sync::Mutex::new(0),
            app: OnceLock::new(),
        }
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
        // SFTP gives file access on the server: always closed on lock.
        self.sftp.close_all().await;
        if let Some(app) = self.app.get() {
            // Close detached terminal windows (sessions stay in the backend) and SFTP windows.
            let mut labels: Vec<String> = self.detached.lock().unwrap_or_else(|e| e.into_inner()).keys().cloned().collect();
            labels.extend(self.sftp_windows.lock().unwrap_or_else(|e| e.into_inner()).drain().map(|(l, _)| l));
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
}
