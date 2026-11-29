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
    pub fn provider(&self, id: &str) -> Option<&ProviderInstance> {
        self.providers.iter().find(|p| p.id == id)
    }

    /// Providers a context may query. Never silently widened: `None` means
    /// "all configured" and is shown as such in the UI.
    pub fn allowed_providers(&self, context_id: Option<&str>) -> Vec<String> {
        let enabled = self.providers.iter().filter(|p| p.enabled).map(|p| p.id.clone());
        match context_id.and_then(|c| self.context(c)).and_then(|c| c.allowed_providers.clone()) {
            Some(list) => enabled.filter(|id| list.contains(id)).collect(),
            None => enabled.collect(),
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

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum SudoSource {
    /// Use the password of the same credential used for SSH (only for password logins).
    #[default]
    SamePassword,
    /// Ask the user at the time of elevation.
    Manual,
    /// A different credential from a provider.
    ProviderRef { provider_id: String, credential_ref: String },
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, Default)]
pub struct SudoConfig {
    /// Opt-in. Never elevate by default (spec §6.3).
    pub enabled: bool,
    #[serde(default)]
    pub source: SudoSource,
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
    /// A saved password belongs to one server account: address, port and username.
    pub fn same_account(&self, o: &Profile) -> bool {
        self.address == o.address && self.port == o.port && self.username == o.username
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
}

impl Default for Settings {
    fn default() -> Self {
        Settings {
            auto_lock_minutes: 15,
            disconnect_on_lock: false,
            default_port: 22,
            keepalive_secs: 30,
            max_import_mib: 20,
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
            });
        }
        s.contexts.push(Context { id: "a".into(), name: "A".into(), allowed_providers: Some(vec!["kp".into()]) });
        s.contexts.push(Context { id: "b".into(), name: "B".into(), allowed_providers: None });
        assert_eq!(s.allowed_providers(Some("a")), vec!["kp".to_string()]);
        assert_eq!(s.allowed_providers(Some("b")).len(), 2);
    }

    #[test]
    fn rejects_future_schema() {
        let j = br#"{"schema_version": 99}"#;
        assert!(State::from_json(j).is_err());
    }
}
