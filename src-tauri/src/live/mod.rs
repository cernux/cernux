//! Live host sources: servers whose API lists hosts (Zabbix, Proxmox VE), DECISIONS D38.
//!
//! A live source belongs to a sidebar list, like a synced file: every sync adds new hosts with
//! their name, and hosts the server no longer lists are only flagged for review, never deleted.
//! Only read-only API calls are made; the token is kept encrypted in the app vault and sent only
//! to the configured server, over HTTPS (see `net`).

pub mod proxmox;
pub mod zabbix;

use crate::model::{LiveSource, LiveSourceKind};
use crate::net::{self, NetError, Trust};

/// Hard cap on what one source may add (a typo in a filter must not flood the sidebar).
pub const MAX_HOSTS: usize = 10_000;

/// How long reading the CA certificate file may take (it may sit on a network share).
const CA_FILE_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(10);

/// What a sync found: (address, name) pairs, and how many machines had no usable address.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Fetched {
    pub hosts: Vec<(String, String)>,
    pub skipped: usize,
    /// Proxmox VE: address of each listed guest ("qemu/100"), current or last known.
    pub known: std::collections::BTreeMap<String, String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LiveError {
    Net(NetError),
    /// The server refused the token (wrong, expired, or missing permissions).
    Auth(String),
    /// The server answered with an error or something unexpected.
    Api(String),
    /// The source is not configured completely.
    Config(String),
}

impl std::fmt::Display for LiveError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            LiveError::Net(e) => write!(f, "{e}"),
            LiveError::Auth(m) | LiveError::Api(m) | LiveError::Config(m) => f.write_str(m),
        }
    }
}

impl From<NetError> for LiveError {
    fn from(e: NetError) -> Self {
        LiveError::Net(e)
    }
}

/// Certificates to trust for this source: its CA file and/or the certificate the user confirmed.
pub fn trust_for(src: &LiveSource) -> Result<Trust, LiveError> {
    let extra_roots = match src.ca_cert_path.as_deref().and_then(crate::model::clean_path) {
        Some(p) => net::load_ca_file(&p).map_err(LiveError::Config)?,
        None => vec![],
    };
    let pin_sha256 = match src.cert_sha256.as_deref() {
        Some(h) => Some(net::parse_fingerprint(h).ok_or_else(|| LiveError::Config("The confirmed certificate fingerprint is invalid.".into()))?),
        None => None,
    };
    Ok(Trust { extra_roots, pin_sha256 })
}

/// Static checks before anything is sent (also run when the source is saved).
pub fn validate(src: &LiveSource) -> Result<(), String> {
    if src.name.trim().is_empty() || src.name.len() > 200 {
        return Err("Give the source a name.".into());
    }
    net::check_base_url(&src.url).map_err(|e| e.to_string())?;
    if src.kind == LiveSourceKind::Proxmox {
        let id = src.token_id.as_deref().unwrap_or("").trim();
        if !proxmox::valid_token_id(id) {
            return Err("Proxmox token ID: user@realm!tokenname (for example cernux@pve!sync).".into());
        }
    }
    if src.filter.len() > 100 || src.filter.iter().any(|f| f.len() > 200 || f.chars().any(char::is_control)) {
        return Err("Too many or invalid filter entries.".into());
    }
    if src.sync_minutes > 24 * 60 {
        return Err("Automatic sync: at most every 1440 minutes (0 = only on request).".into());
    }
    Ok(())
}

/// Ask the server for its hosts. `token`: the API token (never logged or shown).
pub async fn fetch(src: &LiveSource, token: &str) -> Result<Fetched, LiveError> {
    validate(src).map_err(LiveError::Config)?;
    if token.trim().is_empty() {
        return Err(LiveError::Config("The API token is missing: edit the source and enter it.".into()));
    }
    // The CA file is read off the async workers, with a time limit (a hung network share).
    let s2 = src.clone();
    let trust = tokio::time::timeout(CA_FILE_TIMEOUT, tokio::task::spawn_blocking(move || trust_for(&s2)))
        .await
        .map_err(|_| LiveError::Config("The CA certificate file could not be read in time (is it on a network share that does not answer?).".into()))?
        .map_err(|_| LiveError::Api("internal error".into()))??;
    let mut f = match src.kind {
        LiveSourceKind::Zabbix => zabbix::fetch(&src.url, token.trim(), &src.filter, &trust).await?,
        LiveSourceKind::Proxmox => proxmox::fetch(&src.url, src.token_id.as_deref().unwrap_or("").trim(), token.trim(), &src.filter, &src.known, &trust).await?,
    };
    if f.hosts.len() > MAX_HOSTS {
        f.hosts.truncate(MAX_HOSTS);
    }
    Ok(f)
}

/// A source that listed hosts and now lists none: more likely a token that lost its permissions
/// (or a filter that matches nothing) than a server emptied at once, so nothing is changed and
/// the user is asked to check. `previous`: how many hosts the last successful sync listed.
pub fn empty_answer(previous: usize, f: &Fetched) -> Option<String> {
    (previous > 0 && f.hosts.is_empty()).then(|| {
        format!(
            "The server listed no hosts this time (it listed {previous} before), so nothing was changed. Check the token's permissions and the filter; remove the source if the server really has no hosts any more."
        )
    })
}

/// An address worth listing: an IP that is not loopback / unspecified / link-local, or a DNS
/// name. Returns it normalized.
pub fn usable_address(a: &str) -> Option<String> {
    let a = a.trim();
    if a.is_empty() {
        return None;
    }
    if let Ok(ip) = a.parse::<std::net::IpAddr>() {
        let bad = ip.is_loopback()
            || ip.is_unspecified()
            || ip.is_multicast()
            || match ip {
                std::net::IpAddr::V4(v4) => v4.is_link_local() || v4.is_broadcast(),
                std::net::IpAddr::V6(v6) => (v6.segments()[0] & 0xffc0) == 0xfe80,
            };
        return (!bad).then(|| crate::discovery::normalize_ip(ip));
    }
    crate::model::normalize_address(a).ok().filter(|h| h != "localhost")
}

/// Keep one entry per address (the first name wins).
pub fn dedup(hosts: &mut Vec<(String, String)>) {
    let mut seen = std::collections::HashSet::new();
    hosts.retain(|(a, _)| seen.insert(a.clone()));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn usable_addresses() {
        assert_eq!(usable_address(" 10.20.0.11 ").as_deref(), Some("10.20.0.11"));
        assert_eq!(usable_address("2001:DB8::5").as_deref(), Some("2001:db8::5"));
        assert_eq!(usable_address("web01.example.test").as_deref(), Some("web01.example.test"));
        for bad in ["", "127.0.0.1", "0.0.0.0", "169.254.1.1", "::1", "fe80::1", "localhost", "a b", "-oX"] {
            assert_eq!(usable_address(bad), None, "{bad}");
        }
    }

    #[test]
    fn validation() {
        let mut s = LiveSource {
            id: "s".into(),
            kind: LiveSourceKind::Proxmox,
            name: "PVE".into(),
            url: "https://pve.example.test:8006".into(),
            token_id: Some("cernux@pve!sync".into()),
            filter: vec![],
            ca_cert_path: None,
            cert_sha256: None,
            sync_minutes: 30,
            addresses: vec![],
            names: Default::default(),
            last_sync: 0,
            error: None,
            ip_count: 0,
            skipped: 0,
            has_token: false,
            known: Default::default(),
        };
        validate(&s).unwrap();
        s.token_id = Some("cernux".into());
        assert!(validate(&s).is_err());
        s.token_id = Some("cernux@pve!sync".into());
        s.url = "http://pve.example.test:8006".into();
        assert!(validate(&s).is_err());
        s.url = "https://pve.example.test:8006".into();
        s.sync_minutes = 5000;
        assert!(validate(&s).is_err());
        s.sync_minutes = 30;
        s.url = "https://pve.example.test:8006/?x".into();
        assert!(validate(&s).is_err(), "no query in the base address");
    }

    #[test]
    fn empty_answer_guard() {
        let one = Fetched { hosts: vec![("10.0.0.1".into(), "a".into())], ..Default::default() };
        let none = Fetched { skipped: 3, ..Default::default() };
        assert!(empty_answer(5, &none).is_some_and(|e| e.contains("listed 5 before")));
        assert_eq!(empty_answer(0, &none), None, "a source that never listed hosts may stay empty");
        assert_eq!(empty_answer(5, &one), None);
    }
}
