//! Connection orchestrator (spec §4.1 tail, §6.2, §6.3).
//!
//! Order: TCP -> key exchange -> **host key verification** (TOFU with explicit user
//! confirmation; changed keys block) -> fetch the selected secret *now* from the provider
//! -> exactly one authentication attempt with the chosen method -> PTY shell -> optional
//! controlled sudo. Interactive questions go to the UI through a per-connection channel;
//! answers come back through `connect_respond`.

use std::sync::Arc;
use std::time::Duration;

use russh::client::{self, AuthResult, KeyboardInteractiveAuthResponse};
use russh::keys::{HashAlg, PrivateKeyWithHashAlg, PublicKey, PublicKeyOrCertificate};
use russh::{MethodKind, MethodSet};
use serde::{Deserialize, Serialize};
use tauri::ipc::Channel;
use tokio::sync::{mpsc, oneshot};
use zeroize::Zeroizing;

use super::sudo::{self, SudoStatus};
use super::{SudoSignal, SudoUi};
use crate::error::{AppError, AppResult};
use crate::model::{now_secs, validate_username, AssociationStatus, CredentialRef, KnownHostKey, LoginKey, SudoMethod, SudoSource};
use crate::providers::{HostQuery, ProviderAction, ProviderState, ResolveError};
use crate::state::AppState;

const PROMPT_TIMEOUT: Duration = Duration::from_secs(300);
const TCP_TIMEOUT: Duration = Duration::from_secs(20);
/// Longest the SSH greeting and key exchange may take, without the time the user takes to check
/// a host key: a server (or another program on that port) that accepts the connection and then
/// says nothing must not leave it "connecting" for ever.
const HANDSHAKE_LIMIT: Duration = Duration::from_secs(30);
/// Longest wait for the SSH agent's list of keys, and for a signature (it may ask the user, or
/// wait for a touch on a security key).
const AGENT_TIMEOUT: Duration = Duration::from_secs(15);
const AGENT_SIGN_TIMEOUT: Duration = Duration::from_secs(120);
const SUDO_TIMEOUT: Duration = Duration::from_secs(60);
/// Output quiet for this long is classified (sudo's prompt, a question, a root shell).
const SUDO_SETTLE: Duration = Duration::from_millis(300);
const SUDO_TICK: Duration = Duration::from_millis(100);
/// After the terminal is left to the user, a root shell is still recognised for this long
/// (sudo's own password timeout).
const SUDO_HANDOVER_WATCH: Duration = Duration::from_secs(300);
/// After the password was sent: time left to see the root shell (sudo checking it, PAM delays).
const SUDO_AFTER_SEND: Duration = Duration::from_secs(30);
const MAX_KEY_FILE: u64 = 64 * 1024;

#[derive(Debug, Clone, Deserialize, PartialEq, Eq)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Target {
    Host { host_id: String },
    Profile { profile_id: String },
}

#[derive(Debug, Clone, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum CredentialChoice {
    ProviderRef { provider_id: String, credential_ref: String },
    AskPassword,
    KeyFile {
        path: String,
        #[serde(default)]
        passphrase_ref: Option<CredentialRef>,
        /// Password-manager entry selected with the key: gives the username, is tried first
        /// as the key passphrase and is kept for sudo.
        #[serde(default)]
        entry: Option<CredentialRef>,
    },
    Agent {
        fingerprint: Option<String>,
        /// As for KeyFile: username, sudo, and the password asked after the key.
        #[serde(default)]
        entry: Option<CredentialRef>,
    },
    /// Password saved in Cernux for this manual connection (D34).
    SavedPassword,
}

#[derive(Debug, Clone, Deserialize)]
pub struct ConnectRequest {
    pub target: Target,
    /// For hosts: required. For profiles: overrides the profile's method if present.
    pub credential: Option<CredentialChoice>,
    pub username: Option<String>,
    /// `None` = no elevation (opt-in only).
    pub sudo: Option<SudoSource>,
    /// How to become root when `sudo` is set.
    #[serde(default)]
    pub sudo_method: SudoMethod,
    pub cols: u32,
    pub rows: u32,
    /// "shell" (default) or "sftp" (file transfer window, no terminal, no sudo).
    #[serde(default)]
    pub purpose: Purpose,
    /// "Replace key" after a changed-key warning: the saved key is replaced only if it is still
    /// `old` and the server presents exactly `new` (both shown in the warning); anything else
    /// is a changed key again, and the saved key stays.
    #[serde(default)]
    pub replace_key: Option<KeyReplace>,
    /// "Connect again" in a dropped tab: that ended session's output is shown first, and the new
    /// terminal goes on below it (D50). Only an ended session to the same host or connection.
    #[serde(default)]
    pub continues: Option<String>,
    /// Purpose "tunnel": the tunnel that gets the connection (D52).
    #[serde(default)]
    pub tunnel: Option<String>,
}

#[derive(Debug, Clone, Deserialize, PartialEq, Eq)]
pub struct KeyReplace {
    pub old: String,
    pub new: String,
}

#[derive(Debug, Clone, Copy, Deserialize, Default, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Purpose {
    #[default]
    Shell,
    Sftp,
    /// A tunnel's own connection: no terminal, no sudo (D52).
    Tunnel,
}

#[derive(Debug, Clone, Copy, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum InputKind {
    Username,
    Password,
    KeyPassphrase,
}

#[derive(Debug, Clone, Serialize)]
pub struct KiPrompt {
    pub prompt: String,
    pub echo: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct AgentIdentityView {
    pub fingerprint: String,
    pub algorithm: String,
    pub comment: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ConnectEvent {
    Stage { stage: String },
    HostKeyUnknown { request_id: String, host: String, port: u16, algorithm: String, fingerprint: String },
    /// `scope`: where the saved key belongs (to replace it, D30).
    HostKeyChanged { scope: String, host: String, port: u16, algorithm: String, expected_fingerprint: String, presented_fingerprint: String },
    InputRequired { request_id: String, kind: InputKind, label: String },
    KeyboardInteractive { request_id: String, name: String, instructions: String, prompts: Vec<KiPrompt>, can_use_credential: bool },
    ChooseAgentIdentity { request_id: String, identities: Vec<AgentIdentityView> },
    /// Key-only server and several keys available: choose once (remembered for the host).
    ChooseLoginKey { request_id: String, keys: Vec<String> },
    /// The password typed by the user worked: where to save it (sent before Connected / SftpReady).
    SaveOffer { token: String, title: String, providers: Vec<SaveTarget> },
    Connected { session_id: String, title: String, summary: super::ConnSummary },
    /// SFTP connection ready (purpose "sftp").
    SftpReady { sftp_id: String, title: String },
    /// The tunnel has its connection (purpose "tunnel").
    TunnelReady { tunnel_id: String },
    /// The manager of the chosen entry gives it after `action`, done in Cernux (its master
    /// password, signing in, pairing). Sent before `Failed`: the UI asks for that and connects
    /// with the same entry, instead of searching for others.
    ManagerNotReady { provider_id: String, state: ProviderState, message: String, action: ProviderAction },
    /// The server could not be reached (no connection, or no SSH server answering on it). Sent
    /// before `Failed`: the UI may wait until it answers and connect again (D50).
    Unreachable,
    /// `credential_status`: "gone" | "not_matching" lets the UI offer a new search.
    Failed { message: String, credential_status: Option<String> },
    Sudo { status: SudoStatus, message: String },
    /// The key passphrase was found in a password manager (remember the reference).
    PassphraseFromVault { provider_id: String, credential_ref: String },
    Done,
}

/// A password manager a typed password can be saved in.
#[derive(Debug, Clone, Serialize)]
pub struct SaveTarget {
    pub id: String,
    pub name: String,
}

#[derive(Debug, Deserialize)]
pub struct KiAnswer {
    pub value: String,
    #[serde(default)]
    pub use_credential: bool,
}

#[derive(Debug, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ConnectResponse {
    HostKey { accept: bool },
    Input { value: Option<String> },
    Keyboard { answers: Option<Vec<KiAnswer>> },
    AgentIdentity { index: Option<usize> },
    LoginKey { index: Option<usize> },
}

pub struct Ctx {
    pub app: Arc<AppState>,
    pub events: Channel<ConnectEvent>,
    pub epoch: u64,
    /// Nobody is there to answer (a tunnel started by itself): see `run_quiet`.
    pub quiet: Option<Quiet>,
}

/// What a connection made without the user found.
#[derive(Default)]
pub struct Quiet {
    /// The first thing it would have asked.
    asked: std::sync::Mutex<Option<String>>,
    unreachable: std::sync::atomic::AtomicBool,
    handle: std::sync::Mutex<Option<client::Handle<ClientHandler>>>,
}

/// Why a connection was not made without the user.
pub enum QuietFail {
    /// The server does not answer: worth trying again later.
    Unreachable(String),
    /// Anything else needs the user. Never tried again by itself: a refused password repeated
    /// would lock the account. True: its login does not work, another one has to be chosen.
    Other(String, bool),
}

/// Connect to a saved host or connection as a click would, with its remembered entry, but asking
/// nothing: the connection ends where a question would be. (Boxed: a tunnel's task starts these,
/// and a connection for a tunnel starts that task.)
pub fn run_quiet(app: Arc<AppState>, target: Target, epoch: u64) -> std::pin::Pin<Box<dyn std::future::Future<Output = Result<client::Handle<ClientHandler>, QuietFail>> + Send>> {
    Box::pin(async move {
        // A host's remembered entry (a manual connection has its own way of logging in).
        let credential = match &target {
            Target::Host { host_id } => app
                .read(|s| s.host(host_id).map(|h| h.preferred_reference.clone()))
                .await
                .and_then(|r| r)
                .map_err(|e| QuietFail::Other(e.to_string(), false))?
                .map(|r| CredentialChoice::ProviderRef { provider_id: r.provider_id, credential_ref: r.credential_ref }),
            Target::Profile { .. } => None,
        };
        let req = ConnectRequest {
            target,
            credential,
            username: None,
            sudo: None,
            sudo_method: SudoMethod::default(),
            cols: 80,
            rows: 24,
            purpose: Purpose::Tunnel,
            replace_key: None,
            continues: None,
            tunnel: None,
        };
        let ctx = Arc::new(Ctx { app, events: Channel::new(|_| Ok(())), epoch, quiet: Some(Quiet::default()) });
        let result = run_inner(&ctx, &req).await;
        let q = ctx.quiet.as_ref().expect("set above");
        let handle = q.handle.lock().unwrap_or_else(|e| e.into_inner()).take();
        match (result, handle) {
            (Ok(()), Some(h)) => Ok(h),
            (Ok(()), None) => Err(QuietFail::Other("The connection was not made.".into(), false)),
            (Err((m, status)), _) => {
                let asked = q.asked.lock().unwrap_or_else(|e| e.into_inner()).take();
                Err(match asked {
                    Some(a) => QuietFail::Other(a, false),
                    None if q.unreachable.load(std::sync::atomic::Ordering::SeqCst) => QuietFail::Unreachable(m),
                    None => QuietFail::Other(m, matches!(status.as_deref(), Some("rejected" | "gone" | "not_matching"))),
                })
            }
        }
    })
}

/// What a question is about, for a tunnel waiting for the user.
fn question(e: &ConnectEvent) -> String {
    match e {
        ConnectEvent::HostKeyUnknown { .. } => "First connection: the server's key has to be confirmed.".into(),
        ConnectEvent::InputRequired { label, .. } => label.clone(),
        ConnectEvent::KeyboardInteractive { .. } => "The server asks a question to log in.".into(),
        ConnectEvent::ChooseAgentIdentity { .. } | ConnectEvent::ChooseLoginKey { .. } => "Choose the SSH key to log in with.".into(),
        _ => "It needs an answer from you.".into(),
    }
}

impl Ctx {
    pub fn emit(&self, e: ConnectEvent) {
        if let (Some(q), ConnectEvent::Unreachable) = (&self.quiet, &e) {
            q.unreachable.store(true, std::sync::atomic::Ordering::SeqCst);
        }
        let _ = self.events.send(e);
    }

    fn alive(&self) -> AppResult<()> {
        if !self.app.is_unlocked() || self.app.epoch() != self.epoch {
            Err(AppError::Locked)
        } else {
            Ok(())
        }
    }

    async fn ask(&self, make: impl FnOnce(String) -> ConnectEvent) -> AppResult<ConnectResponse> {
        self.alive()?;
        if let Some(q) = &self.quiet {
            q.asked.lock().unwrap_or_else(|e| e.into_inner()).get_or_insert(question(&make(String::new())));
            return Err(AppError::Cancelled);
        }
        let id = uuid::Uuid::new_v4().to_string();
        let (tx, rx) = oneshot::channel();
        self.app.pending.lock().unwrap_or_else(|e| e.into_inner()).insert(id.clone(), tx);
        // Removed however this ends (also when the connection attempt is cancelled meanwhile).
        struct Pending<'a>(&'a AppState, &'a str);
        impl Drop for Pending<'_> {
            fn drop(&mut self) {
                self.0.pending.lock().unwrap_or_else(|e| e.into_inner()).remove(self.1);
            }
        }
        let _pending = Pending(&self.app, &id);
        self.emit(make(id.clone()));
        self.app.attention(None);
        let r = tokio::time::timeout(PROMPT_TIMEOUT, rx).await;
        match r {
            Ok(Ok(resp)) => {
                self.alive()?;
                Ok(resp)
            }
            _ => Err(AppError::Cancelled),
        }
    }

    async fn ask_input(&self, kind: InputKind, label: String) -> AppResult<Zeroizing<String>> {
        match self.ask(|id| ConnectEvent::InputRequired { request_id: id, kind, label }).await? {
            ConnectResponse::Input { value: Some(v) } => Ok(Zeroizing::new(v)),
            _ => Err(AppError::Cancelled),
        }
    }
}

#[derive(Debug, Clone)]
enum HostKeyOutcome {
    Pending,
    Trusted,
    Accepted(KnownHostKey),
    /// The changed key the user agreed to (exactly), replacing `old`.
    Replaced { key: KnownHostKey, old: String },
    Rejected,
    Changed { algorithm: String, expected: String, presented: String },
}

pub struct ClientHandler {
    ctx: Arc<Ctx>,
    scope: String,
    host: String,
    port: u16,
    known: Option<KnownHostKey>,
    replace: Option<KeyReplace>,
    outcome: Arc<std::sync::Mutex<HostKeyOutcome>>,
    /// The user is being asked about the key (does not count for HANDSHAKE_LIMIT).
    asking: Arc<std::sync::atomic::AtomicBool>,
}

impl ClientHandler {
    fn set(&self, o: HostKeyOutcome) {
        *self.outcome.lock().unwrap_or_else(|e| e.into_inner()) = o;
    }
}

impl client::Handler for ClientHandler {
    type Error = russh::Error;

    async fn check_server_key(&mut self, key: &PublicKeyOrCertificate) -> Result<bool, Self::Error> {
        // Host certificates are not trusted via a CA here: we pin the host's own key.
        let key: PublicKey = match key {
            PublicKeyOrCertificate::PublicKey { key, .. } => key.clone(),
            PublicKeyOrCertificate::Certificate(c) => PublicKey::from(c.public_key().clone()),
        };
        let fp = key.fingerprint(HashAlg::Sha256).to_string();
        let alg = key.algorithm().to_string();
        if let Some(k) = &self.known {
            if k.fingerprint == fp {
                self.set(HostKeyOutcome::Trusted);
                return Ok(true);
            }
            // "Replace key": exactly the key the warning showed, over exactly the saved one.
            if self.replace.as_ref().is_some_and(|r| r.old == k.fingerprint && r.new == fp) {
                self.set(HostKeyOutcome::Replaced {
                    old: k.fingerprint.clone(),
                    key: KnownHostKey {
                        scope: self.scope.clone(),
                        host: self.host.clone(),
                        port: self.port,
                        algorithm: alg,
                        fingerprint: fp,
                        public_key: key.to_openssh().unwrap_or_default(),
                        added_at: now_secs(),
                    },
                });
                return Ok(true);
            }
            // Unexpected change: block before any credential is sent (A22).
            self.set(HostKeyOutcome::Changed { algorithm: alg, expected: k.fingerprint.clone(), presented: fp });
            return Ok(false);
        }
        let (host, port) = (self.host.clone(), self.port);
        self.asking.store(true, std::sync::atomic::Ordering::SeqCst);
        let resp = self
            .ctx
            .ask(|id| ConnectEvent::HostKeyUnknown { request_id: id, host, port, algorithm: alg.clone(), fingerprint: fp.clone() })
            .await;
        self.asking.store(false, std::sync::atomic::Ordering::SeqCst);
        match resp {
            Ok(ConnectResponse::HostKey { accept: true }) => {
                let public_key = key.to_openssh().unwrap_or_default();
                self.set(HostKeyOutcome::Accepted(KnownHostKey {
                    scope: self.scope.clone(),
                    host: self.host.clone(),
                    port: self.port,
                    algorithm: alg,
                    fingerprint: fp,
                    public_key,
                    added_at: now_secs(),
                }));
                Ok(true)
            }
            _ => {
                self.set(HostKeyOutcome::Rejected);
                Ok(false)
            }
        }
    }
}

/// Host-key algorithms with the pinned key's type first (as OpenSSH does with known_hosts): a
/// server that later adds a newer key type keeps presenting the pinned one instead of looking
/// "changed" (which would teach users to delete pins).
fn host_key_preference(known: Option<&KnownHostKey>) -> russh::Preferred {
    let mut pref = russh::Preferred::DEFAULT.clone();
    // The large fixed DH groups, in the place they had until russh 0.67 took them out of its
    // defaults (they cost a server CPU, not this client): some hardened servers offer little else.
    {
        use russh::kex;
        let mut order = pref.kex.to_vec();
        let at = order.iter().position(|k| *k == kex::DH_G14_SHA256).unwrap_or(order.len());
        order.splice(at..at, [kex::DH_G18_SHA512, kex::DH_G17_SHA512, kex::DH_G16_SHA512, kex::DH_G15_SHA512]);
        pref.kex = std::borrow::Cow::Owned(order);
    }
    if let Some(k) = known {
        let family = |a: &russh::keys::Algorithm| match a {
            russh::keys::Algorithm::Rsa { .. } => k.algorithm == "ssh-rsa" || k.algorithm.starts_with("rsa-sha2"),
            other => other.to_string() == k.algorithm,
        };
        let (first, rest): (Vec<_>, Vec<_>) = pref.key.iter().cloned().partition(|a| family(a));
        pref.key = std::borrow::Cow::Owned(first.into_iter().chain(rest).collect());
    }
    pref
}

/// Everything needed to connect, snapshotted from the encrypted state.
struct Plan {
    scope: String,
    context_id: Option<String>,
    host_id: Option<String>,
    address: String,
    port: u16,
    username: Option<String>,
    credential: CredentialChoice,
    known: Option<KnownHostKey>,
    replace_key: Option<KeyReplace>,
    keepalive: u32,
    title: String,
    /// Providers allowed for this context (never widened).
    allowed: Vec<String>,
    /// References already associated with this host (preferred first).
    known_refs: Vec<CredentialRef>,
    profile_id: Option<String>,
    /// Key remembered for key-only servers.
    login_key: Option<LoginKey>,
    /// Manual connection: password saved in Cernux (D34), and whether a typed password may be
    /// offered for saving.
    saved_password: Option<Zeroizing<String>>,
    offer_save: bool,
}

async fn make_plan(app: &AppState, req: &ConnectRequest) -> AppResult<Plan> {
    app.read(|s| -> AppResult<Plan> {
        let (scope, context_id, host_id, address, port, username, default_cred, title) = match &req.target {
            Target::Host { host_id } => {
                let h = s.host(host_id)?;
                let title = h.label.clone().or(h.hostname.clone()).unwrap_or_else(|| h.address.clone());
                (h.context_id.clone(), Some(h.context_id.clone()), Some(h.id.clone()), h.address.clone(), h.port, h.username.clone(), None, title)
            }
            Target::Profile { profile_id } => {
                let p = s.profile(profile_id)?;
                let cred = match &p.auth {
                    // The UI searches the password managers first and sends the chosen entry.
                    crate::model::ProfileAuth::Search => None,
                    crate::model::ProfileAuth::AskPassword => Some(CredentialChoice::AskPassword),
                    crate::model::ProfileAuth::ProviderRef { provider_id, credential_ref } => Some(CredentialChoice::ProviderRef {
                        provider_id: provider_id.clone(),
                        credential_ref: credential_ref.clone(),
                    }),
                    crate::model::ProfileAuth::KeyFile { path, passphrase_ref, entry } => {
                        Some(CredentialChoice::KeyFile { path: path.clone(), passphrase_ref: passphrase_ref.clone(), entry: entry.clone() })
                    }
                    crate::model::ProfileAuth::Agent { fingerprint, entry } => {
                        Some(CredentialChoice::Agent { fingerprint: fingerprint.clone(), entry: entry.clone() })
                    }
                    crate::model::ProfileAuth::SavedPassword => Some(CredentialChoice::SavedPassword),
                };
                (
                    p.context_id.clone().unwrap_or_else(|| "manual".into()),
                    p.context_id.clone(),
                    None,
                    p.address.clone(),
                    p.port,
                    Some(p.username.clone()).filter(|u| !u.is_empty()),
                    cred,
                    p.name.clone(),
                )
            }
        };
        let credential = req
            .credential
            .clone()
            .or(default_cred)
            .ok_or_else(|| AppError::invalid("Choose a credential first."))?;
        // Provider scope is enforced in the backend, never widened silently.
        let check_provider = |pid: &str| -> AppResult<()> {
            if s.allowed_providers(context_id.as_deref()).iter().any(|p| p == pid) {
                Ok(())
            } else {
                Err(AppError::invalid("This password manager is not allowed here, or was removed."))
            }
        };
        match &credential {
            CredentialChoice::ProviderRef { provider_id, .. } => check_provider(provider_id)?,
            // The entry of a key/agent login is also sent (password after the key, sudo): the
            // context's restriction applies to it too. (Passphrase entries are filtered later.)
            CredentialChoice::KeyFile { entry: Some(r), .. } | CredentialChoice::Agent { entry: Some(r), .. } => {
                check_provider(&r.provider_id)?
            }
            _ => {}
        }
        let username = req.username.clone().filter(|u| !u.is_empty()).or(username);
        if let Some(u) = &username {
            validate_username(u)?;
        }
        let known = s.known_host(&scope, &address, port).cloned();
        let known_refs: Vec<CredentialRef> = host_id
            .as_deref()
            .and_then(|id| s.host(id).ok())
            .map(|h| {
                let mut v: Vec<CredentialRef> = h.preferred_reference.iter().cloned().collect();
                v.extend(h.associations.iter().filter(|a| a.is_usable()).map(|a| CredentialRef {
                    provider_id: a.provider_instance_id.clone(),
                    credential_ref: a.credential_ref.clone(),
                }));
                v.dedup();
                v
            })
            .unwrap_or_default();
        Ok(Plan {
            scope,
            host_id,
            address,
            port,
            username,
            credential,
            known,
            replace_key: req.replace_key.clone(),
            keepalive: s.settings.keepalive_secs,
            title: format!("{title}"),
            allowed: s.allowed_providers(context_id.as_deref()),
            known_refs,
            context_id,
            profile_id: match &req.target {
                Target::Profile { profile_id } => Some(profile_id.clone()),
                _ => None,
            },
            login_key: match &req.target {
                Target::Host { host_id } => s.host(host_id).ok().and_then(|h| h.login_key.clone()),
                Target::Profile { profile_id } => s.profile(profile_id).ok().and_then(|p| p.login_key.clone()),
            },
            saved_password: match &req.target {
                Target::Profile { profile_id } => s.profile_secrets.get(profile_id).map(|x| Zeroizing::new(x.password.clone())),
                _ => None,
            },
            offer_save: match &req.target {
                Target::Profile { profile_id } => s.profile(profile_id).map(|p| !p.save_offer_declined).unwrap_or(false),
                _ => false,
            },
        })
    })
    .await?
}

fn has(methods: &MethodSet, m: MethodKind) -> bool {
    methods.iter().any(|x| *x == m)
}

/// The entry worked for this host.
fn confirm_association(h: &mut crate::model::Host, provider_id: &str, cref: &str) {
    for a in h.associations.iter_mut().filter(|a| a.provider_instance_id == provider_id && a.credential_ref == cref) {
        a.status = AssociationStatus::Confirmed;
        a.last_verified_at = Some(now_secs());
    }
}

async fn mark_association(app: &AppState, host_id: &Option<String>, provider_id: &str, cref: &str, status: AssociationStatus) {
    if let Some(hid) = host_id {
        let _ = app
            .mutate(|s| {
                let h = s.host_mut(hid)?;
                for a in h.associations.iter_mut() {
                    if a.provider_instance_id == provider_id && a.credential_ref == cref {
                        a.status = status;
                        if status == AssociationStatus::Confirmed {
                            a.last_verified_at = Some(now_secs());
                        }
                    }
                }
                Ok(())
            })
            .await;
    }
}

fn resolve_error(e: ResolveError) -> (String, Option<String>) {
    match e {
        ResolveError::Gone => (e.to_string(), Some("gone".into())),
        ResolveError::NotMatching => (e.to_string(), Some("not_matching".into())),
        ResolveError::Unavailable { message, .. } => (message, Some("unavailable".into())),
    }
}

/// Run one connection attempt. Emits `Connected`/`Failed` and finally `Done`.
pub async fn run(ctx: Arc<Ctx>, req: ConnectRequest) {
    match run_inner(&ctx, &req).await {
        Ok(()) => {}
        Err((message, credential_status)) => ctx.emit(ConnectEvent::Failed { message, credential_status }),
    }
    ctx.emit(ConnectEvent::Done);
}

type Fail = (String, Option<String>);

fn fail(e: AppError) -> Fail {
    (e.to_string(), None)
}

async fn run_inner(ctx: &Arc<Ctx>, req: &ConnectRequest) -> Result<(), Fail> {
    let app = ctx.app.clone();
    let uses_provider = matches!(req.credential, Some(CredentialChoice::ProviderRef { .. }));
    let plan = make_plan(&app, req).await.map_err(|e| {
        // e.g. the remembered manager is no longer allowed/configured: let the UI search again.
        let status = (uses_provider && matches!(e, AppError::Invalid(_) | AppError::NotFound(_))).then(|| "unavailable".to_string());
        (e.to_string(), status)
    })?;
    ctx.alive().map_err(fail)?;

    // ---- 1. TCP + key exchange + host key verification
    let (mut handle, host_key_desc) = open_verified(ctx, &plan).await?;
    ctx.alive().map_err(fail)?;

    // ---- 2. Obtain the credential now (never cached between connections)
    let query = HostQuery { address: plan.address.clone(), port: plan.port };
    let Credential { username, mut password, cred_from } = obtain_credential(ctx, &plan, &query).await?;
    // The user typed the password in this connection (it may then be offered for saving).
    let mut typed = false;
    let username = match username {
        Some(u) => u,
        None => {
            let u = ctx.ask_input(InputKind::Username, "Username".into()).await.map_err(fail)?;
            u.trim().to_string()
        }
    };
    validate_username(&username).map_err(fail)?;
    ctx.alive().map_err(fail)?;

    // ---- 3. Exactly one authentication with the chosen method
    ctx.emit(ConnectEvent::Stage { stage: "authenticating".into() });
    let none = handle.authenticate_none(username.clone()).await.map_err(|e| (format!("Authentication error: {e}"), None))?;
    let mut authed = matches!(none, AuthResult::Success);
    let mut methods = match none {
        AuthResult::Success => MethodSet::empty(),
        AuthResult::Failure { remaining_methods, .. } => remaining_methods,
    };
    let mut ki_uses_credential = false;
    // The first method was a password (so a "password" asked after it is not a second step).
    let mut password_first = false;
    let mut used_key_login = false;
    // A first step was accepted and a later one was not (or could not be done here).
    let mut stopped_after_first = false;
    let mut login_desc = if authed { "No authentication required by the server".to_string() } else { String::new() };
    let mut detail: Option<String> = None;

    if !authed {
        let res: AuthResult = match &plan.credential {
            CredentialChoice::ProviderRef { .. } | CredentialChoice::AskPassword | CredentialChoice::SavedPassword => {
                // A key remembered for this host is used for login when the server accepts keys
                // (the entry is then for username/sudo); otherwise password, then KI, then key.
                let prefer_key = plan.login_key.is_some()
                    && has(&methods, MethodKind::PublicKey)
                    && matches!(plan.credential, CredentialChoice::ProviderRef { .. });
                if password.is_none() && has(&methods, MethodKind::Password) && !prefer_key {
                    password = Some(ctx.ask_input(InputKind::Password, format!("Password for {username}@{}", plan.address)).await.map_err(fail)?);
                    typed = true;
                }
                if has(&methods, MethodKind::Password) && !prefer_key {
                    password_first = true;
                    login_desc = match &cred_from {
                        Some(f) => format!("Password from {f}"),
                        None => "Password typed by you".into(),
                    };
                    let pw = password.as_ref().map(|p| p.as_str().to_string()).unwrap_or_default();
                    handle.authenticate_password(username.clone(), pw).await.map_err(|e| (format!("Authentication error: {e}"), None))?
                } else if has(&methods, MethodKind::KeyboardInteractive) && !prefer_key {
                    login_desc = "Keyboard-interactive, answered by you".into();
                    ki_uses_credential = password.is_some();
                    AuthResult::Failure { remaining_methods: methods.clone(), partial_success: true }
                } else if has(&methods, MethodKind::PublicKey) {
                    // Key-only server: log in with the host's SSH key; the password-manager
                    // entry stays available for sudo.
                    used_key_login = true;
                    let (r, key) = key_login(ctx, &mut handle, &username, &plan, &query).await?;
                    match &key {
                        LoginKey::File { path, passphrase_ref } => {
                            login_desc = if prefer_key { format!("SSH key {path} (remembered for this host)") } else { format!("SSH key {path} (the server accepts keys only)") };
                            if let Some(pr) = passphrase_ref {
                                detail = Some(format!("Key passphrase from {}", provider_name(&app, &pr.provider_id).await));
                            }
                        }
                        LoginKey::Agent { fingerprint } => login_desc = format!("SSH agent key {fingerprint}"),
                    }
                    if let Some(f) = &cred_from {
                        let note = format!("Password from {f} kept for sudo");
                        detail = Some(match detail.take() {
                            Some(d) => format!("{d}; {note}"),
                            None => note,
                        });
                    }
                    r
                } else {
                    return Err(("The server does not accept password or key authentication for this user.".into(), None));
                }
            }
            CredentialChoice::KeyFile { path, passphrase_ref, entry } => {
                let first = passphrase_ref.as_ref().or(entry.as_ref());
                let (key, used) = load_key(ctx, path, &plan, &query, first).await?;
                login_desc = format!("SSH key {path}");
                if let Some(pr) = used.as_ref() {
                    detail = Some(format!("Key passphrase from {}", provider_name(&app, &pr.provider_id).await));
                }
                if let Some(f) = &cred_from {
                    let note = format!("Username and sudo password from {f}");
                    detail = Some(match detail.take() {
                        Some(d) => format!("{d}; {note}"),
                        None => note,
                    });
                }
                let hash = handle.best_supported_rsa_hash().await.ok().flatten().flatten();
                let r = handle
                    .authenticate_publickey(username.clone(), PrivateKeyWithHashAlg::new(Arc::new(key), hash))
                    .await
                    .map_err(|e| (format!("Authentication error: {e}"), None))?;
                // Chosen with an entry for a host: remember the key for this host.
                if r.success() && entry.is_some() {
                    remember_login_key(&app, &plan, LoginKey::File { path: path.clone(), passphrase_ref: used.or_else(|| passphrase_ref.clone()) }).await;
                }
                r
            }
            CredentialChoice::Agent { fingerprint, .. } => {
                login_desc = match fingerprint {
                    Some(f) => format!("SSH agent key {f}"),
                    None => "SSH agent key".into(),
                };
                agent_auth(ctx, &mut handle, &username, fingerprint.as_deref()).await?
            }
        };
        match res {
            AuthResult::Success => authed = true,
            AuthResult::Failure { remaining_methods, partial_success } => {
                let (mut remaining, mut partial) = (remaining_methods, partial_success);
                // Key accepted and the server also wants a password (AuthenticationMethods
                // publickey,password): the entry's password, else the one saved in Cernux,
                // else asked.
                if partial && !password_first && has(&remaining, MethodKind::Password) {
                    let pw = match password.clone().or_else(|| plan.saved_password.clone()) {
                        Some(p) => p,
                        None => {
                            typed = true;
                            ctx.ask_input(InputKind::Password, format!("Password for {username}@{} (asked after the key)", plan.address))
                                .await
                                .map_err(fail)?
                        }
                    };
                    let r = handle
                        .authenticate_password(username.clone(), pw.as_str().to_string())
                        .await
                        .map_err(|e| (format!("Authentication error: {e}"), None))?;
                    login_desc.push_str(" + password");
                    if password.is_none() {
                        password = Some(pw);
                    }
                    match r {
                        AuthResult::Success => authed = true,
                        AuthResult::Failure { remaining_methods, partial_success } => {
                            remaining = remaining_methods;
                            partial = partial_success;
                        }
                    }
                }
                // The other order (AuthenticationMethods password,publickey): the password was
                // accepted and the server also wants the host's key.
                if partial && password_first && has(&remaining, MethodKind::PublicKey) && !has(&remaining, MethodKind::KeyboardInteractive) {
                    let (r, key) = key_login(ctx, &mut handle, &username, &plan, &query).await?;
                    login_desc.push_str(&match &key {
                        LoginKey::File { path, .. } => format!(" + SSH key {path}"),
                        LoginKey::Agent { fingerprint } => format!(" + SSH agent key {fingerprint}"),
                    });
                    match r {
                        AuthResult::Success => authed = true,
                        AuthResult::Failure { remaining_methods, .. } => remaining = remaining_methods,
                    }
                }
                // Continue only into keyboard-interactive (MFA / KI-only servers), answered by the user.
                if !authed && (partial || ki_uses_credential) && has(&remaining, MethodKind::KeyboardInteractive) {
                    authed = keyboard_interactive(ctx, &mut handle, &username, password.as_ref()).await?;
                    if authed && partial && !login_desc.starts_with("Keyboard") {
                        login_desc.push_str(" + keyboard-interactive (MFA)");
                    }
                }
                // (With keyboard-interactive as the first method nothing was accepted before it.)
                stopped_after_first = !authed && partial && !login_desc.starts_with("Keyboard");
                methods = remaining;
            }
        }
    }
    if !authed {
        let what = match &plan.credential {
            _ if used_key_login => "SSH key",
            CredentialChoice::KeyFile { .. } => "private key (decrypted correctly)",
            CredentialChoice::Agent { .. } => "SSH agent key",
            _ => "password",
        };
        let accepted: Vec<String> = methods.iter().map(String::from).collect();
        if stopped_after_first {
            // Nothing wrong with the first credential: no other one is offered.
            return Err((
                format!(
                    "The server accepted the first step of the login for '{username}' ({login_desc}) but not the next one. It asks for: {}.",
                    if accepted.is_empty() { "nothing listed".to_string() } else { accepted.join(", ") }
                ),
                None,
            ));
        }
        return Err((
            format!(
                "The server rejected the {what} for '{username}'. Accepted methods: {}. No other credential was tried.",
                if accepted.is_empty() { "none listed".to_string() } else { accepted.join(", ") }
            ),
            // The UI may then offer the normal search/choice (never an automatic retry).
            Some("rejected".into()),
        ));
    }
    let subject = match (&plan.host_id, &plan.profile_id) {
        (Some(h), _) => h.clone(),
        (None, Some(p)) => format!("p:{p}"),
        _ => String::new(),
    };
    // One write of the vault: the entry worked for this host, and the host is recent (a tunnel's
    // connection, made by itself, does not count).
    {
        let tunnel = req.purpose == Purpose::Tunnel;
        let (subject, host_id) = (subject.clone(), plan.host_id.clone());
        let entry = match &plan.credential {
            CredentialChoice::ProviderRef { provider_id, credential_ref } => Some((provider_id.clone(), credential_ref.clone())),
            _ => None,
        };
        let _ = app
            .mutate(move |s| {
                if let (Some(hid), Some((pid, cref))) = (&host_id, &entry) {
                    if let Ok(h) = s.host_mut(hid) {
                        confirm_association(h, pid, cref);
                    }
                }
                if !tunnel {
                    s.mark_recent(&subject);
                }
                Ok(())
            })
            .await;
    }
    ctx.alive().map_err(fail)?;

    // ---- Offer to save a password the user typed (manual connections, D34).
    if typed && plan.offer_save {
        if let (Some(pid), Some(pw)) = (&plan.profile_id, &password) {
            let token = uuid::Uuid::new_v4().simple().to_string();
            let providers = {
                let names = app.read(|s| s.providers.iter().filter(|p| p.enabled).map(|p| (p.id.clone(), p.name.clone())).collect::<Vec<_>>()).await.unwrap_or_default();
                names.into_iter().filter(|(id, _)| plan.allowed.contains(id)).map(|(id, name)| SaveTarget { id, name }).collect()
            };
            app.offer_save(&token, pid, plan.context_id.clone(), &username, &plan.address, plan.port, &plan.title, pw.clone());
            ctx.emit(ConnectEvent::SaveOffer { token, title: format!("{username}@{}", plan.title), providers });
        }
    }

    // ---- 4a. A tunnel's own connection: no channel yet (D52).
    if req.purpose == Purpose::Tunnel {
        if let Some(q) = &ctx.quiet {
            *q.handle.lock().unwrap_or_else(|e| e.into_inner()) = Some(handle);
            return Ok(());
        }
        let id = req.tunnel.clone().ok_or_else(|| ("No tunnel was given.".to_string(), None))?;
        app.tunnels.adopt(&app, &id, &req.target, handle).await.map_err(|m| (m, None))?;
        ctx.emit(ConnectEvent::TunnelReady { tunnel_id: id });
        return Ok(());
    }

    // ---- 4b. SFTP only: no terminal, no sudo.
    if req.purpose == Purpose::Sftp {
        ctx.emit(ConnectEvent::Stage { stage: "opening_sftp".into() });
        let channel = handle.channel_open_session().await.map_err(|e| (format!("Could not open a channel: {}", super::channel_error(&e)), None))?;
        let title = format!("{}@{}", username, plan.title);
        let c = app.sftp.register(title.clone(), subject.clone(), channel, Some(handle)).await.map_err(fail)?;
        ctx.emit(ConnectEvent::SftpReady { sftp_id: c.id.clone(), title });
        drop(password);
        return Ok(());
    }

    // ---- 4. PTY + shell
    ctx.emit(ConnectEvent::Stage { stage: "opening_shell".into() });
    let channel = handle.channel_open_session().await.map_err(|e| (format!("Could not open a session: {}", super::channel_error(&e)), None))?;
    channel
        .request_pty(false, "xterm-256color", req.cols.clamp(2, 1000), req.rows.clamp(2, 500), 0, 0, &[])
        .await
        .map_err(|e| (format!("PTY request failed: {e}"), None))?;
    channel.request_shell(false).await.map_err(|e| (format!("Shell request failed: {e}"), None))?;
    let (read, write) = channel.split();
    let title = format!("{}@{}", username, plan.title);
    let summary = super::ConnSummary {
        user: username.clone(),
        address: plan.address.clone(),
        port: plan.port,
        login: login_desc,
        detail,
        host_key: host_key_desc,
        sudo: None,
        elevated: false,
        connected_at: now_secs(),
    };
    // Entries usable with Ctrl+Shift+P: the login entry first, then those known for the host.
    let mut refs: Vec<CredentialRef> = Vec::new();
    match &plan.credential {
        CredentialChoice::ProviderRef { provider_id, credential_ref } => {
            refs.push(CredentialRef { provider_id: provider_id.clone(), credential_ref: credential_ref.clone() })
        }
        CredentialChoice::KeyFile { entry: Some(e), .. } | CredentialChoice::Agent { entry: Some(e), .. } => refs.push(e.clone()),
        _ => {}
    }
    for r in &plan.known_refs {
        if !refs.contains(r) {
            refs.push(r.clone());
        }
    }
    let login_pw = match &plan.credential {
        _ if password.is_none() || typed => super::LoginPassword::None,
        CredentialChoice::ProviderRef { provider_id, credential_ref } => {
            super::LoginPassword::Entry(CredentialRef { provider_id: provider_id.clone(), credential_ref: credential_ref.clone() })
        }
        CredentialChoice::KeyFile { entry: Some(e), .. } | CredentialChoice::Agent { entry: Some(e), .. } => super::LoginPassword::Entry(e.clone()),
        CredentialChoice::SavedPassword => super::LoginPassword::Saved,
        _ => super::LoginPassword::None,
    };
    let meta = super::SessionMeta {
        address: plan.address.clone(),
        port: plan.port,
        refs,
        allowed: plan.allowed.clone(),
        subject: subject.clone(),
        login_pw,
        login_id: login_id(&plan.credential),
    };
    // Connected again in a dropped tab: its old output first (only an ended session of the same
    // host or connection, never an AI assistant's terminal).
    let old = req.continues.as_deref().and_then(|id| app.sessions.get(id).ok()).filter(|old| old.parent.is_none() && old.meta.subject == subject);
    let history = old.as_ref().and_then(|old| old.history());
    let goes_on = old.filter(|_| history.is_some());
    let session = app.sessions.register(title.clone(), summary, meta, handle, read, write, history);
    if let Some(old) = goes_on {
        app.ai.session_continues(&old.id, &session.id);
    }
    session.set_rows(req.rows);
    ctx.emit(ConnectEvent::Connected { session_id: session.id.clone(), title, summary: session.summary() });

    // ---- 5. Optional sudo (opt-in)
    if let Some(src) = &req.sudo {
        // A learned entry of a manager no longer allowed for this host is not used (never widened).
        let src = match src {
            SudoSource::ProviderRef { provider_id, .. } if !plan.allowed.contains(provider_id) => SudoSource::SamePassword,
            other => other.clone(),
        };
        let id = login_id(&plan.credential);
        let rejected = app.read(|s| s.sudo_config(&subject).ok().and_then(|c| c.login_rejected.clone())).await.ok().flatten();
        let login = SudoLogin { user: username.clone(), rejected_before: rejected.as_deref() == Some(id.as_str()), id, subject: subject.clone() };
        let report = |status: SudoStatus, message: String| ctx.emit(ConnectEvent::Sudo { status, message });
        run_sudo(&app, &report, &session, req.sudo_method, &src, SamePassword::Ready(password.take()), &query, login).await;
    }
    drop(password);
    Ok(())
}

enum KeyDecodeError {
    Wrong,
    Unsupported(String),
}

/// Highest bcrypt cost accepted for OpenSSH keys (ssh-keygen uses 16 by default, -a 100 is
/// common): a crafted key with millions of rounds would keep a thread busy for hours.
const MAX_BCRYPT_ROUNDS: u32 = 10_000;

/// `decode_key` on the blocking pool (bcrypt/PBKDF2 take up to seconds per attempt and must not
/// stall the async workers). The copies are wiped.
/// `fut`, or None once it took longer than `limit`, not counting the time `paused` was set.
async fn within_handshake_limit<T>(fut: impl std::future::Future<Output = T>, limit: Duration, paused: &std::sync::atomic::AtomicBool) -> Option<T> {
    tokio::pin!(fut);
    let step = Duration::from_millis(250);
    let mut left = limit;
    loop {
        tokio::select! {
            r = &mut fut => return Some(r),
            _ = tokio::time::sleep(step) => {
                if !paused.load(std::sync::atomic::Ordering::SeqCst) {
                    left = left.saturating_sub(step);
                    if left.is_zero() {
                        return None;
                    }
                }
            }
        }
    }
}

/// Waiting for a server to answer again (D50): the connection, then its greeting, each get this long.
const PROBE_TIMEOUT: Duration = Duration::from_secs(10);
/// What the server may send before its greeting line (RFC 4253 §4.2) and still count.
const PROBE_MAX_BYTES: usize = 8192;

/// Why a TCP connection could not be made, for the user.
fn connect_error(e: &std::io::Error) -> String {
    use std::io::ErrorKind as K;
    match e.kind() {
        K::ConnectionRefused
        | K::ConnectionReset
        | K::ConnectionAborted
        | K::HostUnreachable
        | K::NetworkUnreachable
        | K::NetworkDown
        | K::TimedOut
        | K::AddrNotAvailable => e.kind().to_string(),
        // A name that does not resolve, and the rest: the system's own words.
        _ => e.to_string(),
    }
}

/// The connection ended during the SSH greeting or key exchange (a server starting up or going
/// down), as opposed to a server that answered and disagreed (algorithms, protocol).
fn handshake_cut(e: &russh::Error) -> bool {
    use russh::Error as E;
    matches!(
        e,
        E::IO(_) | E::Disconnect | E::HUP | E::ConnectionTimeout | E::KeepaliveTimeout | E::InactivityTimeout | E::Elapsed(_) | E::RecvError | E::SendError
    )
}

/// Address and port of a saved host or manual connection.
pub fn target_address(s: &crate::model::State, target: &Target) -> AppResult<(String, u16)> {
    match target {
        Target::Host { host_id } => s.host(host_id).map(|h| (h.address.clone(), h.port)),
        Target::Profile { profile_id } => s.profile(profile_id).map(|p| (p.address.clone(), p.port)),
    }
}

/// Does an SSH server answer at `address:port` now (D50)? A connection and the server's greeting
/// line (`SSH-…`); nothing is sent, and the connection is closed at once. A port that accepts
/// connections without an SSH server behind it yet (a forwarded port, a server still starting)
/// does not count. Err: why not, for the user.
pub async fn probe(address: &str, port: u16) -> Result<(), String> {
    use tokio::io::AsyncReadExt;
    let mut stream = tokio::time::timeout(PROBE_TIMEOUT, tokio::net::TcpStream::connect((address, port)))
        .await
        .map_err(|_| "Connection timed out.".to_string())?
        .map_err(|e| format!("Could not connect: {}", connect_error(&e)))?;
    let greeting = async {
        let mut seen = Vec::new();
        let mut buf = [0u8; 512];
        while seen.len() < PROBE_MAX_BYTES {
            match stream.read(&mut buf).await {
                Ok(0) | Err(_) => return false,
                Ok(n) => seen.extend_from_slice(&buf[..n]),
            }
            if greeting_seen(&seen) {
                return true;
            }
        }
        false
    };
    if tokio::time::timeout(PROBE_TIMEOUT, greeting).await.unwrap_or(false) {
        Ok(())
    } else {
        Err("The server accepted the connection, but no SSH server answered on it yet.".into())
    }
}

/// A line starting with `SSH-` in what the server sent so far (other lines may come first).
fn greeting_seen(b: &[u8]) -> bool {
    b.starts_with(b"SSH-") || b.windows(5).any(|w| w == b"\nSSH-")
}

/// Phase 1 of a connection: TCP, key exchange and the server's key checked (a key you confirm
/// now is saved). Returns the connection and how its key was verified (for the summary).
async fn open_verified(ctx: &Arc<Ctx>, plan: &Plan) -> Result<(client::Handle<ClientHandler>, String), Fail> {
    let app = ctx.app.clone();
    ctx.emit(ConnectEvent::Stage { stage: "connecting".into() });
    // Not reached: the UI may wait for the server (sent before `Failed`).
    let unreachable = |message: String| -> Fail {
        ctx.emit(ConnectEvent::Unreachable);
        (message, None)
    };
    let stream = tokio::time::timeout(TCP_TIMEOUT, tokio::net::TcpStream::connect((plan.address.as_str(), plan.port)))
        .await
        .map_err(|_| unreachable("Connection timed out.".to_string()))?
        .map_err(|e| unreachable(format!("Could not connect: {}", connect_error(&e))))?;
    let _ = stream.set_nodelay(true);
    // Field by field: the struct is non-exhaustive since russh 0.67.
    let mut config = client::Config::default();
    config.keepalive_interval = (plan.keepalive > 0).then(|| Duration::from_secs(plan.keepalive as u64));
    config.keepalive_max = 3;
    config.inactivity_timeout = None;
    config.preferred = host_key_preference(plan.known.as_ref());
    let config = Arc::new(config);
    let outcome = Arc::new(std::sync::Mutex::new(HostKeyOutcome::Pending));
    let asking = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let handler = ClientHandler {
        asking: asking.clone(),
        ctx: ctx.clone(),
        scope: plan.scope.clone(),
        host: plan.address.clone(),
        port: plan.port,
        known: plan.known.clone(),
        replace: plan.replace_key.clone(),
        outcome: outcome.clone(),
    };
    let conn = within_handshake_limit(client::connect_stream(config, stream, handler), HANDSHAKE_LIMIT, &asking)
        .await
        .ok_or_else(|| unreachable("The server accepted the connection but did not answer as an SSH server.".to_string()))?;
    let hk = outcome.lock().unwrap_or_else(|e| e.into_inner()).clone();
    let handle = match (conn, hk) {
        (_, HostKeyOutcome::Changed { algorithm, expected, presented }) => {
            ctx.emit(ConnectEvent::HostKeyChanged {
                scope: plan.scope.clone(),
                host: plan.address.clone(),
                port: plan.port,
                algorithm,
                expected_fingerprint: expected,
                presented_fingerprint: presented,
            });
            return Err((
                "HOST KEY CHANGED: nothing was sent. Verify the new key before replacing the saved one."
                    .into(),
                None,
            ));
        }
        (_, HostKeyOutcome::Rejected) => return Err(("Host key not trusted. Connection aborted.".into(), None)),
        (Ok(h), HostKeyOutcome::Trusted | HostKeyOutcome::Accepted(_) | HostKeyOutcome::Replaced { .. }) => h,
        // Closed or reset while it was starting up or going down: not there yet.
        (Err(e), _) if handshake_cut(&e) => return Err(unreachable(format!("SSH handshake failed: {e}"))),
        (Err(e), _) => return Err((format!("SSH handshake failed: {e}"), None)),
        (Ok(_), HostKeyOutcome::Pending) => return Err(("Host key was not verified.".into(), None)),
    };
    let accepted = outcome.lock().unwrap_or_else(|e| e.into_inner()).clone();
    let host_key_desc = match (&accepted, &plan.known) {
        (HostKeyOutcome::Accepted(k), _) => format!("{} {} (confirmed by you now)", k.algorithm, k.fingerprint),
        (HostKeyOutcome::Replaced { key: k, .. }, _) => format!("{} {} (replaced the previous key, by you now)", k.algorithm, k.fingerprint),
        (_, Some(k)) => format!("{} {} (trusted since {})", k.algorithm, k.fingerprint, fmt_date(k.added_at)),
        _ => "verified".into(),
    };
    match accepted {
        HostKeyOutcome::Accepted(k) => app.mutate(|s| {
            // Another connection to the same new host may have saved a key meanwhile: a
            // different one is a conflict (never silently replaced as a "first connection").
            match s.known_host(&k.scope, &k.host, k.port) {
                Some(x) if x.fingerprint == k.fingerprint => {}
                Some(_) => {
                    return Err(AppError::invalid(
                        "Another key was saved for this server meanwhile: connect again and compare.",
                    ))
                }
                None => s.known_hosts.push(k),
            }
            Ok(())
        })
        .await
        .map_err(fail)?,
        // Only over the key the warning showed: if it changed meanwhile, nothing is replaced.
        HostKeyOutcome::Replaced { key: k, old } => app.mutate(|s| replace_known_host(s, k, &old)).await.map_err(fail)?,
        _ => {}
    }
    Ok((handle, host_key_desc))
}

/// The saved key of `k`'s server becomes `k`, only if it is still `old` (or already `k`).
fn replace_known_host(s: &mut crate::model::State, k: KnownHostKey, old: &str) -> AppResult<()> {
    match s.known_host(&k.scope, &k.host, k.port).map(|x| x.fingerprint.clone()) {
        Some(f) if f == k.fingerprint => Ok(()),
        Some(f) if f == old => {
            s.known_hosts.retain(|x| !(x.scope == k.scope && x.host == k.host && x.port == k.port));
            s.known_hosts.push(k);
            Ok(())
        }
        _ => Err(AppError::invalid("The saved key of this server changed meanwhile: nothing was replaced. Connect again and compare.")),
    }
}

/// What phase 2 found (never cached between connections).
struct Credential {
    username: Option<String>,
    password: Option<Zeroizing<String>>,
    /// Where the password comes from, for the connection summary (display only).
    cred_from: Option<String>,
}

/// Phase 2 of a connection: the password (and user name) from the chosen entry, or the one saved
/// in Cernux; nothing is asked here.
async fn obtain_credential(ctx: &Arc<Ctx>, plan: &Plan, query: &HostQuery) -> Result<Credential, Fail> {
    let app = ctx.app.clone();
    let mut username = plan.username.clone();
    let mut password: Option<Zeroizing<String>> = None;
    // For the connection summary (display only).
    let mut cred_from: Option<String> = None;
    let with_entry = match &plan.credential {
        CredentialChoice::KeyFile { entry: Some(e), .. } | CredentialChoice::Agent { entry: Some(e), .. } => Some(e.clone()),
        _ => None,
    };
    if let Some(e) = &with_entry {
        // Entry chosen together with the key: username + sudo password (not required).
        if let Ok(p) = app.provider(&e.provider_id).await {
            if let Ok(r) = p.resolve(&e.credential_ref, query).await {
                if username.is_none() {
                    username = r.username.clone();
                }
                let pname = provider_name(&app, &e.provider_id).await;
                cred_from = Some(match &r.title {
                    Some(t) => format!("{pname} entry \u{201c}{t}\u{201d}"),
                    None => format!("{pname} entry"),
                });
                password = Some(r.password);
            }
        }
    }
    if matches!(plan.credential, CredentialChoice::SavedPassword) {
        if let Some(pw) = &plan.saved_password {
            password = Some(pw.clone());
            cred_from = Some("Cernux (saved password)".into());
        }
    }
    if let CredentialChoice::ProviderRef { provider_id, credential_ref } = &plan.credential {
        ctx.emit(ConnectEvent::Stage { stage: "fetching_credential".into() });
        let p = app.provider(provider_id).await.map_err(|e| (e.to_string(), Some("unavailable".into())))?;
        let resolved = p.resolve(credential_ref, query).await;
        // Saved in both places and the manager cannot answer now: use the copy saved in Cernux.
        let resolved = match (resolved, &plan.saved_password) {
            (Err(ResolveError::Unavailable { .. }), Some(pw)) => {
                password = Some(pw.clone());
                let pname = provider_name(&app, provider_id).await;
                cred_from = Some(format!("Cernux (saved password; {pname} not available)"));
                None
            }
            (r, _) => Some(r),
        };
        match resolved {
            None => {}
            Some(Ok(r)) => {
                if username.is_none() {
                    username = r.username.clone();
                }
                let pname = provider_name(&app, provider_id).await;
                cred_from = Some(match &r.title {
                    Some(t) => format!("{pname} entry \u{201c}{t}\u{201d}"),
                    None => format!("{pname} entry"),
                });
                password = Some(r.password);
            }
            Some(Err(e)) => {
                let st = match e {
                    ResolveError::Gone => Some(AssociationStatus::Stale),
                    ResolveError::NotMatching => Some(AssociationStatus::NotMatching),
                    _ => None,
                };
                if let Some(st) = st {
                    mark_association(&app, &plan.host_id, provider_id, credential_ref, st).await;
                }
                if let ResolveError::Unavailable { state, message, action: Some(action) } = &e {
                    // (Anything else is a failure of the entry: the UI searches for another.)
                    if matches!(action, ProviderAction::EnterMasterPassword | ProviderAction::SignIn | ProviderAction::Pair) {
                        ctx.emit(ConnectEvent::ManagerNotReady { provider_id: provider_id.clone(), state: *state, message: message.clone(), action: *action });
                    }
                }
                return Err(resolve_error(e));
            }
        }
    }
    Ok(Credential { username, password, cred_from })
}

async fn decode_key_blocking(content: &str, pass: &str) -> Result<russh::keys::PrivateKey, KeyDecodeError> {
    let (c, p) = (Zeroizing::new(content.to_string()), Zeroizing::new(pass.to_string()));
    tokio::task::spawn_blocking(move || decode_key(&c, &p))
        .await
        .unwrap_or_else(|_| Err(KeyDecodeError::Unsupported("internal error".into())))
}

/// Decrypt a private key with `pass` (local operation, nothing is sent anywhere).
fn decode_key(content: &str, pass: &str) -> Result<russh::keys::PrivateKey, KeyDecodeError> {
    use russh::keys::ssh_key;
    let openssh = content.contains("-----BEGIN OPENSSH PRIVATE KEY-----");
    if openssh {
        if let Ok(k) = ssh_key::PrivateKey::from_openssh(content) {
            if let ssh_key::Kdf::Bcrypt { rounds, .. } = k.kdf() {
                if *rounds > MAX_BCRYPT_ROUNDS {
                    return Err(KeyDecodeError::Unsupported(format!("bcrypt cost {rounds} rounds is above {MAX_BCRYPT_ROUNDS}")));
                }
            }
        }
    }
    let mut unsupported: Option<String> = None;
    // UTF-8 first, then Windows code pages for non-ASCII passphrases (see ssh::passphrase).
    for (i, bytes) in super::passphrase::variants(pass).iter().enumerate() {
        if super::legacy_pem::is_legacy_encrypted(content) {
            use super::legacy_pem::LegacyPemError;
            match super::legacy_pem::decrypt(content, bytes) {
                Ok(pem) => {
                    return russh::keys::decode_secret_key(&pem, None)
                        .map_err(|_| KeyDecodeError::Unsupported("unsupported key type in PEM file".into()))
                }
                Err(LegacyPemError::Decrypt) => continue,
                Err(LegacyPemError::Unsupported(c)) => return Err(KeyDecodeError::Unsupported(format!("PEM cipher {c} is not supported"))),
                Err(_) => return Err(KeyDecodeError::Unsupported("malformed PEM file".into())),
            }
        }
        if openssh {
            match ssh_key::PrivateKey::from_openssh(content) {
                Ok(k) => match k.decrypt(bytes.as_slice()) {
                    Ok(dec) => return Ok(dec),
                    Err(ssh_key::Error::Crypto) => continue,
                    Err(e) => {
                        unsupported = Some(format!("{} key encrypted with {:?}: {e}", k.algorithm(), k.cipher()));
                        continue;
                    }
                },
                Err(_) => {}
            }
        }
        // Other formats (PKCS#8, PuTTY): the library takes UTF-8 text only.
        if i == 0 {
            if let Ok(k) = russh::keys::decode_secret_key(content, Some(pass)) {
                return Ok(k);
            }
        }
    }
    if let Some(scheme) = pkcs8_unsupported_scheme(content) {
        return Err(KeyDecodeError::Unsupported(scheme));
    }
    match unsupported {
        Some(u) => Err(KeyDecodeError::Unsupported(u)),
        None => Err(KeyDecodeError::Wrong),
    }
}

/// Encrypted PKCS#8 keys using PKCS#12 PBE or PBES1 (e.g. `openssl pkcs8 -v1 PBE-SHA1-3DES`)
/// cannot be decrypted by the maintained libraries: report it instead of "wrong passphrase".
fn pkcs8_unsupported_scheme(content: &str) -> Option<String> {
    use base64::Engine;
    if !content.contains("-----BEGIN ENCRYPTED PRIVATE KEY-----") {
        return None;
    }
    let body: String = content.lines().filter(|l| !l.starts_with("-----")).map(str::trim).collect();
    let der = base64::engine::general_purpose::STANDARD.decode(body).ok()?;
    let head = &der[..der.len().min(64)];
    let has = |p: &[u8]| head.windows(p.len()).any(|w| w == p);
    // OID arcs 1.2.840.113549.1.12.1.x (PKCS#12 PBE) and 1.2.840.113549.1.5.{1..11} (PBES1).
    if has(&[0x2A, 0x86, 0x48, 0x86, 0xF7, 0x0D, 0x01, 0x0C, 0x01]) {
        return Some("PKCS#8 key encrypted with an unsupported PKCS#12 algorithm".into());
    }
    if let Some(p) = head.windows(8).position(|w| w == [0x2A, 0x86, 0x48, 0x86, 0xF7, 0x0D, 0x01, 0x05]) {
        if head.get(p + 8).is_some_and(|&b| b != 0x0D && b != 0x0C) {
            return Some("PKCS#8 key encrypted with unsupported legacy PBES1".into());
        }
    }
    None
}

/// Non-secret description of an encrypted key, for error messages.
fn key_description(content: &str) -> String {
    use russh::keys::ssh_key;
    if let Ok(k) = ssh_key::PrivateKey::from_openssh(content) {
        let kdf = match k.kdf() {
            ssh_key::Kdf::Bcrypt { rounds, .. } => format!("bcrypt, {rounds} rounds"),
            _ => "none".into(),
        };
        return format!("OpenSSH {} key, cipher {:?}, KDF {kdf}", k.algorithm(), k.cipher());
    }
    if super::legacy_pem::is_legacy_encrypted(content) {
        let dek = content.lines().find_map(|l| l.trim().strip_prefix("DEK-Info:")).unwrap_or("").split(',').next().unwrap_or("").trim().to_string();
        return format!("legacy PEM key, cipher {dek}");
    }
    if content.contains("ENCRYPTED PRIVATE KEY") {
        return "PKCS#8 encrypted key".into();
    }
    if content.starts_with("PuTTY-User-Key-File") {
        return "PuTTY key".into();
    }
    "private key".into()
}

/// Try passwords of password-manager entries for this host as the key passphrase:
/// the remembered reference first, then the host's known references, then a search of the
/// allowed managers. Decryption is local; each secret is wiped right after the attempt.
async fn passphrase_from_vaults(
    ctx: &Ctx,
    content: &str,
    plan: &Plan,
    query: &HostQuery,
    remembered: Option<&CredentialRef>,
) -> Option<(russh::keys::PrivateKey, CredentialRef)> {
    const MAX_TRIES: usize = 8;
    let mut tried: Vec<CredentialRef> = Vec::new();
    let try_ref = |r: CredentialRef| async move {
        let p = ctx.app.provider(&r.provider_id).await.ok()?;
        let secret = p.resolve(&r.credential_ref, query).await.ok()?;
        decode_key_blocking(content, &secret.password).await.ok().map(|k| (k, r))
    };
    for r in remembered.into_iter().cloned().chain(plan.known_refs.iter().cloned()) {
        if tried.len() >= MAX_TRIES || tried.contains(&r) || !plan.allowed.contains(&r.provider_id) {
            continue;
        }
        tried.push(r.clone());
        if let Some(found) = try_ref(r).await {
            return Some(found);
        }
    }
    for pid in &plan.allowed {
        // By itself, no manager is searched: some ask on screen for every search.
        if ctx.quiet.is_some() || ctx.alive().is_err() || tried.len() >= MAX_TRIES {
            break;
        }
        let Ok(p) = ctx.app.provider(pid).await else { continue };
        let out = p.search(query).await;
        for c in out.candidates {
            let r = CredentialRef { provider_id: pid.clone(), credential_ref: c.credential_ref };
            if tried.len() >= MAX_TRIES || tried.contains(&r) {
                continue;
            }
            tried.push(r.clone());
            if let Some(found) = try_ref(r).await {
                return Some(found);
            }
        }
    }
    None
}

async fn load_key(
    ctx: &Ctx,
    path: &str,
    plan: &Plan,
    query: &HostQuery,
    remembered: Option<&CredentialRef>,
) -> Result<(russh::keys::PrivateKey, Option<CredentialRef>), Fail> {
    let path = crate::model::clean_path(path).unwrap_or_default();
    let p = std::path::Path::new(&path);
    let meta = std::fs::metadata(p)
        .map_err(|_| ("Private key file not found. Edit the connection and select its new location.".to_string(), None))?;
    if !meta.is_file() || meta.len() > MAX_KEY_FILE {
        return Err(("This is not a valid private key file.".into(), None));
    }
    let raw = Zeroizing::new(std::fs::read_to_string(p).map_err(|_| ("Cannot read the private key file.".to_string(), None))?);
    // Files saved by Notepad may start with a UTF-8 BOM.
    let content = Zeroizing::new(raw.trim_start_matches('\u{feff}').to_string());
    let encrypted = match russh::keys::decode_secret_key(&content, None) {
        Ok(k) => return Ok((k, None)),
        Err(e) => key_looks_encrypted(&content, &e),
    };
    if !encrypted {
        return Err(("Unsupported or corrupt private key. Supported: OpenSSH, PEM, PKCS#8, PuTTY.".into(), None));
    }
    // 1) Password managers first.
    ctx.emit(ConnectEvent::Stage { stage: "key_passphrase_lookup".into() });
    if let Some((k, r)) = passphrase_from_vaults(ctx, &content, plan, query, remembered).await {
        ctx.emit(ConnectEvent::PassphraseFromVault { provider_id: r.provider_id.clone(), credential_ref: r.credential_ref.clone() });
        return Ok((k, Some(r)));
    }
    // 2) Ask the user (local decryption only, so a few retries are safe).
    let mut label = "Key passphrase: not found in unlocked password managers".to_string();
    for attempt in 1..=3 {
        let pass = ctx.ask_input(InputKind::KeyPassphrase, label.clone()).await.map_err(fail)?;
        match decode_key_blocking(&content, &pass).await {
            Ok(k) => return Ok((k, None)),
            Err(KeyDecodeError::Unsupported(why)) => {
                return Err((format!("Cannot use this key: {why}. Convert it to OpenSSH format: ssh-keygen -p -f <key>"), None))
            }
            Err(KeyDecodeError::Wrong) => label = format!("Wrong passphrase - try again ({}/3)", attempt + 1),
        }
    }
    Err((
        format!(
            "Passphrase rejected 3 times ({}). If it is correct, re-encrypt the key: ssh-keygen -p -f <key>",
            key_description(&content)
        ),
        None,
    ))
}

/// OpenSSH reports `KeyIsEncrypted`, but encrypted PKCS#8 / PEM / PuTTY keys fail with
/// parse errors when no passphrase is given, so the headers are checked too.
pub fn key_looks_encrypted(content: &str, err: &russh::keys::Error) -> bool {
    matches!(err, russh::keys::Error::KeyIsEncrypted)
        || content.contains("-----BEGIN ENCRYPTED PRIVATE KEY-----")
        || content.contains("Proc-Type: 4,ENCRYPTED")
        || content.lines().any(|l| l.starts_with("Encryption:") && l.trim_end() != "Encryption: none")
}

#[cfg(test)]
mod key_tests {
    use super::key_looks_encrypted;

    #[test]
    fn pkcs8_legacy_schemes_reported_as_unsupported() {
        use base64::Engine;
        let pem = |oid_tail: &[u8]| {
            let mut der = vec![0x30, 0x40, 0x30, 0x20, 0x30, 0x1a, 0x06, 0x0a, 0x2A, 0x86, 0x48, 0x86, 0xF7, 0x0D, 0x01];
            der.extend_from_slice(oid_tail);
            der.resize(80, 0);
            format!(
                "-----BEGIN ENCRYPTED PRIVATE KEY-----\n{}\n-----END ENCRYPTED PRIVATE KEY-----\n",
                base64::engine::general_purpose::STANDARD.encode(der)
            )
        };
        assert!(super::pkcs8_unsupported_scheme(&pem(&[0x0C, 0x01, 0x03])).unwrap().contains("PKCS#12"));
        assert!(super::pkcs8_unsupported_scheme(&pem(&[0x05, 0x03])).unwrap().contains("PBES1"));
        assert!(super::pkcs8_unsupported_scheme(&pem(&[0x05, 0x0D])).is_none(), "PBES2 is supported");
        assert!(super::pkcs8_unsupported_scheme("-----BEGIN OPENSSH PRIVATE KEY-----").is_none());
    }

    #[test]
    fn detects_encrypted_key_formats() {
        let other = russh::keys::Error::KeyIsCorrupt;
        assert!(key_looks_encrypted("-----BEGIN ENCRYPTED PRIVATE KEY-----\nMII...", &other));
        assert!(key_looks_encrypted("-----BEGIN RSA PRIVATE KEY-----\nProc-Type: 4,ENCRYPTED\n", &other));
        assert!(key_looks_encrypted("PuTTY-User-Key-File-3: ssh-ed25519\nEncryption: aes256-cbc\n", &other));
        assert!(!key_looks_encrypted("PuTTY-User-Key-File-3: ssh-ed25519\nEncryption: none\n", &other));
        assert!(!key_looks_encrypted("-----BEGIN PRIVATE KEY-----\n", &other));
        assert!(key_looks_encrypted("", &russh::keys::Error::KeyIsEncrypted));
    }
}

/// Default identity files, in OpenSSH's order of preference among supported types.
fn default_key_files() -> Vec<String> {
    let Some(home) = crate::model::home_dir() else { return vec![] };
    let dir = home.join(".ssh");
    ["id_ed25519", "id_ecdsa", "id_rsa"]
        .iter()
        .map(|n| dir.join(n))
        .filter(|p| p.is_file())
        .map(|p| p.to_string_lossy().to_string())
        .collect()
}

/// Pick the key for a key-only server: the remembered one, else the only available one,
/// else ask once. Exactly one key is offered to the server.
async fn choose_login_key(ctx: &Ctx) -> Result<LoginKey, Fail> {
    let mut options: Vec<(LoginKey, String)> = default_key_files()
        .into_iter()
        .map(|p| (LoginKey::File { path: p.clone(), passphrase_ref: None }, format!("Key file {p}")))
        .collect();
    if let Ok(ids) = agent_identities().await {
        for (_, v) in ids {
            let label = format!("SSH agent: {} ({}) {}", if v.comment.is_empty() { "key" } else { &v.comment }, v.algorithm, v.fingerprint);
            options.push((LoginKey::Agent { fingerprint: v.fingerprint }, label));
        }
    }
    match options.len() {
        0 => Err((
            "The server asks for an SSH key and none was found: set one in the host's Edit dialog."
                .into(),
            None,
        )),
        1 => Ok(options.remove(0).0),
        _ => {
            let labels = options.iter().map(|(_, l)| l.clone()).collect();
            match ctx.ask(|id| ConnectEvent::ChooseLoginKey { request_id: id, keys: labels }).await.map_err(fail)? {
                ConnectResponse::LoginKey { index: Some(i) } if i < options.len() => Ok(options.swap_remove(i).0),
                _ => Err(fail(AppError::Cancelled)),
            }
        }
    }
}

async fn remember_login_key(app: &AppState, plan: &Plan, key: LoginKey) {
    let _ = app
        .mutate(|s| {
            if let Some(h) = plan.host_id.as_deref().and_then(|id| s.hosts.iter_mut().find(|h| h.id == id)) {
                h.login_key = Some(key.clone());
            } else if let Some(p) = plan.profile_id.as_deref().and_then(|id| s.profiles.iter_mut().find(|p| p.id == id)) {
                p.login_key = Some(key.clone());
            }
            Ok(())
        })
        .await;
}

/// Log in with the host's key (file or agent). The key's passphrase is looked up in the
/// password managers first (same entry as the host, typically).
async fn key_login(
    ctx: &Ctx,
    handle: &mut client::Handle<ClientHandler>,
    username: &str,
    plan: &Plan,
    query: &HostQuery,
) -> Result<(AuthResult, LoginKey), Fail> {
    ctx.emit(ConnectEvent::Stage { stage: "key_login".into() });
    let choice = match &plan.login_key {
        Some(k) => k.clone(),
        None => choose_login_key(ctx).await?,
    };
    let (res, to_remember) = match &choice {
        LoginKey::File { path, passphrase_ref } => {
            let (key, used) = load_key(ctx, path, plan, query, passphrase_ref.as_ref()).await?;
            let hash = handle.best_supported_rsa_hash().await.ok().flatten().flatten();
            let r = handle
                .authenticate_publickey(username.to_string(), PrivateKeyWithHashAlg::new(Arc::new(key), hash))
                .await
                .map_err(|e| (format!("Authentication error: {e}"), None))?;
            (r, LoginKey::File { path: path.clone(), passphrase_ref: used.or_else(|| passphrase_ref.clone()) })
        }
        LoginKey::Agent { fingerprint } => (agent_auth(ctx, handle, username, Some(fingerprint)).await?, choice.clone()),
    };
    if res.success() && plan.login_key.as_ref() != Some(&to_remember) {
        remember_login_key(&ctx.app, plan, to_remember.clone()).await;
    }
    Ok((res, to_remember))
}

/// YYYY-MM-DD (UTC) from Unix seconds (civil-from-days, Howard Hinnant).
fn fmt_date(secs: u64) -> String {
    let z = (secs / 86_400) as i64 + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + if m <= 2 { 1 } else { 0 };
    format!("{y:04}-{m:02}-{d:02}")
}

async fn provider_name(app: &AppState, id: &str) -> String {
    app.read(|s| s.provider(id).map(|p| p.name.clone())).await.ok().flatten().unwrap_or_else(|| "password manager".into())
}

#[cfg(test)]
mod summary_tests {
    #[tokio::test]
    async fn the_handshake_limit_waits_for_the_user_only() {
        use std::sync::atomic::{AtomicBool, Ordering};
        use std::time::Duration;
        let limit = Duration::from_millis(500);
        // A server that never speaks.
        let asking = AtomicBool::new(false);
        assert!(super::within_handshake_limit(std::future::pending::<()>(), limit, &asking).await.is_none());
        // The user takes much longer than the limit to check the key.
        asking.store(true, Ordering::SeqCst);
        let slow_user = async {
            tokio::time::sleep(Duration::from_millis(1500)).await;
            asking.store(false, Ordering::SeqCst);
            tokio::time::sleep(Duration::from_millis(100)).await;
            7
        };
        assert_eq!(super::within_handshake_limit(slow_user, limit, &asking).await, Some(7));
    }

    #[test]
    fn date_format() {
        assert_eq!(super::fmt_date(0), "1970-01-01");
        assert_eq!(super::fmt_date(1_795_737_600), "2026-11-27");
    }

    #[test]
    fn a_changed_key_is_replaced_only_over_the_key_the_warning_showed() {
        use crate::model::KnownHostKey;
        let key = |fp: &str| KnownHostKey {
            scope: "c".into(),
            host: "10.0.0.9".into(),
            port: 22,
            algorithm: "ssh-ed25519".into(),
            fingerprint: fp.into(),
            public_key: String::new(),
            added_at: 0,
        };
        let mut s: crate::model::State = serde_json::from_value(serde_json::json!({"schema_version": 1})).unwrap();
        s.known_hosts.push(key("SHA256:old"));
        // Saved key changed meanwhile (not the one the warning showed): refused, kept.
        assert!(super::replace_known_host(&mut s, key("SHA256:new"), "SHA256:other").is_err());
        assert_eq!(s.known_hosts.len(), 1);
        assert_eq!(s.known_hosts[0].fingerprint, "SHA256:old");
        super::replace_known_host(&mut s, key("SHA256:new"), "SHA256:old").unwrap();
        assert_eq!(s.known_hosts.len(), 1, "replaced, not added");
        assert_eq!(s.known_hosts[0].fingerprint, "SHA256:new");
        // Again with the same key: nothing to do.
        super::replace_known_host(&mut s, key("SHA256:new"), "SHA256:old").unwrap();
        assert_eq!(s.known_hosts.len(), 1);
    }

    #[test]
    fn saved_password_only_for_the_server_of_the_session() {
        let mut s: crate::model::State = serde_json::from_value(serde_json::json!({
            "schema_version": 1,
            "profiles": [{"id": "p1", "name": "db", "address": "10.0.0.2", "port": 22, "username": "alice", "auth": {"type": "saved_password"}}]
        }))
        .unwrap();
        s.profile_secrets.insert("p1".into(), crate::model::ProfileSecret { password: "pw-of-10.0.0.2".into() });
        let get = |s: &crate::model::State, a: &str, port: u16, u: &str| super::saved_password_for(s, "p1", a, port, u).map(|p| p.to_string());
        assert_eq!(get(&s, "10.0.0.2", 22, "alice").as_deref(), Some("pw-of-10.0.0.2"));
        // A session opened before the connection was edited to another server or user: not sent.
        assert_eq!(get(&s, "10.0.0.1", 22, "alice"), None);
        assert_eq!(get(&s, "10.0.0.2", 2222, "alice"), None);
        assert_eq!(get(&s, "10.0.0.2", 22, "root"), None);
    }
}

type DynAgent = russh::keys::agent::client::AgentClient<Box<dyn russh::keys::agent::client::AgentStream + Send + Unpin + 'static>>;

pub async fn connect_agent() -> Result<DynAgent, String> {
    tokio::time::timeout(AGENT_TIMEOUT, open_agent()).await.unwrap_or_else(|_| Err("The SSH agent did not answer.".into()))
}

async fn open_agent() -> Result<DynAgent, String> {
    #[cfg(unix)]
    {
        russh::keys::agent::client::AgentClient::connect_env()
            .await
            .map(|a| a.dynamic())
            .map_err(|_| "No SSH agent found (SSH_AUTH_SOCK).".to_string())
    }
    #[cfg(windows)]
    {
        match russh::keys::agent::client::AgentClient::connect_named_pipe(r"\\.\pipe\openssh-ssh-agent").await {
            Ok(a) => Ok(a.dynamic()),
            Err(_) => russh::keys::agent::client::AgentClient::connect_pageant()
                .await
                .map(|a| a.dynamic())
                .map_err(|_| "No SSH agent found (OpenSSH Authentication Agent or Pageant).".to_string()),
        }
    }
}

pub async fn agent_identities() -> Result<Vec<(PublicKey, AgentIdentityView)>, String> {
    let mut agent = connect_agent().await?;
    let ids = tokio::time::timeout(AGENT_TIMEOUT, agent.request_identities())
        .await
        .ok()
        .and_then(Result::ok)
        .ok_or_else(|| "The SSH agent did not answer.".to_string())?;
    Ok(ids
        .into_iter()
        .filter_map(|i| match i {
            russh::keys::agent::AgentIdentity::PublicKey { key, comment } => {
                let view = AgentIdentityView {
                    fingerprint: key.fingerprint(HashAlg::Sha256).to_string(),
                    algorithm: key.algorithm().to_string(),
                    comment,
                };
                Some((key, view))
            }
            _ => None,
        })
        .collect())
}

/// Offer exactly one selected agent identity (no spraying of all keys).
async fn agent_auth(ctx: &Ctx, handle: &mut client::Handle<ClientHandler>, user: &str, fingerprint: Option<&str>) -> Result<AuthResult, Fail> {
    let ids = agent_identities().await.map_err(|m| (m, None))?;
    if ids.is_empty() {
        return Err(("The SSH agent has no identities.".into(), None));
    }
    let key = match fingerprint {
        Some(fp) => ids
            .iter()
            .find(|(_, v)| v.fingerprint == fp)
            .map(|(k, _)| k.clone())
            .ok_or_else(|| ("The selected identity is not loaded in the SSH agent.".to_string(), None))?,
        None if ids.len() == 1 => ids[0].0.clone(),
        None => {
            let views = ids.iter().map(|(_, v)| v.clone()).collect();
            match ctx.ask(|id| ConnectEvent::ChooseAgentIdentity { request_id: id, identities: views }).await.map_err(fail)? {
                ConnectResponse::AgentIdentity { index: Some(i) } if i < ids.len() => ids[i].0.clone(),
                _ => return Err(fail(AppError::Cancelled)),
            }
        }
    };
    let mut agent = connect_agent().await.map_err(|m| (m, None))?;
    let hash = handle.best_supported_rsa_hash().await.ok().flatten().flatten();
    tokio::time::timeout(AGENT_SIGN_TIMEOUT, handle.authenticate_publickey_with(user.to_string(), key, hash, &mut agent))
        .await
        .map_err(|_| ("The SSH agent did not answer.".to_string(), None))?
        .map_err(|_| ("The SSH agent refused or failed to sign.".to_string(), None))
}

/// Keyboard-interactive: every prompt is shown to the user; the selected credential is
/// used for a prompt only if the user explicitly ticks it.
async fn keyboard_interactive(
    ctx: &Ctx,
    handle: &mut client::Handle<ClientHandler>,
    user: &str,
    credential: Option<&Zeroizing<String>>,
) -> Result<bool, Fail> {
    let mut resp = handle
        .authenticate_keyboard_interactive_start(user.to_string(), None)
        .await
        .map_err(|e| (format!("Authentication error: {e}"), None))?;
    for _round in 0..10 {
        match resp {
            KeyboardInteractiveAuthResponse::Success => return Ok(true),
            KeyboardInteractiveAuthResponse::Failure { .. } => return Ok(false),
            KeyboardInteractiveAuthResponse::InfoRequest { name, instructions, prompts } => {
                let answers = if prompts.is_empty() {
                    vec![]
                } else {
                    let views: Vec<KiPrompt> = prompts.iter().map(|p| KiPrompt { prompt: p.prompt.clone(), echo: p.echo }).collect();
                    let n = views.len();
                    let r = ctx
                        .ask(|id| ConnectEvent::KeyboardInteractive {
                            request_id: id,
                            name,
                            instructions,
                            prompts: views,
                            can_use_credential: credential.is_some(),
                        })
                        .await
                        .map_err(fail)?;
                    let ConnectResponse::Keyboard { answers: Some(a) } = r else {
                        return Err(fail(AppError::Cancelled));
                    };
                    if a.len() != n {
                        return Err(("Invalid answers.".into(), None));
                    }
                    a.into_iter()
                        .map(|x| if x.use_credential { credential.map(|c| c.to_string()).unwrap_or_default() } else { x.value })
                        .collect()
                };
                resp = handle
                    .authenticate_keyboard_interactive_respond(answers)
                    .await
                    .map_err(|e| (format!("Authentication error: {e}"), None))?;
            }
        }
    }
    Ok(false)
}

/// What "Become root" knows about the login (no secret).
struct SudoLogin {
    user: String,
    /// Which credential gave the login password (see `login_id`).
    id: String,
    /// sudo rejected that credential's password on this host before: not sent again (D42).
    rejected_before: bool,
    /// Host id or "p:" + manual connection id ("" when neither).
    subject: String,
}

/// An opaque, secret-free name for where the login password came from (D42).
fn login_id(c: &CredentialChoice) -> String {
    match c {
        CredentialChoice::ProviderRef { provider_id, credential_ref } => format!("entry:{provider_id}:{credential_ref}"),
        CredentialChoice::KeyFile { entry: Some(e), .. } | CredentialChoice::Agent { entry: Some(e), .. } => {
            format!("entry:{}:{}", e.provider_id, e.credential_ref)
        }
        CredentialChoice::SavedPassword => "saved".into(),
        _ => "typed".into(),
    }
}

/// How "Become root" ended, for an AI assistant's terminal (D43).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum SudoEnd {
    Root,
    /// Back at the login user's shell.
    NotRoot,
    /// Left to the user (a password or question Cernux does not answer).
    LeftToUser,
    /// The terminal closed or Cernux was locked.
    Interrupted,
}

/// How "Become root" ended in the hidden phase.
enum Elevation {
    Elevated,
    /// sudo/su ended without a root shell.
    Ended,
    /// The terminal is left to the user: status, message, summary, and the bar to show when
    /// the prompt waits for a password Cernux does not send by itself.
    Handover(SudoStatus, String, String, Option<SudoUi>),
    /// The session closed or Cernux was locked meanwhile.
    Interrupted,
}

/// "Become root" (D41, D42): type the chosen command and answer sudo's one-time prompt once,
/// with the learned entry or, when sudo asks for the login user's own password, the login
/// password; everything else is left to the user, with a bar to type an entry on their click.
#[allow(clippy::too_many_arguments)]
async fn run_sudo(
    app: &Arc<AppState>,
    report: &(dyn Fn(SudoStatus, String) + Send + Sync),
    session: &Arc<super::Session>,
    method: SudoMethod,
    src: &SudoSource,
    mut same_password: SamePassword,
    query: &HostQuery,
    login: SudoLogin,
) -> SudoEnd {
    let emit = |status: SudoStatus, message: &str| report(status, message.to_string());
    let cmd = sudo::label(method);
    let p = sudo::plan(method);
    // Locked meanwhile (also between waits): nothing more is typed or sent.
    let epoch = app.epoch();
    let still_unlocked = || app.is_unlocked() && app.epoch() == epoch;
    let (tx, mut rx) = mpsc::unbounded_channel();
    session.set_sudo_watch(Some(super::SudoWatch::new(p.prompt_marker.clone(), p.start_marker.clone(), p.end_marker.clone(), tx)));
    // Wait until the shell is ready (login messages finished, prompt shown) so nothing
    // legitimate is hidden and the user's prompt is known.
    session.wait_prompt(Duration::from_millis(350), Duration::from_secs(10)).await;
    if !still_unlocked() {
        session.set_sudo_watch(None);
        emit(SudoStatus::Cancelled, &format!("Cernux was locked: {cmd} was not typed."));
        return SudoEnd::Interrupted;
    }
    // The user's prompt: if exactly it comes back, the command ended without a root shell.
    let before = session.last_line();
    // The exchange (typed command, sudo prompt) is retained and, on success, removed from the
    // display; otherwise it is shown unchanged.
    session.start_hold();
    // While the exchange is hidden, the user's keys are held back (Ctrl+C / Ctrl+D still go
    // through and cancel the automatic answer).
    session.sudo_input_start();
    let unlocked = || app.sessions.unlocked();
    if session.send(p.command.as_bytes()).await.is_err() {
        session.set_sudo_watch(None);
        session.sudo_input_end();
        session.release_hold(None, b"", unlocked());
        emit(SudoStatus::Failed, &format!("Could not send {cmd}."));
        return SudoEnd::Interrupted;
    }
    let src_desc = match src {
        SudoSource::SamePassword => "login password".to_string(),
        SudoSource::ProviderRef { provider_id, title, .. } => {
            let pname = provider_name(app, provider_id).await;
            match title {
                Some(t) => format!("password from {pname} entry \u{201c}{t}\u{201d}"),
                None => format!("password from {pname}"),
            }
        }
    };
    let bar = |for_user: Option<String>| Some(SudoUi::NeedsPassword { command: cmd.to_string(), for_user });
    let choose = "choose an entry above or type it";
    emit(SudoStatus::Started, &format!("Becoming root with {cmd}..."));
    let mut deadline = tokio::time::Instant::now() + SUDO_TIMEOUT;
    let mut sent = false;
    let mut for_user: Option<String> = None;
    let outcome = loop {
        let now = tokio::time::Instant::now();
        if now >= deadline {
            break Elevation::Handover(
                SudoStatus::NotConfirmed,
                format!("{cmd}: no root shell after a minute. Nothing more will be sent."),
                format!("{cmd} requested; root shell not confirmed"),
                None,
            );
        }
        let sig = tokio::time::timeout((deadline - now).min(SUDO_TICK), rx.recv()).await;
        match sig {
            // The watch was removed: Cernux was locked.
            Ok(None) => break Elevation::Interrupted,
            Ok(Some(SudoSignal::Ended)) => break Elevation::Ended,
            Ok(Some(SudoSignal::PromptSeen)) if sent => {
                // Second prompt => the password was rejected. Never retry automatically, and
                // never send it to this host's sudo again (D42): the login password is marked
                // as rejected, a learned entry is forgotten (if it is still the one saved).
                let mut forgot = false;
                if !login.subject.is_empty() {
                    let (subject, id) = (login.subject.clone(), login.id.clone());
                    match src {
                        SudoSource::SamePassword => {
                            let _ = app.mutate(move |s| Ok(s.sudo_config_mut(&subject)?.login_rejected = Some(id))).await;
                        }
                        SudoSource::ProviderRef { provider_id, credential_ref, .. } => {
                            let (pid, cref) = (provider_id.clone(), credential_ref.clone());
                            forgot = app
                                .mutate(move |s| {
                                    let c = s.sudo_config_mut(&subject)?;
                                    let same = matches!(&c.source, SudoSource::ProviderRef { provider_id, credential_ref, .. } if *provider_id == pid && *credential_ref == cref);
                                    if same {
                                        c.source = SudoSource::SamePassword;
                                    }
                                    Ok(same)
                                })
                                .await
                                .unwrap_or(false);
                        }
                    }
                }
                let forgotten = if forgot { " (no longer used for this host)" } else { "" };
                break Elevation::Handover(
                    SudoStatus::Rejected,
                    format!("sudo rejected the {src_desc}{forgotten}: {choose}."),
                    format!("sudo rejected the {src_desc}"),
                    bar(for_user.clone()),
                );
            }
            Ok(Some(SudoSignal::PromptSeen)) => {
                // Whose password sudo wants (`%p`): root's (rootpw/targetpw) or the login user's.
                for_user = p.prompt_marker.as_deref().and_then(|m| session.held_prompt_user(m));
                let other_user = for_user.as_deref().filter(|u| !sudo::same_user(u, &login.user)).map(str::to_string);
                // Fetching the password may take a while (dialog, KeePassXC confirmation, bw):
                // never longer than sudo itself waits by default (5 minutes).
                let resolve = async {
                    match src {
                        // The learned entry is sent whoever sudo asks for: it was learned on
                        // this host's sudo prompt.
                        SudoSource::ProviderRef { provider_id, credential_ref, .. } => match app.provider(provider_id).await {
                            Ok(p) => p
                                .resolve(credential_ref, query)
                                .await
                                .map(|r| r.password)
                                .map_err(|e| (SudoStatus::Failed, format!("The sudo entry could not be read ({e}): {choose}."))),
                            Err(e) => Err((SudoStatus::Failed, format!("{e} {choose}."))),
                        },
                        SudoSource::SamePassword => match (&other_user, login.rejected_before) {
                            (Some(u), _) => Err((SudoStatus::NotConfirmed, format!("sudo asks for {u}'s password, not the login password: {choose}."))),
                            (None, true) => Err((
                                SudoStatus::NotConfirmed,
                                format!("sudo rejected the login password on this host before: {choose}."),
                            )),
                            // Without a login password (key or agent; in an assistant's terminal, also
                            // one the user typed) the prompt is the user's (D41).
                            (None, false) => same_password.take(app, query, &login.subject, &login.user).await.ok_or((
                                SudoStatus::NotConfirmed,
                                format!("sudo wants a password and Cernux has none: {choose}."),
                            )),
                        },
                    }
                };
                let secret: Result<Zeroizing<String>, (SudoStatus, String)> = tokio::time::timeout(Duration::from_secs(280), resolve)
                    .await
                    .unwrap_or_else(|_| Err((SudoStatus::NotConfirmed, format!("The sudo password was not available in time: {choose}."))));
                // Only answer the prompt if it is still the one waiting: not after Ctrl+C, a sudo
                // timeout or a re-prompt that already went by (the password would otherwise be
                // typed into the shell, echoed and saved in its history).
                let mut ended = false;
                while let Ok(sig) = rx.try_recv() {
                    // A re-prompt still showing is answered once, like the first.
                    ended |= sig == SudoSignal::Ended;
                }
                if ended {
                    break Elevation::Ended;
                }
                let still_waiting =
                    still_unlocked() && !session.sudo_aborted() && p.prompt_marker.as_deref().is_some_and(|m| session.prompt_pending(m));
                let secret = match secret {
                    Ok(_) if !still_waiting => Err((
                        SudoStatus::Cancelled,
                        "The sudo prompt was cancelled or timed out: nothing was sent.".to_string(),
                    )),
                    other => other,
                };
                match secret {
                    Ok(pw) => {
                        let mut line = Zeroizing::new(Vec::with_capacity(pw.len() + 1));
                        line.extend_from_slice(pw.as_bytes());
                        line.push(b'\n');
                        if session.send(&line).await.is_err() {
                            break Elevation::Interrupted;
                        }
                        sent = true;
                        // Answered: the user's keys go to the (root) shell again.
                        session.sudo_input_end();
                        emit(SudoStatus::PasswordSent, "sudo password sent once.");
                        // A slow password manager must not use up the time to see the root shell.
                        deadline = deadline.max(tokio::time::Instant::now() + SUDO_AFTER_SEND);
                    }
                    Err((st, m)) => {
                        let ui = if st == SudoStatus::Cancelled { None } else { bar(for_user.clone()) };
                        break Elevation::Handover(st, m, format!("{cmd}: password left to you"), ui);
                    }
                }
            }
            Err(_) => {
                if session.is_closed() || !session.holding() {
                    // Closed, or the safety valve showed a flood of output.
                    break Elevation::Interrupted;
                }
                match session.held_settled(SUDO_SETTLE, &p.tag) {
                    None | Some(sudo::Settled::Waiting) => {}
                    Some(sudo::Settled::Question(q)) => {
                        break if method == SudoMethod::Su {
                            Elevation::Handover(
                                SudoStatus::NotConfirmed,
                                "su - asks for root's password: choose an entry above or type it.".into(),
                                "su -: root's password typed by you".into(),
                                bar(Some("root".into())),
                            )
                        } else {
                            let ui = if super::looks_like_password_prompt(q.as_bytes()) { bar(None) } else { None };
                            Elevation::Handover(SudoStatus::NotConfirmed, format!("{cmd} asks \"{q}\": answer in the terminal."), format!("{cmd}: \"{q}\" answered by you"), ui)
                        };
                    }
                    // The user's own prompt again (the end marker was not seen, e.g. in tmux).
                    Some(sudo::Settled::Shell(line)) if before.as_deref() == Some(line.as_str()) => break Elevation::Ended,
                    // A prompt, and the markers reach Cernux (so sudo has not ended): root shell.
                    Some(sudo::Settled::Shell(_)) if session.sudo_start_seen() => break Elevation::Elevated,
                    // tmux/screen drop the markers: a changed prompt (clock, exit code) proves
                    // nothing, so no root shell is claimed.
                    Some(sudo::Settled::Shell(_)) => {
                        break Elevation::Handover(
                            SudoStatus::NotConfirmed,
                            format!("{cmd} was typed, but tmux or screen prevents confirming a root shell."),
                            format!("{cmd} requested; root shell not confirmed (tmux/screen)"),
                            None,
                        )
                    }
                }
            }
        }
    };
    drop(same_password);
    let aborted = session.sudo_input_end();
    match outcome {
        Elevation::Elevated => {
            // Hide the exchange: clear the user's prompt line; the root shell's output follows.
            session.release_hold(Some(p.tag.as_bytes()), b"\r\x1b[2K", unlocked());
            session.set_sudo_summary(if sent {
                format!("Elevated with {cmd} ({src_desc}, sent once)")
            } else {
                format!("Elevated with {cmd} (no password needed)")
            });
            session.set_elevated();
            emit(SudoStatus::Elevated, &format!("root shell opened ({cmd})."));
            // The watch stays: it notices the user leaving the root shell (tab badge).
            SudoEnd::Root
        }
        Elevation::Ended => {
            let reason = session.held_failure_reason(&p.start_marker, &p.end_marker, &p.tag);
            session.set_sudo_watch(None);
            session.release_hold(None, b"", unlocked());
            match (aborted, reason) {
                (true, _) => {
                    session.set_sudo_summary(format!("{cmd} cancelled"));
                    emit(SudoStatus::Cancelled, &format!("{cmd} cancelled with Ctrl+C."));
                }
                (false, Some(r)) => {
                    session.set_sudo_summary(format!("{cmd} failed: {r}"));
                    emit(SudoStatus::Failed, &format!("{cmd} did not open a root shell: {r}"));
                }
                (false, None) => {
                    session.set_sudo_summary(format!("{cmd} failed"));
                    emit(SudoStatus::Failed, &format!("{cmd} ended without a root shell."));
                }
            }
            SudoEnd::NotRoot
        }
        Elevation::Handover(status, message, summary, ui) => {
            session.release_hold(None, b"", unlocked());
            session.set_sudo_summary(summary);
            session.set_sudo_ui(ui.clone());
            if ui.is_some() {
                app.attention(Some(&session.id));
            }
            emit(status, &message);
            watch_handover(session.clone(), rx, p.tag, before, cmd, ui);
            SudoEnd::LeftToUser
        }
        Elevation::Interrupted => {
            session.set_sudo_watch(None);
            session.release_hold(None, b"", unlocked());
            if !session.is_closed() {
                session.set_sudo_summary(format!("{cmd} interrupted"));
                emit(SudoStatus::NotConfirmed, &format!("{cmd} interrupted. Nothing more will be sent."));
            }
            SudoEnd::Interrupted
        }
    }
}

/// The login password for sudo: in hand (the connection just got it), or fetched again the way
/// the connection got it (an AI assistant's terminal, D43). Taken once.
enum SamePassword {
    Ready(Option<Zeroizing<String>>),
    Fetch(super::LoginPassword),
}

impl SamePassword {
    async fn take(&mut self, app: &Arc<AppState>, query: &HostQuery, subject: &str, user: &str) -> Option<Zeroizing<String>> {
        match std::mem::replace(self, SamePassword::Ready(None)) {
            SamePassword::Ready(p) => p,
            SamePassword::Fetch(super::LoginPassword::None) => None,
            SamePassword::Fetch(super::LoginPassword::Saved) => saved_password(app, subject, query, user).await,
            SamePassword::Fetch(super::LoginPassword::Entry(e)) => match app.provider(&e.provider_id).await {
                Ok(p) => match p.resolve(&e.credential_ref, query).await {
                    Ok(r) => Some(r.password),
                    // As at login: the copy saved in Cernux when the manager cannot answer now.
                    Err(ResolveError::Unavailable { .. }) => saved_password(app, subject, query, user).await,
                    Err(_) => None,
                },
                Err(_) => saved_password(app, subject, query, user).await,
            },
        }
    }
}

/// The password saved in Cernux for a manual connection ("p:<id>"), only while that connection
/// still goes to the server and user of this session: it may have been edited since the session
/// opened, and the password saved then is another server's.
async fn saved_password(app: &Arc<AppState>, subject: &str, query: &HostQuery, user: &str) -> Option<Zeroizing<String>> {
    let id = subject.strip_prefix("p:")?.to_string();
    let (address, port, user) = (query.address.clone(), query.port, user.to_string());
    app.read(move |s| saved_password_for(s, &id, &address, port, &user)).await.ok().flatten()
}

fn saved_password_for(s: &crate::model::State, id: &str, address: &str, port: u16, user: &str) -> Option<Zeroizing<String>> {
    let p = s.profiles.iter().find(|p| p.id == id)?;
    if !p.address.eq_ignore_ascii_case(address) || p.port != port || p.username != user {
        return None;
    }
    s.profile_secrets.get(id).map(|x| Zeroizing::new(x.password.clone()))
}

/// "Become root" in an AI assistant's terminal (D43), as "Connect as root" does it in the user's
/// tab: the host's method and learned entry, and the login password when sudo asks for it,
/// fetched again the way the connection got it (a password the user typed is not kept: the user
/// answers in that tab, with the bar Cernux shows). Returns how it ended, the command typed, and
/// what happened.
pub(crate) async fn become_root_in(app: &Arc<AppState>, term: &Arc<super::Session>) -> (SudoEnd, &'static str, String) {
    let meta = term.meta.clone();
    let subject = meta.subject.clone();
    let cfg = {
        let subject = subject.clone();
        app.read(move |s| s.sudo_config(&subject).ok().cloned()).await.ok().flatten().unwrap_or_default()
    };
    // A learned entry of a manager no longer allowed for this host is not used.
    let src = match cfg.source {
        SudoSource::ProviderRef { ref provider_id, .. } if !meta.allowed.contains(provider_id) => SudoSource::SamePassword,
        other => other,
    };
    let login = SudoLogin {
        user: term.summary().user,
        rejected_before: cfg.login_rejected.as_deref() == Some(meta.login_id.as_str()),
        id: meta.login_id.clone(),
        subject,
    };
    let query = HostQuery { address: meta.address.clone(), port: meta.port };
    let last = std::sync::Mutex::new((SudoStatus::Started, String::new()));
    let report = |status: SudoStatus, message: String| *last.lock().unwrap_or_else(|e| e.into_inner()) = (status, message);
    let end = run_sudo(app, &report, term, cfg.method, &src, SamePassword::Fetch(meta.login_pw.clone()), &query, login).await;
    let (_, message) = last.into_inner().unwrap_or_else(|e| e.into_inner());
    (end, sudo::label(cfg.method), message)
}

/// The command "Become root" types for a host ("sudo -i", "sudo su -"...), as shown to the user.
pub(crate) async fn root_command(app: &Arc<AppState>, subject: &str) -> &'static str {
    let subject = subject.to_string();
    let method = app.read(move |s| s.sudo_config(&subject).map(|c| c.method).ok()).await.ok().flatten().unwrap_or_default();
    sudo::label(method)
}

/// The terminal was left to the user (password or question Cernux does not answer): recognise
/// the root shell they open, until sudo's own password timeout, and offer to remember the
/// password-manager entry they chose for it (D42). Never sends anything.
fn watch_handover(
    session: Arc<super::Session>,
    mut rx: mpsc::UnboundedReceiver<SudoSignal>,
    tag: String,
    before: Option<String>,
    cmd: &'static str,
    bar: Option<SudoUi>,
) {
    tokio::spawn(async move {
        let since = std::time::Instant::now();
        let deadline = tokio::time::Instant::now() + SUDO_HANDOVER_WATCH;
        let stop = |s: &super::Session| {
            s.set_sudo_watch(None);
            s.set_sudo_ui(None);
            s.set_sudo_typed(None);
        };
        loop {
            match tokio::time::timeout(SUDO_TICK, rx.recv()).await {
                // Ended without a root shell (the watch removed itself), or Cernux was locked.
                Ok(Some(SudoSignal::Ended)) | Ok(None) => {
                    session.set_sudo_ui(None);
                    session.set_sudo_typed(None);
                    return;
                }
                // Asked again: what the user typed was wrong; the bar comes back.
                Ok(Some(SudoSignal::PromptSeen)) => {
                    session.set_sudo_typed(None);
                    session.set_sudo_ui(bar.clone());
                }
                Err(_) => {}
            }
            if session.is_closed() || tokio::time::Instant::now() >= deadline {
                stop(&session);
                return;
            }
            if let Some(sudo::Settled::Shell(line)) = session.visible_settled(SUDO_SETTLE, since, &tag) {
                if before.as_deref() == Some(line.as_str()) || !session.sudo_start_seen() {
                    // Back at the user's prompt, or markers hidden (tmux/screen): nothing claimed.
                    stop(&session);
                    return;
                }
                let typed = session.take_sudo_typed();
                session.set_sudo_summary(match &typed {
                    Some(t) => format!("Elevated with {cmd} (password from entry \u{201c}{}\u{201d}, chosen by you)", t.title),
                    None => format!("Elevated with {cmd} (password typed by you)"),
                });
                session.set_elevated();
                // The watch stays: it notices the user leaving the root shell.
                session.set_sudo_ui(match typed {
                    // su - always asks with a generic prompt: never answered automatically (D08).
                    Some(t) if cmd != sudo::label(SudoMethod::Su) && !session.meta.subject.is_empty() => Some(SudoUi::Remember {
                        command: cmd.to_string(),
                        provider_id: t.provider_id,
                        credential_ref: t.credential_ref,
                        title: t.title,
                    }),
                    _ => None,
                });
                return;
            }
        }
    });
}


#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::AsyncWriteExt;

    #[test]
    fn greeting_lines() {
        assert!(greeting_seen(b"SSH-2.0-OpenSSH_9.9\r\n"));
        assert!(greeting_seen(b"SSH-"), "the start of the line is enough");
        assert!(greeting_seen(b"Welcome\r\nSSH-2.0-x\r\n"), "other lines may come first");
        assert!(!greeting_seen(b"HTTP/1.1 400 Bad Request\r\n"));
        assert!(!greeting_seen(b"SS"));
    }

    /// A local port in each state a server waited for can be in.
    #[tokio::test]
    async fn probe_waits_for_an_ssh_greeting() {
        // An SSH server: answers.
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = l.local_addr().unwrap().port();
        tokio::spawn(async move {
            let (mut c, _) = l.accept().await.unwrap();
            let _ = c.write_all(b"SSH-2.0-Test\r\n").await;
            tokio::time::sleep(Duration::from_secs(1)).await;
        });
        assert_eq!(probe("127.0.0.1", port).await, Ok(()));
        // Accepted and closed at once (a forwarded port with nothing behind it, a server starting).
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = l.local_addr().unwrap().port();
        tokio::spawn(async move {
            let (c, _) = l.accept().await.unwrap();
            drop(c);
        });
        let e = probe("127.0.0.1", port).await.unwrap_err();
        assert!(e.contains("no SSH server answered"), "{e}");
        // Another program on the port.
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = l.local_addr().unwrap().port();
        tokio::spawn(async move {
            let (mut c, _) = l.accept().await.unwrap();
            let _ = c.write_all(b"220 smtp ready\r\n").await;
        });
        assert!(probe("127.0.0.1", port).await.is_err());
        // Nothing listening.
        let port = {
            let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
            l.local_addr().unwrap().port()
        };
        assert_eq!(probe("127.0.0.1", port).await, Err("Could not connect: connection refused".into()));
    }

    /// russh 0.67 no longer offers the large fixed groups by default: servers that only have those
    /// must still be reachable.
    #[test]
    fn large_dh_groups_are_still_offered() {
        let pref = host_key_preference(None);
        let kex: Vec<&str> = pref.kex.iter().map(|k| k.as_ref()).filter(|k| k.starts_with("diffie-hellman-")).collect();
        assert_eq!(
            kex,
            [
                "diffie-hellman-group-exchange-sha256",
                "diffie-hellman-group18-sha512",
                "diffie-hellman-group17-sha512",
                "diffie-hellman-group16-sha512",
                "diffie-hellman-group15-sha512",
                "diffie-hellman-group14-sha256",
            ]
        );
    }

    #[test]
    fn handshake_ends_that_mean_not_there_yet() {
        assert!(handshake_cut(&russh::Error::Disconnect));
        assert!(handshake_cut(&russh::Error::IO(std::io::Error::from(std::io::ErrorKind::ConnectionReset))));
        assert!(!handshake_cut(&russh::Error::Version), "a server that answers otherwise is not waited for");
        assert!(!handshake_cut(&russh::Error::KexInit));
    }
}
