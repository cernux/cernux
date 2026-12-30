//! Local data model (spec §8). Everything here lives only inside the encrypted vault.
//!
//! Never stored: master passwords, SSH/sudo passwords, key passphrases, private keys,
//! provider session keys (BW_SESSION) or access tokens.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::error::{AppError, AppResult};
use crate::secret::Sensitive;

pub const SCHEMA_VERSION: u32 = 1;

pub fn now_secs() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

pub fn new_id() -> String {
    uuid::Uuid::new_v4().to_string()
}

/// The user's home folder: on Windows the profile folder (a HOME set by Git or MSYS can point
/// elsewhere), on other systems HOME.
pub fn home_dir() -> Option<std::path::PathBuf> {
    let (first, then) = if cfg!(windows) { ("USERPROFILE", "HOME") } else { ("HOME", "USERPROFILE") };
    std::env::var_os(first).or_else(|| std::env::var_os(then)).filter(|h| !h.is_empty()).map(std::path::PathBuf::from)
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct State {
    pub schema_version: u32,
    #[serde(default)]
    pub contexts: Vec<Context>,
    #[serde(default)]
    pub inventories: Vec<Inventory>,
    #[serde(default)]
    pub hosts: Vec<Host>,
    #[serde(default)]
    pub providers: Vec<ProviderInstance>,
    /// Authentication material, kept logically separate from associations (spec §8).
    #[serde(default)]
    pub provider_secrets: BTreeMap<String, ProviderSecret>,
    #[serde(default)]
    pub profiles: Vec<Profile>,
    #[serde(default)]
    pub known_hosts: Vec<KnownHostKey>,
    #[serde(default)]
    pub settings: Settings,
    /// Recently connected sidebar items, most recent first (host id or "p:" + manual connection
    /// id; references only). Shown as "Recent".
    #[serde(default)]
    pub recent: Vec<String>,
    /// Collapsed sidebar groups (list ids, "__manual", "__recent"; references only). Kept here
    /// (not in WebView storage) so the choice is written to disk immediately and is part of
    /// backups.
    #[serde(default)]
    pub collapsed: Vec<String>,
    /// "Separate windows" mode: every terminal in its own window, the main window shows only the
    /// sidebar.
    #[serde(default)]
    pub window_mode: bool,
    /// Last folders shown in the SFTP window, per host / manual connection ("p:" + id).
    #[serde(default)]
    pub sftp_paths: BTreeMap<String, SftpPaths>,
    /// SSH passwords the user chose to save in Cernux (D34, owner decision), per manual
    /// connection id. Never sent to the UI; left out of backups without credentials.
    #[serde(default)]
    pub profile_secrets: BTreeMap<String, ProfileSecret>,
    /// API tokens of the live sources (Zabbix, Proxmox VE), per source id (D38). Never sent to
    /// the UI; left out of backups without credentials.
    #[serde(default)]
    pub source_secrets: BTreeMap<String, Sensitive>,
    /// AI assistants registered to use the sessions through the MCP server (D43).
    #[serde(default)]
    pub ai_clients: Vec<AiClient>,
    /// Their access keys, per assistant id (D43). Only shown in the assistant's setup
    /// instructions; left out of backups without credentials.
    #[serde(default)]
    pub ai_secrets: BTreeMap<String, Sensitive>,
    /// SSH tunnels (local port forwarding, D52).
    #[serde(default)]
    pub tunnels: Vec<Tunnel>,
}

pub const MAX_TUNNELS: usize = 200;

/// A local port of this computer (127.0.0.1 only) that leads, through a server, to an address
/// that server can reach (`ssh -L`, D52).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Tunnel {
    pub id: String,
    /// Empty: shown by its destination.
    #[serde(default)]
    pub name: String,
    /// The server it goes through: a host id, or "p:" + manual connection id.
    pub target: String,
    /// As the server sees it (`localhost` is the server itself).
    pub dest_host: String,
    pub dest_port: u16,
    pub local_port: u16,
    /// Started when Cernux starts, once the vault is unlocked.
    #[serde(default)]
    pub autostart: bool,
}

impl Tunnel {
    pub fn label(&self) -> String {
        if self.name.is_empty() {
            format!("{}:{}", self.dest_host, self.dest_port)
        } else {
            self.name.clone()
        }
    }

    /// The same server and ports (a running one can go on).
    pub fn same_route(&self, o: &Tunnel) -> bool {
        self.target == o.target && self.dest_host == o.dest_host && self.dest_port == o.dest_port && self.local_port == o.local_port
    }

    pub fn validate(&self) -> AppResult<()> {
        if self.dest_port == 0 || self.local_port == 0 {
            return Err(AppError::invalid("The port must be a number from 1 to 65535."));
        }
        if clean_dest_host(&self.dest_host)? != self.dest_host {
            return Err(AppError::invalid("Invalid destination address."));
        }
        Ok(())
    }
}

/// The destination of a tunnel: a name or IP address the server resolves (names such as `db_1`
/// included). An IPv6 address may come in brackets.
pub fn clean_dest_host(h: &str) -> AppResult<String> {
    let t = h.trim();
    let t = t.strip_prefix('[').and_then(|x| x.strip_suffix(']')).unwrap_or(t);
    let named = t.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_'));
    if t.is_empty() || t.len() > 253 || t.starts_with('-') || !(named || t.parse::<std::net::Ipv6Addr>().is_ok()) {
        return Err(AppError::invalid("Invalid destination address: a name or an IP address, without the port."));
    }
    Ok(t.to_string())
}

#[derive(Clone, Serialize, Deserialize, Default)]
pub struct ProfileSecret {
    pub password: String,
}

impl std::fmt::Debug for ProfileSecret {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("ProfileSecret(***)")
    }
}

impl Drop for ProfileSecret {
    fn drop(&mut self) {
        use zeroize::Zeroize;
        self.password.zeroize();
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct SftpPaths {
    #[serde(default)]
    pub local: Option<String>,
    #[serde(default)]
    pub remote: Option<String>,
    /// Folders worked in (a file selected, copied from/to, path typed, changed), most recent
    /// first, at most MAX_SFTP_RECENT per side.
    #[serde(default)]
    pub recent_local: Vec<String>,
    #[serde(default)]
    pub recent_remote: Vec<String>,
}

pub const MAX_SFTP_RECENT: usize = 10;

pub const MAX_RECENT: usize = 8;

impl State {
    /// Cernux listens for AI assistants (D43) while at least one is registered and On.
    pub fn ai_wanted(&self) -> bool {
        self.ai_clients.iter().any(|c| c.enabled)
    }

    /// Put a sidebar item first in "Recent".
    pub fn mark_recent(&mut self, subject: &str) {
        if subject.is_empty() {
            return;
        }
        self.recent.retain(|r| r != subject);
        self.recent.insert(0, subject.to_string());
        self.recent.truncate(MAX_RECENT);
    }

    pub fn new_default() -> State {
        State {
            schema_version: SCHEMA_VERSION,
            contexts: vec![],
            inventories: vec![],
            hosts: vec![],
            providers: vec![],
            provider_secrets: BTreeMap::new(),
            profiles: vec![],
            known_hosts: vec![],
            settings: Settings::default(),
            recent: vec![],
            collapsed: vec![],
            window_mode: false,
            sftp_paths: BTreeMap::new(),
            profile_secrets: BTreeMap::new(),
            source_secrets: BTreeMap::new(),
            ai_clients: vec![],
            ai_secrets: BTreeMap::new(),
            tunnels: vec![],
        }
    }

    pub fn from_json(bytes: &[u8]) -> AppResult<State> {
        let v: serde_json::Value = serde_json::from_slice(bytes).map_err(|_| AppError::Integrity)?;
        let ver = v.get("schema_version").and_then(|x| x.as_u64()).ok_or(AppError::Integrity)?;
        if ver > SCHEMA_VERSION as u64 {
            return Err(AppError::Other(
                "This vault was written by a newer version of Cernux.".into(),
            ));
        }
        // Future migrations go here (ver < SCHEMA_VERSION), each tested.
        let mut st: State = serde_json::from_value(v).map_err(|_| AppError::Integrity)?;
        st.providers.iter_mut().for_each(ProviderInstance::normalize);
        Ok(st)
    }

    /// Each id names one thing. A crafted backup could give two the same: credentials would be
    /// kept because of one of them, and used with the other (the first one found).
    pub fn check_ids(&self) -> AppResult<()> {
        fn unique<'a>(ids: impl Iterator<Item = &'a String>) -> bool {
            let mut seen = std::collections::HashSet::new();
            ids.into_iter().all(|x| seen.insert(x))
        }
        let ok = unique(self.contexts.iter().map(|x| &x.id))
            && unique(self.inventories.iter().map(|x| &x.id))
            && unique(self.inventories.iter().flat_map(|i| i.live_sources.iter()).map(|x| &x.id))
            && unique(self.hosts.iter().map(|x| &x.id))
            && unique(self.providers.iter().map(|x| &x.id))
            && unique(self.profiles.iter().map(|x| &x.id))
            && unique(self.ai_clients.iter().map(|x| &x.id))
            && unique(self.tunnels.iter().map(|x| &x.id))
            // "p:" + id is how a manual connection is named where hosts are too.
            && !self.hosts.iter().any(|h| h.id.starts_with("p:"));
        // A backup must not bring a tunnel the editor would refuse.
        self.tunnels.iter().try_for_each(Tunnel::validate)?;
        if ok {
            Ok(())
        } else {
            Err(AppError::invalid("This backup is damaged or was changed: two of its items have the same id. Nothing was restored."))
        }
    }

    pub fn context(&self, id: &str) -> Option<&Context> {
        self.contexts.iter().find(|c| c.id == id)
    }
    pub fn host(&self, id: &str) -> AppResult<&Host> {
        self.hosts.iter().find(|h| h.id == id).ok_or_else(|| AppError::NotFound("host".into()))
    }
    pub fn host_mut(&mut self, id: &str) -> AppResult<&mut Host> {
        self.hosts.iter_mut().find(|h| h.id == id).ok_or_else(|| AppError::NotFound("host".into()))
    }
    pub fn profile(&self, id: &str) -> AppResult<&Profile> {
        self.profiles.iter().find(|p| p.id == id).ok_or_else(|| AppError::NotFound("profile".into()))
    }
    pub fn tunnel(&self, id: &str) -> AppResult<&Tunnel> {
        self.tunnels.iter().find(|t| t.id == id).ok_or_else(crate::tunnels::not_found)
    }
    /// The name shown for a host (id) or manual connection ("p:" + id); None: it does not exist.
    pub fn subject_name(&self, subject: &str) -> Option<String> {
        match subject.strip_prefix("p:") {
            Some(id) => self.profile(id).ok().map(|p| p.name.clone()),
            None => self.host(subject).ok().map(|h| h.label.clone().or(h.hostname.clone()).unwrap_or_else(|| h.address.clone())),
        }
    }
    /// The "Become root" settings of a session's subject: a host id, or "p:" + manual
    /// connection id.
    pub fn sudo_config(&self, subject: &str) -> AppResult<&SudoConfig> {
        match subject.strip_prefix("p:") {
            Some(id) => Ok(&self.profile(id)?.sudo),
            None => Ok(&self.host(subject)?.sudo),
        }
    }
    pub fn sudo_config_mut(&mut self, subject: &str) -> AppResult<&mut SudoConfig> {
        match subject.strip_prefix("p:") {
            Some(id) => Ok(&mut self.profiles.iter_mut().find(|p| p.id == id).ok_or_else(|| AppError::NotFound("profile".into()))?.sudo),
            None => Ok(&mut self.host_mut(subject)?.sudo),
        }
    }
    /// What the AI assistant `ai` may do in the sessions of a subject (host id, or "p:" +
    /// manual connection id); the default ("ask") when nothing was chosen for it.
    pub fn ai_config(&self, subject: &str, ai: &str) -> AppResult<AiConfig> {
        let m = match subject.strip_prefix("p:") {
            Some(id) => &self.profile(id)?.ai,
            None => &self.host(subject)?.ai,
        };
        Ok(m.get(ai).copied().unwrap_or_default())
    }
    pub fn set_ai_config(&mut self, subject: &str, ai: &str, cfg: AiConfig) -> AppResult<()> {
        let m = match subject.strip_prefix("p:") {
            Some(id) => &mut self.profiles.iter_mut().find(|p| p.id == id).ok_or_else(|| AppError::NotFound("profile".into()))?.ai,
            None => &mut self.host_mut(subject)?.ai,
        };
        if cfg == AiConfig::default() {
            m.remove(ai);
        } else {
            m.insert(ai.to_string(), cfg);
        }
        Ok(())
    }
    /// Forget the settings of assistants no longer registered.
    pub fn prune_ai_configs(&mut self) {
        let ids: std::collections::HashSet<String> = self.ai_clients.iter().map(|c| c.id.clone()).collect();
        for h in &mut self.hosts {
            h.ai.retain(|k, _| ids.contains(k));
        }
        for p in &mut self.profiles {
            p.ai.retain(|k, _| ids.contains(k));
        }
        self.ai_secrets.retain(|k, _| ids.contains(k));
    }
    pub fn provider(&self, id: &str) -> Option<&ProviderInstance> {
        self.providers.iter().find(|p| p.id == id)
    }

    /// Providers a context may query. Never silently widened: `None` means
    /// "all configured" and is shown as such in the UI; a context that no longer exists allows
    /// none (its limits must not turn into "all").
    pub fn allowed_providers(&self, context_id: Option<&str>) -> Vec<String> {
        let enabled = self.providers.iter().filter(|p| p.enabled).map(|p| p.id.clone());
        let Some(id) = context_id else { return enabled.collect() };
        match self.context(id).map(|c| c.allowed_providers.clone()) {
            None => Vec::new(),
            Some(Some(list)) => enabled.filter(|id| list.contains(id)).collect(),
            Some(None) => enabled.collect(),
        }
    }

    pub fn known_host(&self, scope: &str, host: &str, port: u16) -> Option<&KnownHostKey> {
        self.known_hosts.iter().find(|k| k.scope == scope && k.host == host && k.port == port)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Context {
    pub id: String,
    pub name: String,
    /// `None` = all configured providers; `Some(list)` = restricted scope.
    pub allowed_providers: Option<Vec<String>>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Inventory {
    pub id: String,
    pub context_id: String,
    pub name: String,
    /// Original file names (display; the file is never written to).
    #[serde(default)]
    pub sources: Vec<String>,
    pub created_at: u64,
    pub updated_at: u64,
    /// Files imported by path, kept in sync (path stored encrypted, spec section 3.2).
    #[serde(default)]
    pub source_files: Vec<SourceFile>,
    /// Addresses kept although no source file lists them (pasted text, or kept on review).
    #[serde(default)]
    pub kept: Vec<String>,
    /// Servers that list hosts through their API, kept in sync (Zabbix, Proxmox VE; D38).
    #[serde(default)]
    pub live_sources: Vec<LiveSource>,
}

impl Inventory {
    /// For the interface: no address lists (it gets the counts); `has_token` per live source.
    pub fn view(&self, has_token: impl Fn(&str) -> bool) -> Inventory {
        Inventory {
            id: self.id.clone(),
            context_id: self.context_id.clone(),
            name: self.name.clone(),
            sources: self.sources.clone(),
            created_at: self.created_at,
            updated_at: self.updated_at,
            source_files: self
                .source_files
                .iter()
                .map(|f| SourceFile {
                    id: f.id.clone(),
                    path: f.path.clone(),
                    name: f.name.clone(),
                    addresses: Vec::new(),
                    last_sync: f.last_sync,
                    mtime: f.mtime,
                    size: f.size,
                    error: f.error.clone(),
                    ip_count: f.ip_count,
                })
                .collect(),
            kept: Vec::new(),
            live_sources: self.live_sources.iter().map(|l| l.view(has_token(&l.id))).collect(),
        }
    }

    /// Every address a synced source (file or server) currently lists.
    pub fn listed_addresses(&self) -> impl Iterator<Item = &String> {
        self.source_files.iter().flat_map(|f| f.addresses.iter()).chain(self.live_sources.iter().flat_map(|l| l.addresses.iter()))
    }

    /// Hosts can only go "missing" in a list fed by at least one synced source.
    pub fn has_synced_sources(&self) -> bool {
        !self.source_files.is_empty() || !self.live_sources.is_empty()
    }
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum LiveSourceKind {
    Zabbix,
    Proxmox,
}

/// A server whose API lists hosts (D38). The API token is kept in `State::source_secrets`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct LiveSource {
    pub id: String,
    pub kind: LiveSourceKind,
    /// Display name, e.g. "Zabbix production".
    pub name: String,
    /// Zabbix: the frontend address (".../zabbix" or ".../api_jsonrpc.php").
    /// Proxmox VE: "https://pve.example.test:8006".
    pub url: String,
    /// Proxmox VE: API token id "user@realm!tokenname" (the secret is in `source_secrets`).
    #[serde(default)]
    pub token_id: Option<String>,
    /// Zabbix: host group names; Proxmox VE: tags or "pool:name". Empty = everything visible.
    #[serde(default)]
    pub filter: Vec<String>,
    /// CA certificate file (PEM or DER) of a private certificate authority.
    #[serde(default)]
    pub ca_cert_path: Option<String>,
    /// SHA-256 of the server certificate the user confirmed (self-signed servers), hex.
    #[serde(default)]
    pub cert_sha256: Option<String>,
    /// Minutes between automatic syncs while Cernux is unlocked; 0 = only on request.
    #[serde(default = "default_sync_minutes")]
    pub sync_minutes: u32,
    /// Addresses listed at the last successful sync.
    #[serde(default)]
    pub addresses: Vec<String>,
    /// Name of each address in the source (Zabbix visible name, Proxmox VM name).
    #[serde(default)]
    pub names: BTreeMap<String, String>,
    #[serde(default)]
    pub last_sync: u64,
    /// Last problem (unreachable, token refused...), shown in Settings.
    #[serde(default)]
    pub error: Option<String>,
    #[serde(default)]
    pub ip_count: usize,
    /// Machines the source lists without a usable address (no IP, guest agent not running...).
    #[serde(default)]
    pub skipped: usize,
    /// An API token is stored for this source (computed for the UI, never the token itself).
    #[serde(default)]
    pub has_token: bool,
    /// Proxmox VE: last address of each guest it lists ("qemu/100/web01" -> address), kept while the
    /// guest is still listed but shows no address (stopped with DHCP, agent not answering).
    #[serde(default)]
    pub known: BTreeMap<String, String>,
}

pub fn default_sync_minutes() -> u32 {
    30
}

impl LiveSource {
    /// For the interface: everything but the address lists (it gets the counts).
    pub fn view(&self, has_token: bool) -> LiveSource {
        LiveSource {
            id: self.id.clone(),
            kind: self.kind.clone(),
            name: self.name.clone(),
            url: self.url.clone(),
            token_id: self.token_id.clone(),
            filter: self.filter.clone(),
            ca_cert_path: self.ca_cert_path.clone(),
            cert_sha256: self.cert_sha256.clone(),
            sync_minutes: self.sync_minutes,
            addresses: Vec::new(),
            names: BTreeMap::new(),
            last_sync: self.last_sync,
            error: self.error.clone(),
            ip_count: self.ip_count,
            skipped: self.skipped,
            has_token,
            known: BTreeMap::new(),
        }
    }

    /// The token belongs to this exact server: a change of address, token id or trust settings
    /// must not carry it over (it would be sent to another server).
    pub fn same_secret_scope(&self, o: &LiveSource) -> bool {
        self.kind == o.kind && self.url == o.url && self.token_id == o.token_id && self.ca_cert_path == o.ca_cert_path && self.cert_sha256 == o.cert_sha256
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct SourceFile {
    pub id: String,
    pub path: String,
    pub name: String,
    /// Usable addresses found at the last sync (what "IPs from this file" counts).
    #[serde(default)]
    pub addresses: Vec<String>,
    pub last_sync: u64,
    /// File modification time and size at the last sync (change detection).
    #[serde(default)]
    pub mtime: u64,
    #[serde(default)]
    pub size: u64,
    /// Last problem reading the file (e.g. not found), shown in Settings.
    #[serde(default)]
    pub error: Option<String>,
    /// Number of usable addresses at the last sync (the UI does not receive `addresses`).
    #[serde(default)]
    pub ip_count: usize,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum AssociationStatus {
    /// Returned by a provider search for this host, not yet chosen by the user.
    Found,
    /// Chosen/confirmed by the user for this host.
    Confirmed,
    /// Provider answered authoritatively that the reference no longer exists.
    Stale,
    /// Reference exists but no longer matches this host -> needs reconfirmation.
    NotMatching,
    /// Provider instance was removed from configuration.
    ProviderRemoved,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Association {
    pub provider_instance_id: String,
    /// Opaque reference (entry UUID / item id). Never a secret.
    pub credential_ref: String,
    pub status: AssociationStatus,
    pub last_verified_at: Option<u64>,
}

impl Association {
    pub fn is_usable(&self) -> bool {
        matches!(self.status, AssociationStatus::Found | AssociationStatus::Confirmed)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct CredentialRef {
    pub provider_id: String,
    pub credential_ref: String,
}

/// Which password answers sudo's one-time prompt, only when sudo asks for one (D08, D41).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum SudoSource {
    /// The password of the login credential (the entry chosen with a key included). Without
    /// one, or when sudo rejects it, the prompt is left to the user. "manual" (until 0.2.2) and
    /// "no_password" (0.2.2) are read as this since 0.2.3: the choice was removed (D41).
    #[default]
    #[serde(alias = "manual", alias = "no_password")]
    SamePassword,
    /// A password-manager entry for sudo, learned when the user chose it for this host's sudo
    /// prompt and the root shell opened (D42). Only a reference; `title` is for display.
    ProviderRef {
        provider_id: String,
        credential_ref: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        title: Option<String>,
    },
}

/// How to become root, typed in the shell like the user would (D41).
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "snake_case")]
pub enum SudoMethod {
    /// `sudo -i`: root login shell.
    #[default]
    SudoI,
    /// `sudo -s`: root shell in the current folder.
    SudoS,
    /// `sudo su -`: for sudo rules that allow only `su`.
    SudoSu,
    /// `su -`: root's password, typed by the user (never answered automatically).
    Su,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, Default)]
pub struct SudoConfig {
    /// Opt-in. Never elevate by default (spec §6.3).
    pub enabled: bool,
    #[serde(default)]
    pub source: SudoSource,
    #[serde(default)]
    pub method: SudoMethod,
    /// sudo rejected the login password of this credential (an opaque reference such as
    /// "entry:<manager>:<ref>", "typed", "saved"; never a secret): it is not sent again
    /// automatically for this host (D42).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub login_rejected: Option<String>,
}

/// What one AI assistant (through Cernux's MCP server) may do in this host's sessions (D43).
/// While it is "Ask me", the first access to each session asks the user (the answer is saved
/// here); otherwise these settings apply at once (D43).
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "snake_case")]
pub enum AiAccess {
    /// Not decided yet: asked at the first access to each session.
    #[default]
    Ask,
    /// Hidden from this assistant.
    Forbidden,
    /// Each command in the assistant's terminal is approved in Cernux.
    Approve,
    /// Commands in the assistant's terminal run without approval (after the per-session consent).
    Free,
}

/// Which program an AI assistant is (only its setup instructions depend on it).
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum AiKind {
    ClaudeCode,
    ClaudeDesktop,
    Cursor,
    VsCode,
    GeminiCli,
    Codex,
    Other,
}

/// An AI assistant registered to use the sessions (D43). Its access key is in
/// `State::ai_secrets`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct AiClient {
    pub id: String,
    /// Shown in the bars, on its terminal tab and in the host settings.
    pub name: String,
    pub kind: AiKind,
    #[serde(default = "yes")]
    pub enabled: bool,
}

fn yes() -> bool {
    true
}

/// Access to the user's own terminal tab (writing is always approved, command by command).
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "snake_case")]
pub enum AiTab {
    #[default]
    None,
    Read,
    ReadWrite,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Default)]
pub struct AiConfig {
    #[serde(default)]
    pub access: AiAccess,
    #[serde(default)]
    pub tab: AiTab,
    /// Its terminal opens as root, with the host's "Become root" method and entry (the
    /// assistant never sees the password). Otherwise it asks for root with `become_root`,
    /// always approved by the user.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub root: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Host {
    pub id: String,
    pub context_id: String,
    /// Normalized IP address (RFC 5952 for IPv6) or manually entered hostname.
    pub address: String,
    pub port: u16,
    #[serde(default)]
    pub hostname: Option<String>,
    #[serde(default)]
    pub label: Option<String>,
    #[serde(default)]
    pub username: Option<String>,
    #[serde(default)]
    pub inventory_ids: Vec<String>,
    #[serde(default)]
    pub associations: Vec<Association>,
    #[serde(default)]
    pub preferred_reference: Option<CredentialRef>,
    #[serde(default)]
    pub sudo: SudoConfig,
    /// Key used to log in when the server only accepts public keys (the password-manager
    /// entry is then used for sudo). Remembered after the first successful login.
    #[serde(default)]
    pub login_key: Option<LoginKey>,
    /// Title of the password-manager entry last used for this host (display only).
    #[serde(default)]
    pub entry_title: Option<String>,
    /// No longer present in any synced source file of its inventories (awaiting review).
    #[serde(default)]
    pub missing: bool,
    /// What each registered AI assistant may do here (assistant id -> settings; D43).
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub ai: BTreeMap<String, AiConfig>,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ProviderKind {
    /// KeePassXC via its local browser-integration protocol.
    Keepassxc,
    /// KeePass 2.x with the KeePassNatMsg plugin (same protocol, different endpoint).
    Keepass2Natmsg,
    /// Bitwarden / Vaultwarden via the official `bw` CLI.
    Bitwarden,
    /// 1Password via the official `op` CLI and its desktop app integration (D39).
    Onepassword,
    /// Passbolt via the official `passbolt` CLI (go-passbolt-cli) (D39).
    Passbolt,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ProviderInstance {
    pub id: String,
    pub kind: ProviderKind,
    pub name: String,
    pub enabled: bool,
    /// KeePass: optional socket/pipe override. Bitwarden: unused.
    #[serde(default)]
    pub endpoint: Option<String>,
    /// Bitwarden/Vaultwarden server URL (None = official cloud default of the CLI).
    #[serde(default)]
    pub server_url: Option<String>,
    /// Path to the `bw` executable (None = search PATH).
    #[serde(default)]
    pub cli_path: Option<String>,
    /// Bitwarden: PEM file with the CA that signed a self-hosted server certificate.
    #[serde(default)]
    pub ca_cert_path: Option<String>,
    /// Bitwarden: also trust CAs installed in the operating system store.
    #[serde(default = "default_true")]
    pub use_system_ca: bool,
    /// Bitwarden: opt-in, store the master password encrypted in the app vault (D18).
    #[serde(default)]
    pub remember_master_password: bool,
    /// 1Password: account to use (sign-in address, email or ID); None = the CLI's default.
    #[serde(default)]
    pub account: Option<String>,
    /// 1Password: only search this vault; None = every vault of the account.
    #[serde(default)]
    pub vault: Option<String>,
    /// Passbolt: the user's OpenPGP private key file (path only; the key is never copied).
    #[serde(default)]
    pub key_path: Option<String>,
}

impl ProviderInstance {
    /// Stored credentials (API key, remembered master password, KeePassXC pairing) belong to this
    /// exact server / executable / CA / socket: any change must not carry them over (a different
    /// server or program would receive them).
    pub fn same_secret_scope(&self, o: &ProviderInstance) -> bool {
        self.kind == o.kind
            && self.endpoint == o.endpoint
            && self.server_url == o.server_url
            && self.cli_path == o.cli_path
            && self.ca_cert_path == o.ca_cert_path
            && self.use_system_ca == o.use_system_ca
            && self.account == o.account
            && self.key_path == o.key_path
    }

    /// A new, empty configuration of this kind (tests).
    #[cfg(test)]
    pub fn new_kind(kind: ProviderKind, name: &str) -> ProviderInstance {
        ProviderInstance {
            id: new_id(),
            kind,
            name: name.to_string(),
            enabled: true,
            endpoint: None,
            server_url: None,
            cli_path: None,
            ca_cert_path: None,
            use_system_ca: true,
            remember_master_password: false,
            account: None,
            vault: None,
            key_path: None,
        }
    }
}

fn default_true() -> bool {
    true
}

/// File extensions of certificates/keys (never a CLI executable).
pub const CERT_EXTENSIONS: &[&str] = &["crt", "cer", "pem", "der", "p7b", "p12", "pfx", "key"];

pub fn is_certificate_path(p: &str) -> bool {
    let ext = std::path::Path::new(p).extension().map(|e| e.to_string_lossy().to_ascii_lowercase()).unwrap_or_default();
    CERT_EXTENSIONS.contains(&ext.as_str())
}

impl ProviderInstance {
    /// Fix obvious field mix-ups: clean quoted paths, and move a certificate that was put in
    /// "path to the bw executable" into "CA certificate file" when that field is empty.
    pub fn normalize(&mut self) {
        self.cli_path = self.cli_path.as_deref().and_then(clean_path);
        self.ca_cert_path = self.ca_cert_path.as_deref().and_then(clean_path);
        self.endpoint = self.endpoint.as_deref().and_then(clean_path);
        self.key_path = self.key_path.as_deref().and_then(clean_path);
        if self.kind == ProviderKind::Bitwarden && self.cli_path.as_deref().is_some_and(is_certificate_path) {
            if self.ca_cert_path.is_none() {
                self.ca_cert_path = self.cli_path.take();
            } else if self.ca_cert_path == self.cli_path {
                self.cli_path = None;
            }
        }
    }
}

#[derive(Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct KeePassAssociation {
    /// Name the user typed in KeePassXC's association dialog.
    pub id: String,
    /// Our identification public key (base64). KeePassXC grants access to whoever presents
    /// {id, idKey}, so it is treated as a secret: redacted in Debug, wiped on drop.
    pub id_key: String,
    pub db_hash: String,
    /// Entries (references) seen in this database. The next requests for one of them go to its
    /// database only: KeePassXC would also ask about the ones the same server has in the others.
    #[serde(default, skip_serializing_if = "std::collections::BTreeSet::is_empty")]
    pub entries: std::collections::BTreeSet<String>,
}

impl KeePassAssociation {
    /// `entry` is in the database paired with `id_key` (and in no other). Returns whether that
    /// was news.
    pub fn place_entry(list: &mut [KeePassAssociation], entry: &str, id_key: &str) -> bool {
        if !list.iter().any(|a| a.id_key == id_key) {
            return false;
        }
        let mut changed = false;
        for a in list.iter_mut() {
            changed |= if a.id_key == id_key { a.entries.insert(entry.to_string()) } else { a.entries.remove(entry) };
        }
        changed
    }
}

impl std::fmt::Debug for KeePassAssociation {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("KeePassAssociation").field("id", &self.id).field("id_key", &"***").field("db_hash", &self.db_hash).finish()
    }
}

impl Drop for KeePassAssociation {
    fn drop(&mut self) {
        use zeroize::Zeroize;
        self.id_key.zeroize();
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ProviderSecret {
    Keepass { associations: Vec<KeePassAssociation> },
    /// Personal API key (authenticates; does NOT decrypt the vault). `master_password`: only when
    /// the user explicitly enabled "remember the master password" (owner decision D18).
    Bitwarden {
        client_id: Sensitive,
        client_secret: Sensitive,
        #[serde(default)]
        master_password: Option<Sensitive>,
    },
}

impl ProviderSecret {
    /// Drop a remembered master password (the API key stays). Returns whether there was one.
    pub fn forget_master_password(&mut self) -> bool {
        match self {
            ProviderSecret::Bitwarden { master_password, .. } => master_password.take().is_some(),
            ProviderSecret::Keepass { .. } => false,
        }
    }

    /// The remembered master password is `m`.
    pub fn remembers(&self, m: &Sensitive) -> bool {
        matches!(self, ProviderSecret::Bitwarden { master_password: Some(x), .. } if x.expose() == m.expose())
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum LoginKey {
    /// Private key file (path only; never copied).
    File {
        path: String,
        #[serde(default)]
        passphrase_ref: Option<CredentialRef>,
    },
    /// SSH agent identity (SHA256 fingerprint).
    Agent { fingerprint: String },
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ProfileAuth {
    /// Search the allowed password managers by address at connection time; the
    /// chosen entry is then remembered as `ProviderRef`.
    Search,
    /// Ask for the password at connection time; never stored.
    AskPassword,
    ProviderRef { provider_id: String, credential_ref: String },
    /// Path to a private key file. The key content is never copied. `passphrase_ref`:
    /// password-manager entry whose password decrypted the key last time (reference only).
    /// `entry`: password-manager entry for servers that also want a password after the key
    /// (key + password), also used for the username and sudo.
    KeyFile {
        path: String,
        #[serde(default)]
        passphrase_ref: Option<CredentialRef>,
        #[serde(default)]
        entry: Option<CredentialRef>,
    },
    /// SSH agent; optional selected identity (SHA256 fingerprint); `entry` as for KeyFile.
    Agent {
        fingerprint: Option<String>,
        #[serde(default)]
        entry: Option<CredentialRef>,
    },
    /// Password saved in Cernux (D34).
    SavedPassword,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Profile {
    pub id: String,
    pub name: String,
    /// Optional context, used for provider scope and host-key scope.
    #[serde(default)]
    pub context_id: Option<String>,
    pub address: String,
    pub port: u16,
    /// Empty = take the username from the password-manager entry.
    #[serde(default)]
    pub username: String,
    pub auth: ProfileAuth,
    #[serde(default)]
    pub sudo: SudoConfig,
    /// Key used to log in when the server only accepts public keys (the password-manager
    /// entry is then used for sudo). Remembered after the first successful login.
    #[serde(default)]
    pub login_key: Option<LoginKey>,
    /// Sidebar list (an inventory id); None = "Manual connections".
    #[serde(default)]
    pub list_id: Option<String>,
    /// A password is saved in Cernux for this connection (computed for the UI).
    #[serde(default)]
    pub has_saved_password: bool,
    /// "Don't ask again" was chosen when offered to save a typed password.
    #[serde(default)]
    pub save_offer_declined: bool,
    /// What each registered AI assistant may do here (assistant id -> settings; D43).
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub ai: BTreeMap<String, AiConfig>,
}

impl ProfileAuth {
    /// Auth types that may use a password saved in Cernux (D34): the login password, or the
    /// password asked after a key ("key + password" servers).
    pub fn uses_saved_password(&self) -> bool {
        matches!(self, ProfileAuth::SavedPassword | ProfileAuth::KeyFile { .. } | ProfileAuth::Agent { .. })
    }

    /// Password-manager references this auth uses (login entry, key passphrase entry).
    pub fn provider_refs(&self) -> Vec<&CredentialRef> {
        match self {
            ProfileAuth::KeyFile { passphrase_ref, entry, .. } => passphrase_ref.iter().chain(entry.iter()).collect(),
            ProfileAuth::Agent { entry, .. } => entry.iter().collect(),
            _ => vec![],
        }
    }
}

impl Profile {
    /// A saved password belongs to one server account: context, address, port and username (the
    /// same address in another context can be another machine).
    pub fn same_account(&self, o: &Profile) -> bool {
        self.context_id == o.context_id && self.address == o.address && self.port == o.port && self.username == o.username
    }

    /// Does a password saved in Cernux for this connection still belong to it as `new`? It must
    /// be the same server account, and a login that can use it: one that always may (see
    /// `uses_saved_password`), or the same manager login it was saved together with ("both",
    /// D34: used when the manager cannot answer). With another entry, the account is the same
    /// only if the user name is the connection's, not the entry's.
    pub fn keeps_saved_password(&self, new: &Profile) -> bool {
        let both = matches!((&self.auth, &new.auth), (ProfileAuth::ProviderRef { .. }, ProfileAuth::ProviderRef { .. }))
            && (self.auth == new.auth || !new.username.is_empty());
        self.same_account(new) && (new.auth.uses_saved_password() || both)
    }
}

impl State {
    /// A password manager was removed: nothing keeps pointing to it (a connection that did could
    /// not even be saved again). Logins go back to a search, or to the copy saved in Cernux.
    pub fn forget_provider(&mut self, id: &str) {
        let gone = |r: &Option<CredentialRef>| r.as_ref().is_some_and(|r| r.provider_id == id);
        let sudo = |c: &mut SudoConfig| {
            if matches!(&c.source, SudoSource::ProviderRef { provider_id, .. } if provider_id == id) {
                c.source = SudoSource::SamePassword;
            }
        };
        let key = |k: &mut Option<LoginKey>| {
            if let Some(LoginKey::File { passphrase_ref, .. }) = k {
                if gone(passphrase_ref) {
                    *passphrase_ref = None;
                }
            }
        };
        for h in self.hosts.iter_mut() {
            for a in h.associations.iter_mut().filter(|a| a.provider_instance_id == id) {
                a.status = AssociationStatus::ProviderRemoved;
            }
            if gone(&h.preferred_reference) {
                h.preferred_reference = None;
            }
            sudo(&mut h.sudo);
            key(&mut h.login_key);
        }
        for p in self.profiles.iter_mut() {
            sudo(&mut p.sudo);
            key(&mut p.login_key);
            match &mut p.auth {
                ProfileAuth::ProviderRef { provider_id, .. } if provider_id == id => {
                    p.auth = if self.profile_secrets.contains_key(&p.id) && !p.username.is_empty() { ProfileAuth::SavedPassword } else { ProfileAuth::Search };
                }
                ProfileAuth::KeyFile { passphrase_ref, entry, .. } => {
                    if gone(passphrase_ref) {
                        *passphrase_ref = None;
                    }
                    if gone(entry) {
                        *entry = None;
                    }
                }
                ProfileAuth::Agent { entry, .. } if gone(entry) => *entry = None,
                _ => {}
            }
        }
        for c in self.contexts.iter_mut() {
            if let Some(list) = c.allowed_providers.as_mut() {
                list.retain(|p| p != id);
            }
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct KnownHostKey {
    /// Context id, or "manual" for profiles without context. The same IP in two
    /// contexts can be two different machines (spec §3.2).
    pub scope: String,
    pub host: String,
    pub port: u16,
    pub algorithm: String,
    /// "SHA256:..." fingerprint.
    pub fingerprint: String,
    /// OpenSSH-format public key.
    pub public_key: String,
    pub added_at: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct Settings {
    pub auto_lock_minutes: u32,
    /// Spec §7.3 proposal: keep SSH sessions (without interaction) while locked, unless enabled.
    pub disconnect_on_lock: bool,
    pub default_port: u16,
    pub keepalive_secs: u32,
    pub max_import_mib: u32,
    /// Look for a new version once a day (D40). The request to GitHub carries nothing about the
    /// user; installing is always asked.
    pub check_updates: bool,
    /// No longer used (kept for older files): Cernux listens for AI assistants while one is
    /// registered and On (`State::ai_wanted`, D43).
    pub ai_enabled: bool,
    /// Locking the app withdraws every authorization given to AI assistants (D43; off by
    /// default: while locked they can do nothing anyway).
    pub ai_revoke_on_lock: bool,
    /// A terminal whose connection was lost (the server rebooted, the network dropped) waits for
    /// the server to answer and connects again in the same tab by itself (D50).
    pub reconnect_dropped: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Settings {
            auto_lock_minutes: 15,
            disconnect_on_lock: false,
            default_port: 22,
            keepalive_secs: 30,
            max_import_mib: 20,
            check_updates: true,
            ai_enabled: false,
            ai_revoke_on_lock: false,
            reconnect_dropped: true,
        }
    }
}

impl Settings {
    pub fn validate(&self) -> AppResult<()> {
        if !(1..=1440).contains(&self.auto_lock_minutes) {
            return Err(AppError::invalid("Auto-lock must be between 1 and 1440 minutes."));
        }
        if self.default_port == 0 {
            return Err(AppError::invalid("Invalid default port."));
        }
        if self.keepalive_secs > 3600 {
            return Err(AppError::invalid("Keepalive must be at most 3600 seconds (0 = off)."));
        }
        if !(1..=200).contains(&self.max_import_mib) {
            return Err(AppError::invalid("Import limit must be between 1 and 200 MiB."));
        }
        Ok(())
    }
}

/// Validation of user-supplied connection fields (never interpreted by a shell;
/// still validated to keep inventory content from smuggling options).
pub fn validate_username(u: &str) -> AppResult<()> {
    let ok = !u.is_empty()
        && u.len() <= 128
        && !u.starts_with('-')
        && u.chars().all(|c| !c.is_control() && !c.is_whitespace());
    if ok {
        Ok(())
    } else {
        Err(AppError::invalid("Invalid username."))
    }
}

/// Clean a user-entered file path: trims spaces and the surrounding quotes added by
/// Windows "Copy as path" (`"C:\\...\\file"`). Returns None if empty.
pub fn clean_path(p: &str) -> Option<String> {
    let mut s = p.trim();
    for q in ['"', '\'', '\u{201c}', '\u{201d}'] {
        s = s.strip_prefix(q).unwrap_or(s);
        s = s.strip_suffix(q).unwrap_or(s);
    }
    let s = s.trim();
    (!s.is_empty()).then(|| s.to_string())
}

/// Accepts an IP address (normalized) or a DNS hostname (RFC 1123 labels).
/// Longest display name of a host (characters).
pub const MAX_DISPLAY_NAME: usize = 120;

/// Bidirectional-text controls: they can make a name display as something else.
pub fn is_bidi_control(c: char) -> bool {
    matches!(c, '\u{061C}' | '\u{200E}' | '\u{200F}' | '\u{202A}'..='\u{202E}' | '\u{2066}'..='\u{2069}')
}

/// A host's display name as typed by the user (`Host::hostname`, display only, never connected
/// to): trimmed, kept as typed (no lowercasing), at most 120 characters, no control or
/// bidirectional-text characters. Empty = no name.
pub fn check_display_name(s: &str) -> AppResult<Option<String>> {
    let t = s.trim();
    if t.is_empty() {
        return Ok(None);
    }
    if t.chars().count() > MAX_DISPLAY_NAME || t.chars().any(|c| c.is_control() || is_bidi_control(c)) {
        return Err(AppError::invalid(format!("Invalid hostname: at most {MAX_DISPLAY_NAME} characters, no control characters.")));
    }
    Ok(Some(t.to_string()))
}

/// A name given by a source (Zabbix, Proxmox VE): the rules of `check_display_name`, applied by
/// cleaning instead of refusing (control characters become spaces, bidi controls are dropped).
pub fn clean_display_name(s: &str) -> String {
    let t: String = s.chars().filter(|c| !is_bidi_control(*c)).map(|c| if c.is_control() { ' ' } else { c }).collect();
    t.trim().chars().take(MAX_DISPLAY_NAME).collect::<String>().trim_end().to_string()
}

pub fn normalize_address(a: &str) -> AppResult<String> {
    let a = a.trim();
    let inner = a.strip_prefix('[').and_then(|x| x.strip_suffix(']')).unwrap_or(a);
    if let Ok(ip) = inner.parse::<std::net::IpAddr>() {
        return Ok(crate::discovery::normalize_ip(ip));
    }
    let ok = !a.is_empty()
        && a.len() <= 253
        && !a.starts_with('-')
        && a.split('.').all(|l| {
            !l.is_empty()
                && l.len() <= 63
                && !l.starts_with('-')
                && !l.ends_with('-')
                && l.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')
        });
    if ok {
        Ok(a.to_ascii_lowercase())
    } else {
        Err(AppError::invalid("Invalid host address."))
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn display_names() {
        use super::{check_display_name, clean_display_name};
        assert_eq!(check_display_name("  Web 01 ").unwrap().as_deref(), Some("Web 01"), "kept as typed, not lowercased");
        assert_eq!(check_display_name("Zabbix server_2 (prod)").unwrap().as_deref(), Some("Zabbix server_2 (prod)"));
        assert_eq!(check_display_name("  ").unwrap(), None);
        let long = "x".repeat(121);
        for bad in ["a\nb", "evil\u{202E}txt", long.as_str()] {
            assert!(check_display_name(bad).is_err(), "{bad:?}");
        }
        assert_eq!(clean_display_name(" db\t01\u{202E}\n "), "db 01");
        assert_eq!(clean_display_name(&"é".repeat(300)).chars().count(), 120);
        assert_eq!(clean_display_name("Web 01"), "Web 01");
    }

    #[test]
    fn removed_sudo_choices_read_as_automatic() {
        use super::{SudoConfig, SudoMethod, SudoSource};
        for old in ["manual", "no_password", "same_password"] {
            let c: SudoConfig = serde_json::from_str(&format!(r#"{{"enabled":true,"source":{{"type":"{old}"}}}}"#)).unwrap();
            assert_eq!(c.source, SudoSource::SamePassword);
            assert_eq!(c.method, SudoMethod::SudoI);
            // Written back in the form 0.2.1 and older can read.
            assert!(serde_json::to_string(&c).unwrap().contains(r#""source":{"type":"same_password"}"#));
        }
    }

    use super::*;

    #[test]
    fn address_validation() {
        assert_eq!(normalize_address("10.0.0.1").unwrap(), "10.0.0.1");
        assert_eq!(normalize_address("[2001:DB8::1]").unwrap(), "2001:db8::1");
        assert_eq!(normalize_address("SSH.Example.test").unwrap(), "ssh.example.test");
        assert!(normalize_address("-oProxyCommand=x").is_err());
        assert!(normalize_address("a b").is_err());
        assert!(normalize_address("host;rm").is_err());
    }

    #[test]
    fn certificate_in_cli_path_moves_to_ca() {
        let mut p = ProviderInstance {
            id: "b".into(),
            kind: ProviderKind::Bitwarden,
            name: "vw".into(),
            enabled: true,
            endpoint: None,
            server_url: None,
            cli_path: Some("\"C:\\Users\\x\\vaultwarden.crt\"".into()),
            ca_cert_path: None,
            use_system_ca: true,
            remember_master_password: false,
            account: None,
            vault: None,
            key_path: None,
        };
        p.normalize();
        assert_eq!(p.cli_path, None);
        assert_eq!(p.ca_cert_path.as_deref(), Some("C:\\Users\\x\\vaultwarden.crt"));
        // Both set to a cert and a different CA: keep (the user gets the explicit error).
        p.cli_path = Some("other.pem".into());
        p.normalize();
        assert_eq!(p.cli_path.as_deref(), Some("other.pem"));
    }

    #[test]
    fn path_cleaning() {
        assert_eq!(clean_path(" \"C:\\Users\\x\\bw.exe\" ").unwrap(), "C:\\Users\\x\\bw.exe");
        assert_eq!(clean_path("'/home/x/.ssh/id_rsa'").unwrap(), "/home/x/.ssh/id_rsa");
        assert_eq!(clean_path("/usr/bin/bw").unwrap(), "/usr/bin/bw");
        assert!(clean_path(" \"\" ").is_none());
    }

    #[test]
    fn username_validation() {
        validate_username("admin").unwrap();
        validate_username("svc.deploy@corp").unwrap();
        assert!(validate_username("-oX").is_err());
        assert!(validate_username("a b").is_err());
        assert!(validate_username("").is_err());
    }

    #[test]
    fn allowed_providers_respects_context_scope() {
        let mut s = State::new_default();
        for id in ["kp", "bw"] {
            s.providers.push(ProviderInstance {
                id: id.into(),
                kind: ProviderKind::Keepassxc,
                name: id.into(),
                enabled: true,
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
        }
        s.contexts.push(Context { id: "a".into(), name: "A".into(), allowed_providers: Some(vec!["kp".into()]) });
        s.contexts.push(Context { id: "b".into(), name: "B".into(), allowed_providers: None });
        assert_eq!(s.allowed_providers(Some("a")), vec!["kp".to_string()]);
        assert_eq!(s.allowed_providers(Some("b")).len(), 2);
        assert_eq!(s.allowed_providers(None).len(), 2, "no context: all configured");
        assert!(s.allowed_providers(Some("deleted")).is_empty(), "a missing context is never widened to all");
    }

    #[test]
    fn rejects_future_schema() {
        let j = br#"{"schema_version": 99}"#;
        assert!(State::from_json(j).is_err());
    }
}
