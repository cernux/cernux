//! Proxmox VE: virtual machines (QEMU) and containers (LXC) with their IP address.
//!
//! * Read-only calls with an API token (`Authorization: PVEAPIToken=user@realm!name=secret`).
//!   Suggested permissions: the PVEAuditor role, plus VM.GuestAgent.Audit (Proxmox VE 9) or
//!   VM.Monitor (8) for the addresses reported by the QEMU guest agent.
//! * `/cluster/resources?type=vm` lists the guests (also on a single node). Templates are skipped.
//! * Address: for a running VM the guest agent (`agent/network-get-interfaces`), for a running
//!   container its interfaces; otherwise the static address in the configuration (cloud-init
//!   `ipconfigN` / container `netN`). Loopback, link-local and container-engine bridges
//!   (docker0, br-*, veth*...) are ignored; IPv4 is preferred.
//! * Filter: tags (any of them), or "pool:name".
//! * A guest that is still listed but shows no address now (stopped with DHCP, agent not
//!   answering, node offline) keeps its last known address. Guests on a node that is not online
//!   are not asked (each call would wait for that node). One sync takes at most 10 minutes.

use std::collections::BTreeMap;

use serde_json::Value;

use super::{dedup, usable_address, Fetched, LiveError};
use crate::net::{self, Trust};

/// Requests in parallel when asking every guest for its addresses.
const PARALLEL: usize = 8;

/// Longest one sync may take (a large cluster, slow nodes); nothing is changed past it.
pub const SYNC_DEADLINE: std::time::Duration = std::time::Duration::from_secs(600);

/// "user@realm!tokenname".
pub fn valid_token_id(id: &str) -> bool {
    let Some((user, token)) = id.split_once('!') else { return false };
    let Some((name, realm)) = user.split_once('@') else { return false };
    let ok = |s: &str| !s.is_empty() && s.len() <= 64 && s.chars().all(|c| c.is_ascii_alphanumeric() || "-_.".contains(c));
    ok(name) && ok(realm) && ok(token)
}

/// "https://pve:8006", also accepting a pasted ".../api2/json" or a trailing slash.
pub fn base(url: &str) -> String {
    let b = url.trim().trim_end_matches('/');
    b.strip_suffix("/api2/json").unwrap_or(b).to_string()
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Guest {
    pub node: String,
    pub vmid: u64,
    pub name: String,
    pub kind: String,
    pub running: bool,
    /// Its node is not online (status "unknown"): not asked for an address.
    pub offline: bool,
}

impl Guest {
    /// Key of its last known address ("qemu/100/web01"). The name is part of it: the number of a
    /// deleted guest is given to the next one created.
    pub fn key(&self) -> String {
        format!("{}/{}/{}", self.kind, self.vmid, self.name)
    }

    /// The same without the name, as saved until 0.3.6.
    fn old_key(&self) -> String {
        format!("{}/{}", self.kind, self.vmid)
    }
}

/// Nodes of `/cluster/resources?type=node` that are not online.
pub fn offline_nodes(data: &Value) -> std::collections::HashSet<String> {
    data.as_array()
        .map(|l| {
            l.iter()
                .filter(|n| n.get("type").and_then(Value::as_str).is_none_or(|t| t == "node"))
                .filter(|n| n.get("status").and_then(Value::as_str).is_some_and(|s| s != "online"))
                .filter_map(|n| n.get("node").and_then(Value::as_str).map(str::to_string))
                .collect()
        })
        .unwrap_or_default()
}

fn tags_of(v: &Value) -> Vec<String> {
    v.get("tags").and_then(Value::as_str).unwrap_or("").split([';', ',', ' ']).map(|t| t.trim().to_ascii_lowercase()).filter(|t| !t.is_empty()).collect()
}

/// Guests of `/cluster/resources?type=vm` that pass the filter (templates never do).
pub fn parse_guests(data: &Value, filter: &[String]) -> Result<Vec<Guest>, LiveError> {
    let list = data.as_array().ok_or_else(|| LiveError::Api("Proxmox: unexpected resource list.".into()))?;
    let pools: Vec<String> = filter.iter().filter_map(|f| f.trim().strip_prefix("pool:")).map(|p| p.trim().to_string()).filter(|p| !p.is_empty()).collect();
    let tags: Vec<String> = filter.iter().map(|f| f.trim()).filter(|f| !f.is_empty() && !f.starts_with("pool:")).map(str::to_ascii_lowercase).collect();
    let mut out = Vec::new();
    for v in list {
        let kind = v.get("type").and_then(Value::as_str).unwrap_or("");
        if kind != "qemu" && kind != "lxc" {
            continue;
        }
        if v.get("template").and_then(Value::as_u64).unwrap_or(0) == 1 {
            continue;
        }
        let pool = v.get("pool").and_then(Value::as_str).unwrap_or("");
        let guest_tags = tags_of(v);
        let wanted = (pools.is_empty() && tags.is_empty()) || pools.iter().any(|p| p == pool) || tags.iter().any(|t| guest_tags.contains(t));
        if !wanted {
            continue;
        }
        let (Some(node), Some(vmid)) = (v.get("node").and_then(Value::as_str), v.get("vmid").and_then(Value::as_u64)) else { continue };
        let name = v.get("name").and_then(Value::as_str).map(str::to_string).unwrap_or_else(|| format!("{kind} {vmid}"));
        let status = v.get("status").and_then(Value::as_str);
        out.push(Guest { node: node.to_string(), vmid, name, kind: kind.to_string(), running: status == Some("running"), offline: status == Some("unknown") });
    }
    Ok(out)
}

/// Interfaces that are not the guest's own network: loopback and container-engine bridges.
fn ignored_interface(name: &str) -> bool {
    let n = name.to_ascii_lowercase();
    n == "lo" || ["docker", "br-", "veth", "virbr", "cni", "flannel", "cali", "kube", "lxc", "podman", "cilium", "vxlan"].iter().any(|p| n.starts_with(p))
}

/// Best address of a list of (interface, address): IPv4 first, in interface order. Only IP
/// addresses: whoever runs the guest writes what its agent answers, and a name would be looked up.
fn pick(addrs: &[(String, String)]) -> Option<String> {
    let usable: Vec<String> = addrs.iter().filter(|(i, _)| !ignored_interface(i)).map(|(_, a)| a.split('/').next().unwrap_or("")).filter(|a| a.trim().parse::<std::net::IpAddr>().is_ok()).filter_map(usable_address).collect();
    usable.iter().find(|a| !a.contains(':')).or_else(|| usable.first()).cloned()
}

/// `agent/network-get-interfaces` of a QEMU VM.
pub fn address_from_agent(data: &Value) -> Option<String> {
    let ifaces = data.get("result").and_then(Value::as_array)?;
    let mut addrs = Vec::new();
    for i in ifaces {
        let name = i.get("name").and_then(Value::as_str).unwrap_or("").to_string();
        for a in i.get("ip-addresses").and_then(Value::as_array).map(Vec::as_slice).unwrap_or_default() {
            if let Some(ip) = a.get("ip-address").and_then(Value::as_str) {
                addrs.push((name.clone(), ip.to_string()));
            }
        }
    }
    pick(&addrs)
}

/// `lxc/<id>/interfaces` of a running container.
pub fn address_from_lxc_interfaces(data: &Value) -> Option<String> {
    let mut addrs = Vec::new();
    for i in data.as_array()? {
        let name = i.get("name").and_then(Value::as_str).unwrap_or("").to_string();
        for k in ["inet", "inet6"] {
            if let Some(ip) = i.get(k).and_then(Value::as_str) {
                addrs.push((name.clone(), ip.to_string()));
            }
        }
    }
    pick(&addrs)
}

/// Static address in a guest's configuration: cloud-init `ipconfigN: ip=10.0.0.5/24,gw=...`
/// (VMs) or `netN: name=eth0,...,ip=10.0.0.5/24` (containers). "dhcp" has no address.
pub fn address_from_config(data: &Value) -> Option<String> {
    let obj = data.as_object()?;
    let mut keys: Vec<&String> = obj.keys().filter(|k| k.starts_with("ipconfig") || k.starts_with("net")).collect();
    keys.sort();
    let mut addrs = Vec::new();
    for k in keys {
        let Some(val) = obj.get(k).and_then(Value::as_str) else { continue };
        let iface = val.split(',').find_map(|p| p.strip_prefix("name=")).unwrap_or(k).to_string();
        for part in val.split(',') {
            if let Some(ip) = part.strip_prefix("ip=").or_else(|| part.strip_prefix("ip6=")) {
                if !matches!(ip, "dhcp" | "auto" | "manual") {
                    addrs.push((iface.clone(), ip.to_string()));
                }
            }
        }
    }
    pick(&addrs)
}

struct Api {
    base: String,
    auth: zeroize::Zeroizing<String>,
    http: net::Client,
}

impl Api {
    /// GET `path`; `Ok(None)` for a "not available" answer (agent not running, no permission on
    /// that guest, guest gone), which only means "no address from this call".
    async fn get(&self, path: &str) -> Result<Option<Value>, LiveError> {
        let url = format!("{}/api2/json{path}", self.base);
        let resp = self.http.request("GET", &url, &[("authorization", self.auth.as_str())], None).await?;
        match resp.status {
            200 => {}
            401 => return Err(LiveError::Auth("Proxmox refused the API token: wrong token ID or secret, or expired.".into())),
            403 | 500 | 501 | 595 | 596 => return Ok(None),
            404 => return Err(LiveError::Api(format!("No Proxmox VE API at {} (check the address and port, usually :8006).", self.base))),
            s => return Err(LiveError::Api(format!("Proxmox answered HTTP {s}."))),
        }
        let v: Value = serde_json::from_slice(&resp.body).map_err(|_| LiveError::Api(format!("The answer from {} is not the Proxmox VE API.", self.base)))?;
        Ok(v.get("data").cloned())
    }

    async fn address(&self, g: &Guest) -> Result<Option<String>, LiveError> {
        let enc = |s: &str| s.chars().filter(|c| c.is_ascii_alphanumeric() || "-_.".contains(*c)).collect::<String>();
        let node = enc(&g.node);
        if g.running {
            let live = if g.kind == "qemu" {
                self.get(&format!("/nodes/{node}/qemu/{}/agent/network-get-interfaces", g.vmid)).await?.as_ref().and_then(address_from_agent)
            } else {
                self.get(&format!("/nodes/{node}/lxc/{}/interfaces", g.vmid)).await?.as_ref().and_then(address_from_lxc_interfaces)
            };
            if live.is_some() {
                return Ok(live);
            }
        }
        Ok(self.get(&format!("/nodes/{node}/{}/{}/config", g.kind, g.vmid)).await?.as_ref().and_then(address_from_config))
    }
}

/// `known`: last known address of each guest (from the previous sync), kept for a guest that is
/// still listed but shows no address now.
pub async fn fetch(url: &str, token_id: &str, secret: &str, filter: &[String], known: &BTreeMap<String, String>, trust: &Trust) -> Result<Fetched, LiveError> {
    fetch_within(url, token_id, secret, filter, known, trust, SYNC_DEADLINE).await
}

async fn fetch_within(
    url: &str,
    token_id: &str,
    secret: &str,
    filter: &[String],
    known: &BTreeMap<String, String>,
    trust: &Trust,
    deadline: std::time::Duration,
) -> Result<Fetched, LiveError> {
    if !valid_token_id(token_id) {
        return Err(LiveError::Config("Proxmox token ID: user@realm!tokenname.".into()));
    }
    if secret.is_empty() || !secret.chars().all(|c| c.is_ascii_graphic()) || secret.len() > 200 {
        return Err(LiveError::Config("The Proxmox token secret contains spaces or invalid characters: copy it again.".into()));
    }
    let api = Api { base: base(url), auth: zeroize::Zeroizing::new(format!("PVEAPIToken={token_id}={secret}")), http: net::Client::new(trust.clone()) };
    match tokio::time::timeout(deadline, fetch_guests(api, filter, known)).await {
        Ok(r) => r,
        Err(_) => Err(LiveError::Api(format!(
            "Guest addresses not received within {} minutes: nothing was changed. Use a filter or check the nodes.",
            deadline.as_secs() / 60
        ))),
    }
}

async fn fetch_guests(api: Api, filter: &[String], known: &BTreeMap<String, String>) -> Result<Fetched, LiveError> {
    let data = api.get("/cluster/resources?type=vm").await?.ok_or_else(|| LiveError::Auth("The token may not list the guests: give it the PVEAuditor role.".into()))?;
    let mut guests = parse_guests(&data, filter)?;
    if guests.len() > super::MAX_HOSTS {
        return Err(LiveError::Api(format!("Proxmox lists {} guests: use a filter (tags or pool).", guests.len())));
    }
    // Guests of a node that is not online cannot answer (each call would wait for that node).
    // Not available (old version, no permission): every guest is asked.
    if guests.iter().any(|g| !g.offline) {
        match api.get("/cluster/resources?type=node").await {
            Ok(Some(nodes)) => {
                let off = offline_nodes(&nodes);
                guests.iter_mut().filter(|g| off.contains(&g.node)).for_each(|g| g.offline = true);
            }
            Err(e @ LiveError::Auth(_)) => return Err(e),
            _ => {}
        }
    }
    let total = guests.len();
    let api = std::sync::Arc::new(api);
    let sem = std::sync::Arc::new(tokio::sync::Semaphore::new(PARALLEL));
    let mut set = tokio::task::JoinSet::new();
    for (i, g) in guests.into_iter().enumerate() {
        let api = api.clone();
        let sem = sem.clone();
        set.spawn(async move {
            if g.offline {
                return (i, g, Ok(None));
            }
            let _permit = sem.acquire_owned().await;
            let r = api.address(&g).await;
            (i, g, r)
        });
    }
    let mut results = Vec::new();
    let mut failed = 0;
    let mut first_error = None;
    while let Some(r) = set.join_next().await {
        let (i, g, r) = r.map_err(|_| LiveError::Api("internal error".into()))?;
        let current = match r {
            Ok(a) => a,
            // A refused token stops everything; any other problem only concerns this guest.
            Err(e @ LiveError::Auth(_)) => return Err(e),
            Err(e) => {
                failed += 1;
                if first_error.is_none() {
                    first_error = Some(e);
                }
                None
            }
        };
        results.push((i, g, current));
    }
    // A few guests failing (a reset connection, one node slow): they keep their last address.
    // Most of them failing: the server has a problem, and this answer is not used.
    if failed * 2 > total {
        return Err(first_error.unwrap_or_else(|| LiveError::Api("internal error".into())));
    }
    // Same order as Proxmox lists the guests.
    results.sort_by_key(|(i, _, _)| *i);
    Ok(assign(results.into_iter().map(|(_, g, a)| (g, a)).collect(), known))
}

/// The address and name of each guest, from what they answered now (`current`) and the last
/// known addresses. A guest says its own address, so one of them can claim another's: the guest
/// that had the address before keeps it, and when that does not settle it the host gets both
/// names, never just the name of the one that claims it.
fn assign(results: Vec<(Guest, Option<String>)>, known: &BTreeMap<String, String>) -> Fetched {
    let last = |g: &Guest| known.get(&g.key()).or_else(|| known.get(&g.old_key())).cloned();
    let mut claims: BTreeMap<String, Vec<(String, String, bool)>> = BTreeMap::new();
    for (g, a) in results.iter().filter_map(|(g, a)| a.clone().map(|a| (g, a))) {
        let had = last(g).as_ref() == Some(&a);
        claims.entry(a).or_default().push((g.key(), g.name.clone(), had));
    }
    for c in claims.values_mut() {
        if c.iter().any(|(_, _, had)| *had) {
            c.retain(|(_, _, had)| *had);
        }
    }
    let mut hosts = Vec::new();
    let mut now_known = BTreeMap::new();
    let mut skipped = 0;
    for (g, current) in results {
        let key = g.key();
        match current.or_else(|| last(&g)) {
            Some(a) => match claims.get(&a) {
                Some(c) => {
                    // Its own (or shared), or another guest's: then only remembered if it was
                    // this one's before (switched off meanwhile), so it is not lost to the other.
                    let mine = c.iter().any(|(k, _, _)| *k == key);
                    if mine || last(&g).as_ref() == Some(&a) {
                        now_known.insert(key, a.clone());
                    }
                    if mine {
                        let names: Vec<&str> = c.iter().map(|(_, n, _)| n.as_str()).collect();
                        hosts.push((a, names.join(" or ")));
                    } else {
                        skipped += 1;
                    }
                }
                // Its last known address, which no guest says is its own now.
                None => {
                    now_known.insert(key, a.clone());
                    hosts.push((a, g.name));
                }
            },
            None => skipped += 1,
        }
    }
    dedup(&mut hosts);
    Fetched { hosts, skipped, known: now_known }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn token_ids_and_base() {
        assert!(valid_token_id("cernux@pve!sync"));
        assert!(valid_token_id("root@pam!cernux-ro"));
        for bad in ["cernux", "cernux@pve", "@pve!x", "a@pve!", "a b@pve!x", "a@pve!x=secret"] {
            assert!(!valid_token_id(bad), "{bad}");
        }
        assert_eq!(base("https://pve.example.test:8006/api2/json/"), "https://pve.example.test:8006");
        assert_eq!(base("https://pve.example.test:8006/"), "https://pve.example.test:8006");
    }

    fn resources() -> Value {
        json!([
            { "id": "qemu/100", "type": "qemu", "vmid": 100, "name": "web01", "node": "pve1", "status": "running", "tags": "web;prod" },
            { "id": "qemu/101", "type": "qemu", "vmid": 101, "name": "tpl", "node": "pve1", "status": "stopped", "template": 1 },
            { "id": "lxc/200", "type": "lxc", "vmid": 200, "name": "dns01", "node": "pve2", "status": "running", "pool": "infra" },
            { "id": "qemu/102", "type": "qemu", "vmid": 102, "name": "db01", "node": "pve2", "status": "stopped", "tags": "prod" },
            { "id": "node/pve1", "type": "node", "node": "pve1" },
            { "id": "storage/pve1/local", "type": "storage", "node": "pve1" }
        ])
    }

    #[test]
    fn guests_and_filters() {
        let all = parse_guests(&resources(), &[]).unwrap();
        assert_eq!(all.iter().map(|g| g.name.as_str()).collect::<Vec<_>>(), vec!["web01", "dns01", "db01"]);
        let prod = parse_guests(&resources(), &["PROD".into()]).unwrap();
        assert_eq!(prod.iter().map(|g| g.vmid).collect::<Vec<_>>(), vec![100, 102]);
        let infra = parse_guests(&resources(), &["pool:infra".into()]).unwrap();
        assert_eq!(infra.iter().map(|g| (g.vmid, g.kind.as_str(), g.running)).collect::<Vec<_>>(), vec![(200, "lxc", true)]);
        assert!(parse_guests(&json!({}), &[]).is_err());
    }

    #[test]
    fn addresses() {
        let agent = json!({ "result": [
            { "name": "lo", "ip-addresses": [{ "ip-address-type": "ipv4", "ip-address": "127.0.0.1", "prefix": 8 }] },
            { "name": "docker0", "ip-addresses": [{ "ip-address-type": "ipv4", "ip-address": "172.17.0.1", "prefix": 16 }] },
            { "name": "ens18", "ip-addresses": [
                { "ip-address-type": "ipv6", "ip-address": "fe80::1", "prefix": 64 },
                { "ip-address-type": "ipv6", "ip-address": "2001:db8::11", "prefix": 64 },
                { "ip-address-type": "ipv4", "ip-address": "10.20.0.11", "prefix": 24 }] }
        ]});
        assert_eq!(address_from_agent(&agent).as_deref(), Some("10.20.0.11"));
        let v6only = json!({ "result": [{ "name": "eth0", "ip-addresses": [{ "ip-address": "2001:db8::12" }] }] });
        assert_eq!(address_from_agent(&v6only).as_deref(), Some("2001:db8::12"));
        let lxc = json!([{ "name": "lo", "inet": "127.0.0.1/8" }, { "name": "eth0", "inet": "10.20.0.53/24", "inet6": "2001:db8::53/64" }]);
        assert_eq!(address_from_lxc_interfaces(&lxc).as_deref(), Some("10.20.0.53"));
        let vm_cfg = json!({ "name": "db01", "ipconfig0": "ip=10.20.0.21/24,gw=10.20.0.1", "ipconfig1": "ip=dhcp", "net0": "virtio=AA:BB:CC:DD:EE:FF,bridge=vmbr0" });
        assert_eq!(address_from_config(&vm_cfg).as_deref(), Some("10.20.0.21"));
        let ct_cfg = json!({ "hostname": "dns01", "net0": "name=eth0,bridge=vmbr0,hwaddr=AA:BB:CC:DD:EE:01,ip=10.20.0.54/24,gw=10.20.0.1,type=veth" });
        assert_eq!(address_from_config(&ct_cfg).as_deref(), Some("10.20.0.54"));
        assert_eq!(address_from_config(&json!({ "net0": "name=eth0,bridge=vmbr0,ip=dhcp" })), None);
    }

    /// Against a server that answers like the documented Proxmox VE API.
    #[tokio::test]
    async fn fetch_from_a_simulated_proxmox() {
        use crate::net::testing::*;
        let p = pki();
        let asked: std::sync::Arc<std::sync::Mutex<Vec<String>>> = Default::default();
        let log = asked.clone();
        let port = serve_with(&p, move |r| {
            log.lock().unwrap().push(r.path.clone());
            if r.header("authorization") != Some("PVEAPIToken=cernux@pve!sync=11111111-2222-3333-4444-555555555555") {
                return ("401 authentication failure", b"{\"data\":null}".to_vec());
            }
            let body = match (r.method.as_str(), r.path.as_str()) {
                ("GET", "/api2/json/cluster/resources?type=vm") => json!({ "data": [
                    { "type": "qemu", "vmid": 100, "name": "web01", "node": "pve1", "status": "running", "tags": "web" },
                    { "type": "lxc", "vmid": 200, "name": "dns01", "node": "pve2", "status": "running" },
                    { "type": "qemu", "vmid": 102, "name": "db01", "node": "pve2", "status": "stopped", "tags": "db" },
                    { "type": "qemu", "vmid": 103, "name": "nobody", "node": "pve2", "status": "running" },
                    { "type": "qemu", "vmid": 104, "name": "flaky", "node": "pve1", "status": "running", "tags": "flaky" },
                    { "type": "qemu", "vmid": 300, "name": "far", "node": "pve3", "status": "unknown" },
                    { "type": "qemu", "vmid": 900, "name": "tpl", "node": "pve1", "status": "stopped", "template": 1 }
                ]}),
                ("GET", "/api2/json/cluster/resources?type=node") => json!({ "data": [
                    { "type": "node", "node": "pve1", "status": "online" },
                    { "type": "node", "node": "pve2", "status": "online" },
                    { "type": "node", "node": "pve3", "status": "offline" }
                ]}),
                ("GET", "/api2/json/nodes/pve1/qemu/100/agent/network-get-interfaces") => json!({ "data": { "result": [
                    { "name": "lo", "ip-addresses": [{ "ip-address": "127.0.0.1" }] },
                    { "name": "ens18", "ip-addresses": [{ "ip-address": "10.20.0.11" }] }
                ]}}),
                ("GET", "/api2/json/nodes/pve2/lxc/200/interfaces") => json!({ "data": [{ "name": "eth0", "inet": "10.20.0.53/24" }] }),
                ("GET", "/api2/json/nodes/pve2/qemu/102/config") => json!({ "data": { "ipconfig0": "ip=10.20.0.21/24,gw=10.20.0.1" } }),
                // VM 103: guest agent not running, DHCP: no address anywhere.
                ("GET", "/api2/json/nodes/pve2/qemu/103/agent/network-get-interfaces") => return ("500 QEMU guest agent is not running", b"{\"data\":null}".to_vec()),
                ("GET", "/api2/json/nodes/pve2/qemu/103/config") => json!({ "data": { "ipconfig0": "ip=dhcp" } }),
                // VM 104: an answer that makes no sense (only this guest is affected).
                ("GET", "/api2/json/nodes/pve1/qemu/104/agent/network-get-interfaces") => return ("418 I'm a teapot", b"{}".to_vec()),
                _ => return ("404 Not Found", b"{\"data\":null}".to_vec()),
            };
            ("200 OK", serde_json::to_vec(&body).unwrap())
        })
        .await;
        let url = format!("https://127.0.0.1:{port}/");
        let secret = "11111111-2222-3333-4444-555555555555";
        let none = BTreeMap::new();
        let f = fetch(&url, "cernux@pve!sync", secret, &[], &none, &pinned(&p)).await.unwrap();
        assert_eq!(
            f.hosts,
            vec![("10.20.0.11".to_string(), "web01".to_string()), ("10.20.0.53".to_string(), "dns01".to_string()), ("10.20.0.21".to_string(), "db01".to_string())]
        );
        assert_eq!(f.skipped, 3, "no address (103), a failed answer (104), offline node (300)");
        assert!(!asked.lock().unwrap().iter().any(|p| p.contains("/nodes/pve3/")), "guests of an offline node are not asked");

        // Next sync: guests still listed without an address keep their last known one; guests
        // no longer listed are forgotten.
        let mut known = f.known.clone();
        known.extend([("qemu/103", "10.20.0.99"), ("qemu/104", "10.20.0.40"), ("qemu/300", "10.20.0.30"), ("qemu/999", "10.9.9.9")].map(|(k, a)| (k.to_string(), a.to_string())));
        let g = fetch(&url, "cernux@pve!sync", secret, &[], &known, &pinned(&p)).await.unwrap();
        let names: Vec<(&str, &str)> = g.hosts.iter().map(|(a, n)| (a.as_str(), n.as_str())).collect();
        assert_eq!(names, vec![("10.20.0.11", "web01"), ("10.20.0.53", "dns01"), ("10.20.0.21", "db01"), ("10.20.0.99", "nobody"), ("10.20.0.40", "flaky"), ("10.20.0.30", "far")]);
        assert_eq!(g.skipped, 0);
        assert_eq!(g.known.len(), 6);
        assert!(!g.known.contains_key("qemu/999"));
        assert_eq!(g.known.get("qemu/103/nobody").map(String::as_str), Some("10.20.0.99"), "kept under its name from now on");
        // The number given to another guest, and an address another guest has now: not used.
        let stale = BTreeMap::from([("qemu/103/deleted", "10.20.0.99"), ("qemu/104/flaky", "10.20.0.11")].map(|(k, a)| (k.to_string(), a.to_string())));
        let h = fetch(&url, "cernux@pve!sync", secret, &[], &stale, &pinned(&p)).await.unwrap();
        assert_eq!((h.hosts.len(), h.skipped), (3, 3));
        assert_eq!(h.hosts[0], ("10.20.0.11".to_string(), "web01".to_string()));

        let web = fetch(&url, "cernux@pve!sync", secret, &["web".to_string()], &none, &pinned(&p)).await.unwrap();
        assert_eq!(web.hosts.len(), 1);
        // Most guests failing: the answer is not used.
        assert!(matches!(fetch(&url, "cernux@pve!sync", secret, &["flaky".to_string()], &none, &pinned(&p)).await, Err(LiveError::Api(_))));
        assert!(matches!(fetch(&url, "cernux@pve!sync", "wrong", &[], &none, &pinned(&p)).await, Err(LiveError::Auth(_))));
        assert!(matches!(fetch(&url, "cernux@pve!sync", "bad secret", &[], &none, &pinned(&p)).await, Err(LiveError::Config(_))));
        assert!(matches!(fetch(&url, "cernux@pve!sync", secret, &[], &none, &crate::net::Trust::default()).await, Err(LiveError::Net(crate::net::NetError::Untrusted { .. }))));
        // The deadline of one sync.
        match fetch_within(&url, "cernux@pve!sync", secret, &[], &none, &pinned(&p), std::time::Duration::ZERO).await {
            Err(LiveError::Api(m)) => assert!(m.contains("nothing was changed"), "{m}"),
            other => panic!("expected the deadline error, got {other:?}"),
        }
    }

    #[test]
    fn a_guest_cannot_take_the_name_of_another_ones_address() {
        let g = |vmid: u64, name: &str| Guest { node: "n".into(), vmid, name: name.into(), kind: "qemu".into(), running: true, offline: false };
        let a = |s: &str| Some(s.to_string());
        let host = |f: &Fetched| f.hosts.clone();
        let own = |v: &[(&str, &str)]| v.iter().map(|(x, y)| (x.to_string(), y.to_string())).collect::<Vec<_>>();
        // Normal, then "test" (listed first) says it has db01's address.
        let f = assign(vec![(g(1, "test"), a("10.0.0.9")), (g(2, "db01"), a("10.0.0.5"))], &BTreeMap::new());
        assert_eq!(host(&f), own(&[("10.0.0.9", "test"), ("10.0.0.5", "db01")]));
        let f = assign(vec![(g(1, "test"), a("10.0.0.5")), (g(2, "db01"), a("10.0.0.5"))], &f.known);
        assert_eq!((host(&f), f.skipped), (own(&[("10.0.0.5", "db01")]), 1));
        // Still so at the next sync.
        let f = assign(vec![(g(1, "test"), a("10.0.0.5")), (g(2, "db01"), a("10.0.0.5"))], &f.known);
        assert_eq!(host(&f), own(&[("10.0.0.5", "db01")]));
        // db01 is off: the address is the other's meanwhile (DHCP gives it to another guest);
        // when it is back, neither name alone.
        let f = assign(vec![(g(1, "test"), a("10.0.0.5")), (g(2, "db01"), None)], &f.known);
        assert_eq!((host(&f), f.skipped), (own(&[("10.0.0.5", "test")]), 1));
        let f = assign(vec![(g(1, "test"), a("10.0.0.5")), (g(2, "db01"), a("10.0.0.5"))], &f.known);
        assert_eq!(host(&f), own(&[("10.0.0.5", "test or db01")]));
        // Never seen before: both names.
        let f = assign(vec![(g(1, "test"), a("10.0.0.5")), (g(2, "db01"), a("10.0.0.5"))], &BTreeMap::new());
        assert_eq!(host(&f), own(&[("10.0.0.5", "test or db01")]));
        // A name instead of an address is not one.
        let named = json!({ "result": [{ "name": "ens18", "ip-addresses": [{ "ip-address": "db01.example.test" }] }] });
        assert_eq!(address_from_agent(&named), None);
    }

    #[test]
    fn offline_node_list() {
        let nodes = json!([{ "type": "node", "node": "a", "status": "online" }, { "type": "node", "node": "b", "status": "offline" }, { "node": "c" }]);
        assert_eq!(offline_nodes(&nodes).into_iter().collect::<Vec<_>>(), vec!["b".to_string()]);
        let g = parse_guests(&json!([{ "type": "qemu", "vmid": 7, "node": "b", "status": "unknown" }]), &[]).unwrap();
        assert!(g[0].offline && !g[0].running);
        assert_eq!(g[0].key(), "qemu/7/qemu 7");
    }
}
