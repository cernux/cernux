//! Zabbix (6.0 LTS and later): hosts and their main interface, through the JSON-RPC API.
//!
//! * Read-only calls: `apiinfo.version`, `hostgroup.get` (for the group filter), `host.get`.
//! * API token: in the `Authorization: Bearer` header from Zabbix 6.4 (the only way from 7.2),
//!   in the request's `auth` field before 6.4.
//! * Only monitored hosts (status 0). The address is the host's default ("main") interface,
//!   agent first, then SNMP, IPMI, JMX: its IP, or its DNS name when the interface uses DNS.

use serde_json::{json, Value};

use super::{dedup, usable_address, Fetched, LiveError};
use crate::net::{self, Trust};

/// The JSON-RPC endpoint from what the user typed: the frontend address or the endpoint itself.
pub fn endpoint(base: &str) -> String {
    let b = base.trim().trim_end_matches('/');
    if b.to_ascii_lowercase().ends_with(".php") {
        b.to_string()
    } else {
        format!("{b}/api_jsonrpc.php")
    }
}

/// "7.0.5" -> (7, 0).
pub fn parse_version(v: &str) -> Option<(u32, u32)> {
    let mut it = v.trim().split('.');
    Some((it.next()?.parse().ok()?, it.next().unwrap_or("0").parse().ok()?))
}

/// The address of a host from its interfaces (Zabbix returns numbers as strings).
pub fn host_address(interfaces: &[Value]) -> Option<String> {
    let num = |v: &Value, k: &str| -> i64 {
        match v.get(k) {
            Some(Value::String(s)) => s.parse().unwrap_or(-1),
            Some(Value::Number(n)) => n.as_i64().unwrap_or(-1),
            _ => -1,
        }
    };
    let mut list: Vec<&Value> = interfaces.iter().collect();
    // Main interfaces first, then by type: agent (1), SNMP (2), IPMI (3), JMX (4).
    list.sort_by_key(|i| (if num(i, "main") == 1 { 0 } else { 1 }, num(i, "type")));
    for i in list {
        let ip = i.get("ip").and_then(Value::as_str).unwrap_or("");
        let dns = i.get("dns").and_then(Value::as_str).unwrap_or("");
        let pick = if num(i, "useip") == 0 { usable_address(dns).or_else(|| usable_address(ip)) } else { usable_address(ip).or_else(|| usable_address(dns)) };
        if pick.is_some() {
            return pick;
        }
    }
    None
}

/// (address, name) for every host of a `host.get` result; the second value counts hosts without
/// a usable address.
pub fn parse_hosts(result: &Value) -> Result<(Vec<(String, String)>, usize), LiveError> {
    let list = result.as_array().ok_or_else(|| LiveError::Api("Zabbix: unexpected host list.".into()))?;
    let mut hosts = Vec::new();
    let mut skipped = 0;
    for h in list {
        let name = h.get("name").and_then(Value::as_str).filter(|s| !s.is_empty()).or_else(|| h.get("host").and_then(Value::as_str)).unwrap_or("").to_string();
        let ifaces = h.get("interfaces").and_then(Value::as_array).map(Vec::as_slice).unwrap_or_default();
        match host_address(ifaces) {
            Some(a) => hosts.push((a, name)),
            None => skipped += 1,
        }
    }
    dedup(&mut hosts);
    Ok((hosts, skipped))
}

struct Client<'a> {
    url: String,
    token: &'a str,
    header_auth: bool,
    http: net::Client,
    id: u32,
}

impl Client<'_> {
    async fn call(&mut self, method: &str, params: Value, authenticated: bool) -> Result<Value, LiveError> {
        self.id += 1;
        let mut req = json!({ "jsonrpc": "2.0", "method": method, "params": params, "id": self.id });
        let bearer = zeroize::Zeroizing::new(format!("Bearer {}", self.token));
        let mut headers: Vec<(&str, &str)> = vec![("content-type", "application/json-rpc")];
        if authenticated {
            if self.header_auth {
                headers.push(("authorization", bearer.as_str()));
            } else {
                req["auth"] = Value::String(self.token.to_string());
            }
        }
        let body = zeroize::Zeroizing::new(serde_json::to_vec(&req).map_err(|e| LiveError::Api(e.to_string()))?);
        crate::secret::scrub_json(&mut req);
        let resp = self.http.request("POST", &self.url, &headers, Some(&body)).await?;
        if resp.status == 401 || resp.status == 403 {
            return Err(LiveError::Auth("Zabbix refused the API token.".into()));
        }
        if resp.status == 404 {
            return Err(LiveError::Api(format!("No Zabbix API at {} (check the address).", self.url)));
        }
        if resp.status != 200 {
            return Err(LiveError::Api(format!("Zabbix answered HTTP {}.", resp.status)));
        }
        let v: Value = serde_json::from_slice(&resp.body).map_err(|_| LiveError::Api(format!("The answer from {} is not the Zabbix API (check the address).", self.url)))?;
        if let Some(err) = v.get("error") {
            let msg = err.get("message").and_then(Value::as_str).unwrap_or("error");
            let data = err.get("data").and_then(Value::as_str).unwrap_or("");
            let text = format!("{msg} {data}").to_ascii_lowercase();
            if text.contains("not authorized") || text.contains("not authorised") || text.contains("session terminated") || text.contains("api token") {
                return Err(LiveError::Auth("Zabbix refused the API token (wrong, expired or disabled).".into()));
            }
            // The server's text is shown and kept with the source (also in backups without
            // credentials): never with the token in it, whatever the server echoes.
            let detail: String = redact(&format!("{msg}: {data}"), &self.token).chars().take(300).collect();
            return Err(LiveError::Api(format!("Zabbix: {detail}")));
        }
        v.get("result").cloned().ok_or_else(|| LiveError::Api("Zabbix: answer without a result.".into()))
    }
}

/// `text` without the token (nor a long part of it).
fn redact(text: &str, token: &str) -> String {
    if token.len() < 8 || !token.is_ascii() {
        return if token.is_empty() { text.to_string() } else { text.replace(token, "[token]") };
    }
    let mut out = text.replace(token, "[token]");
    // Also a truncated echo (the first or last 16 characters).
    for part in [&token[..16.min(token.len())], &token[token.len().saturating_sub(16)..]] {
        out = out.replace(part, "[token]");
    }
    out
}

/// A Zabbix API token is printable ASCII without spaces (64 hexadecimal digits); anything else is
/// a copy-paste accident (a space, a line break, a look-alike character).
pub fn valid_token(token: &str) -> bool {
    !token.is_empty() && token.len() <= 1024 && token.chars().all(|c| c.is_ascii_graphic())
}

/// The wanted host groups that are not in the answer of `hostgroup.get`.
fn missing_groups<'a>(wanted: &[&'a str], found: &Value) -> Vec<&'a str> {
    let has = |w: &str| {
        found.as_array().is_some_and(|l| l.iter().any(|g| g.get("groupid").is_some() && g.get("name").and_then(Value::as_str).is_some_and(|n| n.trim().eq_ignore_ascii_case(w))))
    };
    wanted.iter().filter(|w| !has(w)).copied().collect()
}

pub async fn fetch(base: &str, token: &str, groups: &[String], trust: &Trust) -> Result<Fetched, LiveError> {
    if !valid_token(token) {
        return Err(LiveError::Config("The Zabbix API token must contain only letters and digits: copy it again.".into()));
    }
    let mut c = Client { url: endpoint(base), token, header_auth: true, http: net::Client::new(trust.clone()), id: 0 };
    let version = c.call("apiinfo.version", json!([]), false).await?;
    let (major, minor) = version.as_str().and_then(parse_version).ok_or_else(|| LiveError::Api("Zabbix: unknown API version.".into()))?;
    if major < 5 || (major == 5 && minor < 4) {
        return Err(LiveError::Api(format!("Zabbix {major}.{minor} is too old: API tokens need Zabbix 5.4 or later.")));
    }
    c.header_auth = (major, minor) >= (6, 4);
    let mut params = json!({
        "output": ["hostid", "host", "name"],
        "selectInterfaces": ["ip", "dns", "useip", "main", "type"],
        "filter": { "status": "0" },
        "limit": super::MAX_HOSTS + 1,
    });
    let wanted: Vec<&str> = groups.iter().map(|g| g.trim()).filter(|g| !g.is_empty()).collect();
    if !wanted.is_empty() {
        let found = c.call("hostgroup.get", json!({ "output": ["groupid", "name"], "filter": { "name": wanted } }), true).await?;
        // One group missing (renamed, deleted, not visible to the token) would make all its hosts
        // look removed: said, and nothing changes.
        let missing = missing_groups(&wanted, &found);
        if !missing.is_empty() {
            return Err(LiveError::Api(format!("Zabbix has no host group named {}, or the token may not see it.", missing.join(", "))));
        }
        let ids: Vec<Value> = found.as_array().map(|a| a.iter().filter_map(|g| g.get("groupid").cloned()).collect()).unwrap_or_default();
        params["groupids"] = Value::Array(ids);
    }
    let result = c.call("host.get", params, true).await?;
    let (hosts, skipped) = parse_hosts(&result)?;
    Ok(Fetched { hosts, skipped, ..Default::default() })
}

#[cfg(test)]
mod tests {

    #[test]
    fn server_errors_never_carry_the_token() {
        let t = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";
        assert_eq!(super::redact(&format!("Invalid params: auth {t}"), t), "Invalid params: auth [token]");
        assert!(!super::redact(&format!("x {}", &t[..20]), t).contains(&t[..16]));
        assert_eq!(super::redact("nothing here", t), "nothing here");
    }

    use super::*;

    #[test]
    fn groups_that_zabbix_does_not_have_are_named() {
        let found = json!([{ "groupid": "2", "name": "Linux servers" }, { "groupid": "7", "name": "Web" }]);
        assert!(missing_groups(&["Linux servers", "Web"], &found).is_empty());
        assert_eq!(missing_groups(&["Web", "Databases", "Old"], &found), ["Databases", "Old"]);
        assert_eq!(missing_groups(&["Web"], &json!([])), ["Web"]);
    }

    #[test]
    fn endpoints_and_versions() {
        assert_eq!(endpoint("https://zbx.example.test/zabbix/"), "https://zbx.example.test/zabbix/api_jsonrpc.php");
        assert_eq!(endpoint("https://zbx.example.test"), "https://zbx.example.test/api_jsonrpc.php");
        assert_eq!(endpoint("https://zbx.example.test/api_jsonrpc.php"), "https://zbx.example.test/api_jsonrpc.php");
        assert_eq!(parse_version("7.0.5"), Some((7, 0)));
        assert_eq!(parse_version("6.4"), Some((6, 4)));
        assert_eq!(parse_version("x"), None);
    }

    #[tokio::test]
    async fn token_with_spaces_or_odd_characters() {
        assert!(valid_token(&"0a".repeat(32)));
        // Refused before anything is sent (the address does not even exist).
        for bad in ["0a0a 0a0a", "0a0a\u{a0}0a", "t\u{f6}ken", ""] {
            let r = fetch("https://zbx.invalid", bad, &[], &Trust::default()).await;
            assert!(matches!(r, Err(LiveError::Config(_))), "{bad:?}: {r:?}");
        }
    }

    #[test]
    fn hosts_from_host_get() {
        let result = json!([
            { "hostid": "10084", "host": "Zabbix server", "name": "Zabbix server",
              "interfaces": [{ "ip": "127.0.0.1", "dns": "", "useip": "1", "main": "1", "type": "1" }] },
            { "hostid": "10500", "host": "web01", "name": "Web 01",
              "interfaces": [
                  { "ip": "10.20.0.99", "dns": "", "useip": "1", "main": "0", "type": "1" },
                  { "ip": "10.20.0.11", "dns": "", "useip": "1", "main": "1", "type": "2" },
                  { "ip": "10.20.0.12", "dns": "", "useip": "1", "main": "1", "type": "1" }] },
            { "hostid": "10501", "host": "db01", "name": "",
              "interfaces": [{ "ip": "", "dns": "db01.example.test", "useip": "0", "main": "1", "type": "1" }] },
            { "hostid": "10502", "host": "no-interface", "name": "No interface", "interfaces": [] },
            { "hostid": "10503", "host": "dup", "name": "Duplicate", "interfaces": [{ "ip": "10.20.0.12", "useip": 1, "main": 1, "type": 1 }] }
        ]);
        let (hosts, skipped) = parse_hosts(&result).unwrap();
        assert_eq!(hosts, vec![("10.20.0.12".to_string(), "Web 01".to_string()), ("db01.example.test".to_string(), "db01".to_string())]);
        assert_eq!(skipped, 2, "loopback-only server and the host without interfaces");
    }
}

/// Against a real Zabbix (scripts/test-sources-integration.sh sets the environment).
#[cfg(test)]
mod it_tests {
    use super::*;
    use crate::live::LiveError;
    use crate::net::NetError;

    #[tokio::test]
    #[ignore]
    async fn zabbix_it() {
        let url = std::env::var("ZBX_IT_URL").expect("ZBX_IT_URL");
        let token = std::env::var("ZBX_IT_TOKEN").expect("ZBX_IT_TOKEN");
        // Self-signed certificate: refused, with its fingerprint for the user to compare.
        let fp = match fetch(&url, &token, &[], &Trust::default()).await {
            Err(LiveError::Net(NetError::Untrusted { fingerprint: Some(f), changed: false, .. })) => f,
            other => panic!("expected an untrusted certificate, got {other:?}"),
        };
        let trust = Trust { extra_roots: vec![], pin_sha256: crate::net::parse_fingerprint(&fp) };
        // Monitored hosts only (old01 is disabled); the Zabbix server itself has only 127.0.0.1.
        let all = fetch(&url, &token, &[], &trust).await.unwrap();
        assert_eq!(all.hosts, vec![("10.20.0.11".to_string(), "Web 01".to_string()), ("db01.example.test".to_string(), "db01".to_string())]);
        assert_eq!(all.skipped, 1);
        let web = fetch(&url, &token, &[" Web IT ".to_string()], &trust).await.unwrap();
        assert_eq!(web.hosts, vec![("10.20.0.11".to_string(), "Web 01".to_string())]);
        // A missing group is named, also next to one that exists (never a shorter list).
        for groups in [vec!["No such group".to_string()], vec!["Web IT".to_string(), "No such group".to_string()]] {
            let r = fetch(&url, &token, &groups, &trust).await;
            assert!(matches!(&r, Err(LiveError::Api(m)) if m.contains("No such group") && !m.contains("Web IT")), "{groups:?}: {r:?}");
        }
        let wrong = "0".repeat(64);
        assert!(matches!(fetch(&url, &wrong, &[], &trust).await, Err(LiveError::Auth(_))), "a wrong token is reported as such");
        // Plain http is accepted for a server on this computer only.
        if let Ok(http) = std::env::var("ZBX_IT_HTTP_URL") {
            assert_eq!(fetch(&format!("{http}/"), &token, &[], &Trust::default()).await.unwrap().hosts.len(), 2);
        }
        eprintln!("Zabbix {}: ok", std::env::var("ZBX_IT_VERSION").unwrap_or_default());
    }
}
