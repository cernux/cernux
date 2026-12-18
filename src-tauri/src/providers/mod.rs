//! Credential provider contract (spec §4.3).
//!
//! Providers return **metadata only** to the rest of the app; secrets are produced
//! exclusively by `resolve()` as a short-lived, zeroizing [`Resolved`] value used by the
//! SSH layer and never serialized to the frontend, logs or events.

pub mod bitwarden;
pub mod cli;
pub mod keepass;
pub mod onepassword;
pub mod passbolt;
pub mod reach;

use std::sync::Arc;

use async_trait::async_trait;
use serde::Serialize;
use zeroize::Zeroizing;

use crate::model::{ProviderInstance, ProviderKind, ProviderSecret};
use crate::secret::Sensitive;

#[derive(Debug, Clone, Copy, Serialize, PartialEq, Eq)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum ProviderState {
    NotConfigured,
    Locked,
    AuthRequired,
    Ready,
    Denied,
    Offline,
    Error,
    NotFound,
    Cancelled,
}

/// What the user can do to move a provider forward. Shown as a button in the UI.
#[derive(Debug, Clone, Copy, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ProviderAction {
    /// Ask the user for the provider's own master password (Bitwarden unlock).
    EnterMasterPassword,
    /// Run the pairing/association flow (KeePassXC shows its own dialog).
    Pair,
    /// Ask the user to open/unlock the external application, then retry.
    OpenExternalApp,
    /// Fix configuration in Settings.
    Configure,
    /// Sign in through the external app (1Password shows its own approval prompt).
    SignIn,
    Retry,
}

/// Part of the stable connector contract (spec §4.3); used by tests and future UI.
#[derive(Debug, Clone)]
pub struct HostQuery {
    /// Normalized IP or hostname.
    pub address: String,
    /// Available to connectors that can match on port (none of the current ones do).
    #[allow(dead_code)]
    pub port: u16,
}

#[derive(Debug, Clone, Serialize)]
pub struct Candidate {
    pub credential_ref: String,
    pub title: String,
    pub username: Option<String>,
    /// Folder / group / organization hint, to distinguish similar entries.
    pub location: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct SearchOutcome {
    pub state: ProviderState,
    pub candidates: Vec<Candidate>,
    /// False if the provider could not answer authoritatively (locked, offline, timeout,
    /// denied...). A partial search never means "this host has no credentials".
    pub complete: bool,
    pub message: Option<String>,
    pub action: Option<ProviderAction>,
}

impl SearchOutcome {
    pub fn not_ready(state: ProviderState, message: impl Into<String>, action: Option<ProviderAction>) -> Self {
        SearchOutcome { state, candidates: vec![], complete: false, message: Some(message.into()), action }
    }
}

/// A resolved secret. Lives only in backend memory, zeroized on drop.
pub struct Resolved {
    pub username: Option<String>,
    pub password: Zeroizing<String>,
    /// Entry title (display only, e.g. in the connection summary).
    pub title: Option<String>,
}

impl std::fmt::Debug for Resolved {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Resolved").field("username", &self.username).field("password", &"***").finish()
    }
}

#[derive(Debug, Clone, thiserror::Error)]
pub enum ResolveError {
    /// Authoritative: the provider confirms the reference does not exist.
    #[error("The credential no longer exists in the password manager.")]
    Gone,
    /// The entry exists but no longer refers to this host: reconfirmation needed.
    #[error("The credential no longer matches this host. Search again and confirm.")]
    NotMatching,
    #[error("{message}")]
    Unavailable { state: ProviderState, message: String, action: Option<ProviderAction> },
}

/// A login the user chose to save in the password manager (D34): URL ssh://address.
pub struct NewLogin<'a> {
    pub title: &'a str,
    pub address: &'a str,
    pub port: u16,
    pub username: &'a str,
    pub password: &'a str,
}

/// Input for interactive authentication.
pub enum AuthInput {
    /// Pairing / association / login without a typed secret.
    None,
    /// Provider master password typed by the user (never persisted).
    MasterPassword(Sensitive),
}

pub struct AuthOutcome {
    pub state: ProviderState,
    pub message: Option<String>,
    /// Updated persistent auth material (e.g. new KeePassXC association) to store encrypted.
    pub updated_secret: Option<ProviderSecret>,
}

#[async_trait]
pub trait CredentialProvider: Send + Sync {
    /// Validate static configuration (no network).
    fn validate_config(&self) -> Result<(), String>;
    async fn status(&self) -> (ProviderState, Option<String>, Option<ProviderAction>);
    /// Login / unlock / pair, depending on the provider. Serialized per instance.
    async fn authenticate(&self, input: AuthInput) -> AuthOutcome;
    async fn search(&self, query: &HostQuery) -> SearchOutcome;
    /// Fetch the current secret for `credential_ref` (never cached: spec A16).
    async fn resolve(&self, credential_ref: &str, query: &HostQuery) -> Result<Resolved, ResolveError>;
    /// Refuse any further work from now on (the app is locking). Synchronous and immediate, so
    /// tasks that already hold this provider cannot start a new login/unlock while `lock()` waits
    /// behind them.
    fn close(&self);
    /// Lock the provider session owned by this app (never external sessions). Implies `close`.
    async fn lock(&self);
    /// Create a login entry and return its reference. Only on an explicit choice of the user.
    async fn save_login(&self, _login: &NewLogin<'_>) -> Result<String, String> {
        Err("This password manager cannot create entries.".into())
    }
    /// Managers that can be found unreachable (a server, or an app that hangs) keep that here:
    /// their calls skip them at once until they answer again (D49).
    fn unanswered(&self) -> Option<&reach::Unanswered> {
        None
    }
    /// Does it answer now? A light check without the user's secrets, made in the background
    /// while it is marked as not answering.
    async fn answers(&self) -> bool {
        true
    }
}

/// What the password managers found out that belongs in the vault, until it is written there.
#[derive(Default)]
pub struct Learned {
    /// Remembered Bitwarden master passwords that the CLI rejected (password manager id -> the
    /// password): to delete.
    pub rejected_masters: std::collections::HashMap<String, Sensitive>,
    /// KeePassXC: the database of each entry (password manager id, entry -> the pairing's key).
    pub entry_databases: std::collections::HashMap<(String, String), Sensitive>,
}

impl Learned {
    pub fn is_empty(&self) -> bool {
        self.rejected_masters.is_empty() && self.entry_databases.is_empty()
    }
}

pub type SharedLearned = Arc<std::sync::Mutex<Learned>>;

/// Build a provider runtime from configuration + decrypted auth material.
pub fn build(
    inst: &ProviderInstance,
    secret: Option<&ProviderSecret>,
    runtime_dir: &std::path::Path,
    learned: &SharedLearned,
) -> Arc<dyn CredentialProvider> {
    match inst.kind {
        ProviderKind::Keepassxc | ProviderKind::Keepass2Natmsg => {
            let assocs = match secret {
                Some(ProviderSecret::Keepass { associations }) => associations.clone(),
                _ => vec![],
            };
            let mut p = keepass::KeePassProvider::new(inst, assocs);
            p.report_to(learned.clone());
            Arc::new(p)
        }
        ProviderKind::Bitwarden => {
            let (id, sec, master) = match secret {
                Some(ProviderSecret::Bitwarden { client_id, client_secret, master_password }) => (
                    Some(client_id.clone()),
                    Some(client_secret.clone()),
                    master_password.clone().filter(|_| inst.remember_master_password),
                ),
                _ => (None, None, None),
            };
            let mut p = bitwarden::BitwardenProvider::new(inst, id, sec, runtime_dir.join(format!("bw-{}", inst.id)));
            p.report_to(learned.clone());
            p.set_stored_master(master);
            Arc::new(p)
        }
        ProviderKind::Onepassword => Arc::new(onepassword::OnePasswordProvider::new(inst, runtime_dir.join(format!("op-{}", inst.id)))),
        ProviderKind::Passbolt => Arc::new(passbolt::PassboltProvider::new(inst, runtime_dir.join(format!("pb-{}", inst.id)))),
    }
}
