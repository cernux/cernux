//! Bitwarden / Vaultwarden connector using the official `bw` CLI (spec §5.2).
//!
//! Security decisions (see docs/integrations/BITWARDEN.md):
//! * Every instance uses its own `BITWARDENCLI_APPDATA_DIR` under the app data dir, created
//!   on demand and **deleted on lock/exit/startup** (after `bw lock` + `bw logout`). The
//!   user's personal CLI configuration is never touched (A30).
//! * Personal API key (client_id/secret) is stored only inside the encrypted vault and
//!   passed via the documented `BW_CLIENTID`/`BW_CLIENTSECRET` env vars of the child only.
//! * The Bitwarden master password is passed via `--passwordenv` (child-only env var),
//!   never in argv, never persisted. `BW_SESSION` lives only in memory and is passed as
//!   child env, never as `--session` argument (visible in process lists).
//! * No shell is ever used; arguments are validated; stdin is closed; `--nointeraction`.
//! * `bw list items --search` returns secrets together with metadata: the output is parsed
//!   in the backend, reduced to metadata, and wiped (best effort).

use std::path::PathBuf;
use std::process::Stdio;
use std::time::{Duration, Instant};

use async_trait::async_trait;
use serde_json::Value;
use tokio::sync::Mutex;
use zeroize::Zeroizing;

use super::*;
use crate::discovery::text_mentions_host;
use crate::model::{ProviderInstance, ProviderSecret};
use crate::secret::{scrub_json, Sensitive};

const CMD_TIMEOUT: Duration = Duration::from_secs(90);
const SYNC_MAX_AGE: Duration = Duration::from_secs(30);
const PW_ENV: &str = "SSHC_BW_MASTER";

const PASSTHROUGH_ENV: &[&str] = &[
    "PATH", "HOME", "USERPROFILE", "APPDATA", "LOCALAPPDATA", "SystemRoot", "SYSTEMROOT", "windir", "TEMP", "TMP",
    "TMPDIR", "PATHEXT", "ComSpec", "LANG", "LC_ALL", "NODE_EXTRA_CA_CERTS", "HTTPS_PROXY", "HTTP_PROXY", "NO_PROXY",
    "https_proxy", "http_proxy", "no_proxy",
];

struct Inner {
    session: Option<Zeroizing<String>>,
    last_sync: Option<Instant>,
    /// Opt-in only (D18): master password kept in the encrypted app vault.
    stored_master: Option<Sensitive>,
}

pub struct BitwardenProvider {
    server_url: Option<String>,
    cli_path: Option<String>,
    ca_cert_path: Option<String>,
    use_system_ca: bool,
    remember_master: bool,
    client_id: Option<Sensitive>,
    client_secret: Option<Sensitive>,
    runtime_dir: PathBuf,
    inner: Mutex<Inner>,
    /// Set when the app locks (`close`): no new login/unlock may start any more, even from a task
    /// that obtained this provider before the lock.
    closed: std::sync::atomic::AtomicBool,
}

#[derive(Debug)]
enum BwErr {
    NotInstalled,
    /// `bw unlock` refused the master password (the only case where a remembered one is dropped).
    BadPassword,
    /// The server's TLS certificate is not trusted by the CLI (self-signed / private CA).
    Tls,
    Timeout,
    Failed(String),
    Locked,
    NotFound,
}

struct BwOut {
    stdout: Zeroizing<Vec<u8>>,
    stderr: String,
    ok: bool,
}

/// Remove leftover CLI runtime dirs (crash recovery). Called at startup and on lock.
pub fn cleanup_runtime(root: &std::path::Path) {
    if let Ok(rd) = std::fs::read_dir(root) {
        for e in rd.flatten() {
            let n = e.file_name().to_string_lossy().to_string();
            if n.starts_with("bw-") || n.starts_with("op-") || n.starts_with("pb-") {
                let _ = std::fs::remove_dir_all(e.path());
            }
        }
    }
}

/// System CA bundle files (Linux distributions). They include locally installed CAs
/// after `update-ca-certificates` / `update-ca-trust`.
pub fn system_ca_bundle() -> Option<&'static str> {
    if cfg!(any(windows, target_os = "macos")) {
        return None;
    }
    [
        "/etc/ssl/certs/ca-certificates.crt",
        "/etc/pki/tls/certs/ca-bundle.crt",
        "/etc/ssl/ca-bundle.pem",
        "/etc/ssl/cert.pem",
    ]
    .into_iter()
    .find(|p| std::path::Path::new(p).is_file())
}

fn extension(p: &str) -> String {
    std::path::Path::new(p).extension().map(|e| e.to_string_lossy().to_ascii_lowercase()).unwrap_or_default()
}

/// The "bw executable" field must point to the CLI (or a folder containing it).
pub fn check_cli_path(p: &str) -> Result<(), String> {
    if p.chars().any(|c| c.is_control()) || p.len() > 1024 {
        return Err("Invalid path to the bw executable.".into());
    }
    let ext = extension(p);
    if crate::model::is_certificate_path(p) {
        return Err(format!(
            "\"{p}\" is a certificate, not the Bitwarden CLI. Put it in \"CA certificate file\" and leave \"Path to bw executable\" empty (or point it to bw.exe)."
        ));
    }
    let path = std::path::Path::new(p);
    if !path.exists() {
        return Err(format!("The bw executable was not found at \"{p}\"."));
    }
    if cfg!(windows) && path.is_file() && !["exe", "cmd", "bat"].contains(&ext.as_str()) {
        return Err(format!("\"{p}\" is not an executable (expected bw.exe or bw.cmd)."));
    }
    Ok(())
}

/// Read a CA certificate file in PEM, or DER (common for .crt/.cer on Windows), and return
/// PEM text. Certificates are public data.
pub fn read_ca_as_pem(p: &str) -> Result<String, String> {
    let bytes = std::fs::metadata(p)
        .ok()
        .filter(|m| m.is_file() && m.len() <= 10 * 1024 * 1024)
        .and_then(|_| std::fs::read(p).ok())
        .ok_or_else(|| format!("Cannot read the CA certificate file \"{p}\"."))?;
    if let Ok(t) = std::str::from_utf8(&bytes) {
        if t.contains("-----BEGIN CERTIFICATE-----") {
            return Ok(t.to_string());
        }
    }
    // DER-encoded X.509 starts with a SEQUENCE (0x30) with a long-form length.
    if bytes.len() > 64 && bytes[0] == 0x30 && (bytes[1] == 0x82 || bytes[1] == 0x81) {
        use base64::Engine;
        let b64 = base64::engine::general_purpose::STANDARD.encode(&bytes);
        let mut pem = String::from("-----BEGIN CERTIFICATE-----\n");
        for chunk in b64.as_bytes().chunks(64) {
            pem.push_str(std::str::from_utf8(chunk).unwrap_or_default());
            pem.push('\n');
        }
        pem.push_str("-----END CERTIFICATE-----\n");
        return Ok(pem);
    }
    Err(format!("\"{p}\" is not an X.509 certificate (PEM or DER)."))
}

/// Node.js TLS verification failures as printed by the CLI.
pub fn is_tls_error(text: &str) -> bool {
    let t = text.to_ascii_lowercase();
    [
        "self signed certificate",
        "self-signed certificate",
        "unable to verify the first certificate",
        "unable to get local issuer certificate",
        "unable_to_verify_leaf_signature",
        "unable_to_get_issuer_cert",
        "depth_zero_self_signed_cert",
        "self_signed_cert_in_chain",
        "certificate has expired",
        "err_tls_cert_altname_invalid",
    ]
    .iter()
    .any(|m| t.contains(m))
}

fn first_line(s: &str) -> String {
    s.lines().map(str::trim).find(|l| !l.is_empty()).unwrap_or("").chars().take(200).collect()
}

fn valid_item_id(id: &str) -> bool {
    !id.is_empty() && !id.starts_with('-') && id.len() <= 64 && id.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')
}

/// Plain http only for a server on this computer: the API key would otherwise cross the network
/// in cleartext.
fn is_loopback_http(u: &str) -> bool {
    let Some(rest) = u.strip_prefix("http://") else { return false };
    let authority = rest.split('/').next().unwrap_or("");
    if authority.contains('@') {
        return false; // user-info would hide the real host
    }
    let host = if let Some(v6) = authority.strip_prefix('[') {
        v6.split(']').next().unwrap_or("")
    } else {
        authority.split(':').next().unwrap_or("")
    };
    // A real loopback IP (127.0.0.0/8, ::1) or exactly "localhost" - not "127.attacker.example".
    host.eq_ignore_ascii_case("localhost") || host.parse::<std::net::IpAddr>().is_ok_and(|ip| ip.is_loopback())
}

/// "v22.11.0" -> (22, 11, 0) for sorting nvm's folders by version (not as text).
fn node_version_key(p: &std::path::Path) -> (u32, u32, u32) {
    let name = p.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
    let mut it = name.trim_start_matches('v').split('.').map(|x| x.parse::<u32>().unwrap_or(0));
    (it.next().unwrap_or(0), it.next().unwrap_or(0), it.next().unwrap_or(0))
}

/// End a process and its children (Windows: bw.cmd -> cmd.exe -> node).
#[cfg(windows)]
pub(super) fn kill_tree(pid: u32) {
    use std::os::windows::process::CommandExt;
    let exe = std::env::var_os("SystemRoot")
        .map(|r| std::path::PathBuf::from(r).join("System32").join("taskkill.exe"))
        .unwrap_or_else(|| std::path::PathBuf::from(r"C:\Windows\System32\taskkill.exe"));
    let _ = std::process::Command::new(exe)
        .args(["/PID", &pid.to_string(), "/T", "/F"])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .creation_flags(0x0800_0000)
        .status();
}

pub fn valid_server_url(u: &str) -> bool {
    (u.starts_with("https://") || is_loopback_http(u))
        && u.len() <= 512
        && u.chars().all(|c| c.is_ascii_graphic() && !matches!(c, '"' | '\'' | '`' | '^' | '%' | '&' | '|' | '<' | '>' | '\\'))
}

fn json_str<'a>(v: &'a Value, path: &[&str]) -> Option<&'a str> {
    let mut cur = v;
    for p in path {
        cur = cur.get(p)?;
    }
    cur.as_str()
}

/// Exact, boundary-checked match of the host in URIs, name, notes and text custom fields.
pub fn item_matches_host(item: &Value, host: &str) -> bool {
    let mut texts: Vec<&str> = Vec::new();
    if let Some(n) = json_str(item, &["name"]) {
        texts.push(n);
    }
    if let Some(n) = json_str(item, &["notes"]) {
        texts.push(n);
    }
    if let Some(uris) = item.get("login").and_then(|l| l.get("uris")).and_then(|u| u.as_array()) {
        texts.extend(uris.iter().filter_map(|u| u.get("uri").and_then(|x| x.as_str())));
    }
    if let Some(fields) = item.get("fields").and_then(|f| f.as_array()) {
        // Only plain text fields (type 0); hidden fields are secrets.
        texts.extend(
            fields
                .iter()
                .filter(|f| f.get("type").and_then(|t| t.as_i64()) == Some(0))
                .filter_map(|f| f.get("value").and_then(|x| x.as_str())),
        );
    }
    texts.iter().any(|t| text_mentions_host(t, host))
}

fn candidate_from_item(item: &Value) -> Option<Candidate> {
    if item.get("type").and_then(|t| t.as_i64()) != Some(1) {
        return None; // login items only
    }
    let id = json_str(item, &["id"])?.to_string();
    let location = if item.get("organizationId").is_some_and(|o| !o.is_null()) {
        Some("Organization".to_string())
    } else if item.get("folderId").is_some_and(|o| !o.is_null()) {
        Some("Folder".to_string())
    } else {
        None
    };
    Some(Candidate {
        credential_ref: id,
        title: json_str(item, &["name"]).unwrap_or("(untitled)").to_string(),
        username: json_str(item, &["login", "username"]).map(str::to_string).filter(|s| !s.is_empty()),
        location,
    })
}

impl BitwardenProvider {
    pub fn new(inst: &ProviderInstance, client_id: Option<Sensitive>, client_secret: Option<Sensitive>, runtime_dir: PathBuf) -> Self {
        let mut norm = inst.clone();
        norm.normalize();
        let inst = &norm;
        BitwardenProvider {
            server_url: inst.server_url.clone().filter(|s| !s.trim().is_empty()),
            cli_path: inst.cli_path.as_deref().and_then(crate::model::clean_path),
            ca_cert_path: inst.ca_cert_path.as_deref().and_then(crate::model::clean_path),
            use_system_ca: inst.use_system_ca,
            client_id,
            client_secret,
            runtime_dir,
            inner: Mutex::new(Inner { session: None, last_sync: None, stored_master: None }),
            remember_master: inst.remember_master_password,
            closed: std::sync::atomic::AtomicBool::new(false),
        }
    }

    /// Candidate executables: the configured path (a file, or a folder containing bw), then
    /// PATH, then usual install locations that are missing from PATH when the app is started
    /// from a desktop menu (npm global, ~/.local/bin, snap, Homebrew, nvm, Volta...).
    fn executables(&self) -> Vec<String> {
        let names: &[&str] = if cfg!(windows) { &["bw.exe", "bw.cmd"] } else { &["bw"] };
        if let Some(p) = &self.cli_path {
            let path = std::path::Path::new(p);
            if path.is_dir() {
                return names.iter().map(|n| path.join(n).to_string_lossy().to_string()).collect();
            }
            return vec![p.clone()];
        }
        let mut v: Vec<String> = names.iter().map(|n| n.to_string()).collect();
        let home = std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE")).map(std::path::PathBuf::from);
        let mut dirs: Vec<std::path::PathBuf> = Vec::new();
        if let Some(h) = &home {
            for d in [".local/bin", ".npm-global/bin", ".volta/bin", ".bun/bin"] {
                dirs.push(h.join(d));
            }
            // nvm: newest installed Node version first.
            if let Ok(rd) = std::fs::read_dir(h.join(".nvm/versions/node")) {
                let mut vers: Vec<_> = rd.flatten().map(|e| e.path()).collect();
                vers.sort_by_key(|p| node_version_key(p)); // numeric: v22 after v9
                dirs.extend(vers.into_iter().rev().map(|p| p.join("bin")));
            }
        }
        for d in ["/usr/local/bin", "/usr/bin", "/snap/bin", "/opt/homebrew/bin", "/var/lib/flatpak/exports/bin"] {
            dirs.push(d.into());
        }
        if let Some(appdata) = std::env::var_os("APPDATA") {
            dirs.push(std::path::PathBuf::from(appdata).join("npm"));
        }
        if let Some(local) = std::env::var_os("LOCALAPPDATA") {
            dirs.push(std::path::PathBuf::from(local).join("Programs").join("Bitwarden CLI"));
        }
        for d in dirs {
            for n in names {
                let f = d.join(n);
                if f.is_file() {
                    v.push(f.to_string_lossy().to_string());
                }
            }
        }
        v.dedup();
        v
    }

    /// Human-readable reason why the executable could not be started (no secrets involved).
    fn spawn_error(exe: &str, e: &std::io::Error) -> BwErr {
        let hint = match e.kind() {
            std::io::ErrorKind::PermissionDenied => {
                if std::path::Path::new(exe).is_dir() {
                    " (this is a folder: select the bw executable)"
                } else {
                    " (not executable: on Linux/macOS run chmod +x on it)"
                }
            }
            _ => "",
        };
        BwErr::Failed(format!("could not start the Bitwarden CLI '{exe}': {e}{hint}"))
    }

    pub fn set_stored_master(&self, m: Option<Sensitive>) {
        if let Ok(mut i) = self.inner.try_lock() {
            i.stored_master = m.filter(|_| self.remember_master);
        }
    }

    /// Login (API key) + unlock with the given master password; stores the session in memory.
    async fn unlock_with(&self, inner: &mut Inner, pw: &str) -> Result<(), BwErr> {
        if self.is_closed() {
            return Err(BwErr::Locked);
        }
        self.ensure_logged_in().await?;
        let out = self.run(&["unlock", "--passwordenv", PW_ENV, "--raw"], &[(PW_ENV, pw)], None).await?;
        if !out.ok {
            if out.stderr.to_ascii_lowercase().contains("invalid master password") {
                return Err(BwErr::BadPassword);
            }
            return Err(Self::failure(&out));
        }
        let text = Zeroizing::new(String::from_utf8_lossy(&out.stdout).trim().to_string());
        // --raw prints the bare session key; tolerate the descriptive format too.
        let key = if let Some(i) = text.find("BW_SESSION=\"") {
            text[i + 12..].split('"').next().unwrap_or("").to_string()
        } else {
            text.lines().last().unwrap_or("").trim().to_string()
        };
        if key.len() < 16 || key.chars().any(|c| c.is_whitespace()) {
            return Err(BwErr::Failed("unexpected output from bw unlock".into()));
        }
        inner.session = Some(Zeroizing::new(key));
        inner.last_sync = None;
        Ok(())
    }

    /// Current session, unlocking on demand with the remembered master password (opt-in).
    async fn ensure_session(&self, inner: &mut Inner) -> Result<Zeroizing<String>, (ProviderState, String, Option<ProviderAction>)> {
        if self.is_closed() {
            return Err(Self::not_ready(BwErr::Locked));
        }
        if let Some(s) = inner.session.clone() {
            return Ok(s);
        }
        let Some(master) = inner.stored_master.clone() else {
            return Err(self.locked_outcome().await);
        };
        match self.unlock_with(inner, master.expose()).await {
            Ok(()) => Ok(inner.session.clone().unwrap_or_default()),
            Err(BwErr::BadPassword) => {
                // Probably changed in Vaultwarden: forget it for this session and ask.
                inner.stored_master = None;
                Err((
                    ProviderState::Locked,
                    "The remembered master password was rejected (changed?). Enter it again.".into(),
                    Some(ProviderAction::EnterMasterPassword),
                ))
            }
            Err(e) => Err(Self::not_ready(e)),
        }
    }

    fn ensure_runtime_dir(&self) -> Result<(), BwErr> {
        crate::vault::ensure_private_dir(&self.runtime_dir).map_err(|_| BwErr::Failed("cannot create CLI data dir".into()))
    }

    async fn run(&self, args: &[&str], env: &[(&str, &str)], session: Option<&str>) -> Result<BwOut, BwErr> {
        self.run_input(args, env, session, None).await
    }

    /// `input`: written to the CLI's standard input (secrets never go on the command line).
    async fn run_input(&self, args: &[&str], env: &[(&str, &str)], session: Option<&str>, input: Option<&[u8]>) -> Result<BwOut, BwErr> {
        // Also catches configurations saved by older versions (e.g. a certificate in the CLI path).
        self.check_paths().map_err(BwErr::Failed)?;
        self.ensure_runtime_dir()?;
        // Node reads NODE_EXTRA_CA_CERTS as PEM: write a PEM copy inside the isolated dir (the CA
        // file is read once per call).
        let ca_pem_path = match &self.ca_cert_path {
            Some(p) => {
                let pem = read_ca_as_pem(p).map_err(BwErr::Failed)?;
                let dest = self.runtime_dir.join("extra-ca.pem");
                if std::fs::read_to_string(&dest).ok().as_deref() != Some(pem.as_str()) {
                    std::fs::write(&dest, pem).map_err(|_| BwErr::Failed("cannot prepare the CA file".into()))?;
                }
                Some(dest)
            }
            None => None,
        };
        for exe in self.executables() {
            let mut cmd = tokio::process::Command::new(&exe);
            cmd.args(args)
                .arg("--nointeraction")
                .env_clear()
                .env("BITWARDENCLI_APPDATA_DIR", &self.runtime_dir)
                .stdin(if input.is_some() { Stdio::piped() } else { Stdio::null() })
                .stdout(Stdio::piped())
                .stderr(Stdio::piped())
                // Never the user's current folder: on Windows bw.cmd starts `node`, and cmd.exe
                // looks for it in the current directory first.
                .current_dir(&self.runtime_dir)
                .kill_on_drop(true);
            for k in PASSTHROUGH_ENV {
                if let Some(v) = std::env::var_os(k) {
                    cmd.env(k, v);
                }
            }
            // npm-installed CLIs are `#!/usr/bin/env node` scripts: make the folder of the
            // executable (where nvm/Volta put `node`) part of the child's PATH.
            if let Some(dir) = std::path::Path::new(&exe).parent().filter(|d| !d.as_os_str().is_empty()) {
                let mut paths = vec![dir.to_path_buf()];
                if let Some(p) = std::env::var_os("PATH") {
                    paths.extend(std::env::split_paths(&p));
                }
                if let Ok(joined) = std::env::join_paths(paths) {
                    cmd.env("PATH", joined);
                }
            }
            // Trust for self-hosted servers (documented by Bitwarden: NODE_EXTRA_CA_CERTS).
            if let Some(ca) = &ca_pem_path {
                cmd.env("NODE_EXTRA_CA_CERTS", ca);
            } else if self.use_system_ca && std::env::var_os("NODE_EXTRA_CA_CERTS").is_none() {
                if let Some(bundle) = system_ca_bundle() {
                    cmd.env("NODE_EXTRA_CA_CERTS", bundle);
                }
            }
            if self.use_system_ca {
                // Node >= 22.19 / 24.6: also read the OS store (Windows/macOS). Ignored by older Node.
                cmd.env("NODE_USE_SYSTEM_CA", "1");
            }
            for (k, v) in env {
                cmd.env(k, v);
            }
            if let Some(s) = session {
                cmd.env("BW_SESSION", s);
            }
            #[cfg(windows)]
            {
                cmd.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
                // cmd.exe: don't search the current directory for programs either.
                cmd.env("NoDefaultCurrentDirectoryInExePath", "1");
            }
            let mut child = match cmd.spawn() {
                Ok(c) => c,
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
                Err(e) => return Err(Self::spawn_error(&exe, &e)),
            };
            if let (Some(data), Some(mut stdin)) = (input, child.stdin.take()) {
                use tokio::io::AsyncWriteExt;
                stdin.write_all(data).await.map_err(|_| BwErr::Failed("Bitwarden CLI failed".into()))?;
                drop(stdin);
            }
            #[cfg(windows)]
            let pid = child.id();
            let out = match tokio::time::timeout(CMD_TIMEOUT, child.wait_with_output()).await {
                Ok(r) => r.map_err(|_| BwErr::Failed("Bitwarden CLI failed".into()))?,
                Err(_) => {
                    // kill_on_drop only stops cmd.exe for bw.cmd: end node (which has the session
                    // and secrets in its environment) too.
                    #[cfg(windows)]
                    if let Some(pid) = pid {
                        kill_tree(pid);
                    }
                    return Err(BwErr::Timeout);
                }
            };
            let stdout = Zeroizing::new(out.stdout);
            let stderr = String::from_utf8_lossy(&out.stderr).to_string();
            return Ok(BwOut { stdout, stderr, ok: out.status.success() });
        }
        Err(BwErr::NotInstalled)
    }

    /// Error from a failed command. Only TLS markers are looked for in stdout; stdout text
    /// itself is never copied into messages.
    fn failure(out: &BwOut) -> BwErr {
        if is_tls_error(&out.stderr) || is_tls_error(&String::from_utf8_lossy(&out.stdout)) {
            BwErr::Tls
        } else {
            BwErr::Failed(first_line(&out.stderr))
        }
    }

    fn classify_failure(out: &BwOut) -> BwErr {
        let e = out.stderr.to_ascii_lowercase();
        if let BwErr::Tls = Self::failure(out) {
            BwErr::Tls
        } else if e.contains("not found") {
            BwErr::NotFound
        } else if e.contains("vault is locked") || e.contains("you are not logged in") || e.contains("session") {
            BwErr::Locked
        } else {
            BwErr::Failed(first_line(&out.stderr))
        }
    }

    async fn status_str(&self, session: Option<&str>) -> Result<String, BwErr> {
        let out = self.run(&["status"], &[], session).await?;
        let v: Value = serde_json::from_slice(&out.stdout).map_err(|_| Self::failure(&out))?;
        Ok(v.get("status").and_then(|s| s.as_str()).unwrap_or("unknown").to_string())
    }

    /// Login with the personal API key inside the isolated CLI dir (does not decrypt).
    async fn ensure_logged_in(&self) -> Result<(), BwErr> {
        if self.status_str(None).await? != "unauthenticated" {
            return Ok(());
        }
        let (Some(id), Some(sec)) = (&self.client_id, &self.client_secret) else {
            return Err(BwErr::Failed("API key not configured".into()));
        };
        if let Some(url) = &self.server_url {
            let out = self.run(&["config", "server", url], &[], None).await?;
            if !out.ok {
                return Err(Self::failure(&out));
            }
        }
        let out = self
            .run(&["login", "--apikey"], &[("BW_CLIENTID", id.expose()), ("BW_CLIENTSECRET", sec.expose())], None)
            .await?;
        if !out.ok {
            return Err(Self::failure(&out));
        }
        Ok(())
    }

    async fn sync_if_needed(&self, inner: &mut Inner, session: &str) -> Result<(), BwErr> {
        if inner.last_sync.is_some_and(|t| t.elapsed() < SYNC_MAX_AGE) {
            return Ok(());
        }
        let out = self.run(&["sync"], &[], Some(session)).await?;
        if !out.ok {
            return Err(Self::classify_failure(&out));
        }
        inner.last_sync = Some(Instant::now());
        Ok(())
    }

    fn is_closed(&self) -> bool {
        self.closed.load(std::sync::atomic::Ordering::SeqCst)
    }

    /// Static checks without reading the CA file (`validate_config` also parses it).
    fn check_paths(&self) -> Result<(), String> {
        if let Some(u) = &self.server_url {
            if !valid_server_url(u) {
                return Err("Invalid server URL: use https://... (plain http:// only for a server on this computer).".into());
            }
        }
        if let Some(p) = &self.cli_path {
            check_cli_path(p)?;
        }
        Ok(())
    }

    fn not_ready(e: BwErr) -> (ProviderState, String, Option<ProviderAction>) {
        match e {
            BwErr::BadPassword => (
                ProviderState::AuthRequired,
                "Invalid master password.".into(),
                Some(ProviderAction::EnterMasterPassword),
            ),
            BwErr::NotInstalled => (
                ProviderState::NotConfigured,
                "The Bitwarden CLI (bw) was not found in PATH or the usual install folders. Install it (bitwarden.com/help/cli) or set the path to the bw executable in Settings > Password managers > Edit.".into(),
                Some(ProviderAction::Configure),
            ),
            BwErr::Tls => (
                ProviderState::Error,
                "The Bitwarden CLI does not trust the server's TLS certificate (self-signed or private CA). In Settings > Password managers > Edit, select the CA certificate file (PEM) or enable \"Trust the operating system's certificates\".".into(),
                Some(ProviderAction::Configure),
            ),
            BwErr::Timeout => (ProviderState::Offline, "The Bitwarden CLI did not answer in time.".into(), Some(ProviderAction::Retry)),
            BwErr::Locked => (
                ProviderState::Locked,
                "The vault is locked. Enter your Bitwarden/Vaultwarden master password.".into(),
                Some(ProviderAction::EnterMasterPassword),
            ),
            BwErr::NotFound => (ProviderState::NotFound, "Not found.".into(), None),
            BwErr::Failed(m) => (ProviderState::Error, format!("Bitwarden CLI: {m}"), Some(ProviderAction::Retry)),
        }
    }

    async fn locked_outcome(&self) -> (ProviderState, String, Option<ProviderAction>) {
        if self.client_id.is_none() || self.client_secret.is_none() {
            return (
                ProviderState::NotConfigured,
                "Personal API key (client_id / client_secret) not configured.".into(),
                Some(ProviderAction::Configure),
            );
        }
        Self::not_ready(BwErr::Locked)
    }
}

#[async_trait]
impl CredentialProvider for BitwardenProvider {
    fn capabilities(&self) -> Capabilities {
        Capabilities { search_by_host: true, needs_external_app: false, lockable: true, returns_secrets_with_metadata: true }
    }

    fn validate_config(&self) -> Result<(), String> {
        self.check_paths()?;
        if let Some(p) = &self.ca_cert_path {
            read_ca_as_pem(p)?;
        }
        Ok(())
    }

    async fn status(&self) -> (ProviderState, Option<String>, Option<ProviderAction>) {
        let mut inner = self.inner.lock().await;
        let session = match self.ensure_session(&mut inner).await {
            Ok(s) => s,
            Err((s, m, a)) => return (s, Some(m), a),
        };
        match self.status_str(Some(&session)).await {
            Ok(s) if s == "unlocked" => (ProviderState::Ready, None, None),
            Ok(_) => {
                inner.session = None;
                let (s, m, a) = Self::not_ready(BwErr::Locked);
                (s, Some(m), a)
            }
            Err(e) => {
                let (s, m, a) = Self::not_ready(e);
                (s, Some(m), a)
            }
        }
    }

    async fn authenticate(&self, input: AuthInput) -> AuthOutcome {
        let AuthInput::MasterPassword(pw) = input else {
            return AuthOutcome { state: ProviderState::Locked, message: Some("Master password required.".into()), updated_secret: None };
        };
        let mut inner = self.inner.lock().await;
        let res = self.unlock_with(&mut inner, pw.expose()).await;
        match res {
            Ok(()) => {
                // Opt-in (D18): remember the master password in the encrypted app vault.
                let updated_secret = match (self.remember_master, &self.client_id, &self.client_secret) {
                    (true, Some(id), Some(sec)) => {
                        inner.stored_master = Some(pw.clone());
                        Some(ProviderSecret::Bitwarden { client_id: id.clone(), client_secret: sec.clone(), master_password: Some(pw.clone()) })
                    }
                    _ => None,
                };
                drop(pw);
                AuthOutcome { state: ProviderState::Ready, message: Some("Unlocked.".into()), updated_secret }
            }
            Err(e) => {
                let (state, m, _) = Self::not_ready(e);
                let state = if state == ProviderState::Error { ProviderState::AuthRequired } else { state };
                AuthOutcome { state, message: Some(m), updated_secret: None }
            }
        }
    }

    async fn search(&self, query: &HostQuery) -> SearchOutcome {
        let mut inner = self.inner.lock().await;
        let session = match self.ensure_session(&mut inner).await {
            Ok(s) => s,
            Err((s, m, a)) => return SearchOutcome::not_ready(s, m, a),
        };
        let res: Result<Vec<Candidate>, BwErr> = async {
            self.sync_if_needed(&mut inner, &session).await?;
            let out = self.run(&["list", "items", "--search", &query.address], &[], Some(&session)).await?;
            if !out.ok {
                return Err(Self::classify_failure(&out));
            }
            let mut v: Value = serde_json::from_slice(&out.stdout).map_err(|_| BwErr::Failed("invalid JSON from bw".into()))?;
            let cands = v
                .as_array()
                .map(|items| {
                    items
                        .iter()
                        .filter(|it| item_matches_host(it, &query.address))
                        .filter_map(candidate_from_item)
                        .collect()
                })
                .unwrap_or_default();
            scrub_json(&mut v);
            Ok(cands)
        }
        .await;
        match res {
            Ok(c) => SearchOutcome { state: ProviderState::Ready, candidates: c, complete: true, message: None, action: None },
            Err(e) => {
                if matches!(e, BwErr::Locked) {
                    inner.session = None;
                }
                let (s, m, a) = Self::not_ready(e);
                SearchOutcome::not_ready(s, m, a)
            }
        }
    }

    async fn resolve(&self, credential_ref: &str, query: &HostQuery) -> Result<Resolved, ResolveError> {
        if !valid_item_id(credential_ref) {
            return Err(ResolveError::Gone);
        }
        let mut inner = self.inner.lock().await;
        let unavailable = |e: BwErr| {
            let (state, message, action) = Self::not_ready(e);
            ResolveError::Unavailable { state, message, action }
        };
        let session = match self.ensure_session(&mut inner).await {
            Ok(s) => s,
            Err((state, message, action)) => return Err(ResolveError::Unavailable { state, message, action }),
        };
        // Always fetch the current value (A16): sync if the local copy may be stale.
        self.sync_if_needed(&mut inner, &session).await.map_err(unavailable)?;
        let out = self.run(&["get", "item", credential_ref], &[], Some(&session)).await.map_err(unavailable)?;
        if !out.ok {
            return match Self::classify_failure(&out) {
                // Authoritative answer from an unlocked, synced vault.
                BwErr::NotFound => Err(ResolveError::Gone),
                e => {
                    if matches!(e, BwErr::Locked) {
                        inner.session = None;
                    }
                    Err(unavailable(e))
                }
            };
        }
        let mut item: Value = serde_json::from_slice(&out.stdout).map_err(|_| unavailable(BwErr::Failed("invalid JSON".into())))?;
        let result = if !item_matches_host(&item, &query.address) {
            Err(ResolveError::NotMatching)
        } else {
            match json_str(&item, &["login", "password"]) {
                Some(p) if !p.is_empty() => Ok(Resolved {
                    username: json_str(&item, &["login", "username"]).map(str::to_string).filter(|s| !s.is_empty()),
                    password: Zeroizing::new(p.to_string()),
                    title: json_str(&item, &["name"]).map(str::to_string),
                }),
                _ => Err(unavailable(BwErr::Failed("this entry has no password".into()))),
            }
        };
        scrub_json(&mut item);
        result
    }

    async fn save_login(&self, login: &super::NewLogin<'_>) -> Result<String, String> {
        let mut inner = self.inner.lock().await;
        let session = self.ensure_session(&mut inner).await.map_err(|(_, m, _)| m)?;
        let uri = if login.address.contains(':') { format!("ssh://[{}]", login.address) } else { format!("ssh://{}", login.address) };
        let mut item = serde_json::json!({
            "type": 1,
            "name": login.title,
            "notes": null,
            "favorite": false,
            "login": { "username": login.username, "password": login.password, "uris": [{ "match": null, "uri": uri }] },
        });
        // `bw create item` reads the base64-encoded JSON from standard input. Every copy of the
        // password (JSON value, serialized bytes, base64) is wiped after use.
        let json = crate::vault::to_json_zeroizing(&item, 0).map_err(|e| e.to_string());
        scrub_json(&mut item);
        let json = json?;
        let encoded = Zeroizing::new(base64::Engine::encode(&base64::engine::general_purpose::STANDARD, json.as_slice()).into_bytes());
        drop(json);
        let out = self.run_input(&["create", "item"], &[], Some(&session), Some(&encoded)).await.map_err(|e| Self::not_ready(e).1)?;
        if !out.ok {
            return Err(Self::not_ready(Self::classify_failure(&out)).1);
        }
        let mut created: Value = serde_json::from_slice(&out.stdout).map_err(|_| "The Bitwarden CLI gave an unexpected answer.".to_string())?;
        let id = json_str(&created, &["id"]).map(str::to_string);
        scrub_json(&mut created);
        id.ok_or_else(|| "The Bitwarden CLI gave an unexpected answer.".to_string())
    }

    fn close(&self) {
        self.closed.store(true, std::sync::atomic::Ordering::SeqCst);
    }

    async fn lock(&self) {
        self.close();
        let mut inner = self.inner.lock().await;
        inner.stored_master = None;
        if let Some(s) = inner.session.take() {
            let _ = self.run(&["lock"], &[], Some(&s)).await;
        }
        if self.runtime_dir.exists() {
            let _ = self.run(&["logout"], &[], None).await;
            let _ = std::fs::remove_dir_all(&self.runtime_dir);
        }
        inner.last_sync = None;
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use crate::model::ProviderKind;
    use std::os::unix::fs::PermissionsExt;

    /// Fake `bw` that emulates the documented CLI behaviour and records argv, so we can
    /// assert that no secret ever appears in process arguments. This is a mock: real
    /// Bitwarden/Vaultwarden validation is documented separately.
    const FAKE_BW: &str = r#"#!/bin/sh
D="$BITWARDENCLI_APPDATA_DIR"
echo "$@" >> "$D/../argv.log"
echo "${NODE_EXTRA_CA_CERTS:-none} ${NODE_USE_SYSTEM_CA:-0}" >> "$D/../ca.log"
case "$1" in
  status)
    if [ ! -f "$D/logged" ]; then echo '{"status":"unauthenticated"}';
    elif [ "$BW_SESSION" = "SESSIONKEY-0123456789" ] && [ ! -f "$D/locked" ]; then echo '{"status":"unlocked"}';
    else echo '{"status":"locked"}'; fi ;;
  config) echo "$3" > "$D/server" ;;
  login)
    [ "$BW_CLIENTID" = "user.cid" ] && [ "$BW_CLIENTSECRET" = "csecret" ] || { echo "bad key" >&2; exit 1; }
    touch "$D/logged" ;;
  unlock)
    [ "$SSHC_BW_MASTER" = "master-pw" ] || { echo "Invalid master password." >&2; exit 1; }
    rm -f "$D/locked"; printf 'SESSIONKEY-0123456789' ;;
  sync) [ "$BW_SESSION" = "SESSIONKEY-0123456789" ] || { echo "Vault is locked." >&2; exit 1; }; echo "Syncing complete." ;;
  list)
    [ "$BW_SESSION" = "SESSIONKEY-0123456789" ] || { echo "Vault is locked." >&2; exit 1; }
    cat <<'EOF'
[{"id":"id-1","type":1,"name":"web01","login":{"username":"admin","password":"P1","uris":[{"uri":"ssh://10.0.0.11"}]}},
 {"id":"id-2","type":1,"name":"web10","login":{"username":"admin","password":"P2","uris":[{"uri":"ssh://10.0.0.110"}]}},
 {"id":"id-3","type":1,"name":"root on 10.0.0.11","folderId":"f","login":{"username":"root","password":"P3"}},
 {"id":"id-4","type":2,"name":"note 10.0.0.11","notes":"10.0.0.11"}]
EOF
    ;;
  get)
    [ "$BW_SESSION" = "SESSIONKEY-0123456789" ] || { echo "Vault is locked." >&2; exit 1; }
    case "$3" in
      id-1) echo '{"id":"id-1","type":1,"name":"web01","login":{"username":"admin","password":"NEW-P1","uris":[{"uri":"ssh://10.0.0.11"}]}}' ;;
      id-2) echo '{"id":"id-2","type":1,"name":"web10","login":{"username":"admin","password":"P2","uris":[{"uri":"ssh://10.0.0.110"}]}}' ;;
      *) echo "Not found." >&2; exit 1 ;;
    esac ;;
  create)
    [ "$BW_SESSION" = "SESSIONKEY-0123456789" ] || { echo "Vault is locked." >&2; exit 1; }
    # The item comes on standard input (base64 JSON), never as an argument.
    [ "$#" -le 3 ] || { echo "unexpected argument" >&2; exit 1; }
    base64 -d > "$D/../created.json"
    echo '{"id":"new-item-1","type":1,"name":"created"}' ;;
  lock) touch "$D/locked" ;;
  logout) rm -f "$D/logged" ;;
esac
"#;

    fn provider(dir: &std::path::Path) -> BitwardenProvider {
        std::fs::write(dir.join("ca.pem"), "-----BEGIN CERTIFICATE-----\nMIIB\n-----END CERTIFICATE-----\n").unwrap();
        let exe = dir.join("bw");
        std::fs::write(&exe, FAKE_BW).unwrap();
        std::fs::set_permissions(&exe, std::fs::Permissions::from_mode(0o755)).unwrap();
        let inst = ProviderInstance {
            id: "bw1".into(),
            kind: ProviderKind::Bitwarden,
            name: "Vaultwarden".into(),
            enabled: true,
            endpoint: None,
            server_url: Some("https://vault.example.test".into()),
            cli_path: Some(exe.to_string_lossy().into()),
            ca_cert_path: Some(dir.join("ca.pem").to_string_lossy().into()),
            use_system_ca: true,
            remember_master_password: false,
            account: None,
            vault: None,
            key_path: None,
        };
        BitwardenProvider::new(
            &inst,
            Some(Sensitive::new("user.cid".into())),
            Some(Sensitive::new("csecret".into())),
            dir.join("rt").join("bw-bw1"),
        )
    }

    #[tokio::test]
    async fn full_flow_with_fake_cli() {
        let d = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(d.path().join("rt")).unwrap();
        let p = provider(d.path());
        let q = HostQuery { address: "10.0.0.11".into(), port: 22 };

        // Locked before unlock: no search possible, not a "no result".
        let s = p.search(&q).await;
        assert_eq!(s.state, ProviderState::Locked);
        assert!(!s.complete);

        // Wrong master password.
        let o = p.authenticate(AuthInput::MasterPassword(Sensitive::new("nope".into()))).await;
        assert_ne!(o.state, ProviderState::Ready);

        let o = p.authenticate(AuthInput::MasterPassword(Sensitive::new("master-pw".into()))).await;
        assert_eq!(o.state, ProviderState::Ready, "{:?}", o.message);
        assert_eq!(p.status().await.0, ProviderState::Ready);

        let s = p.search(&q).await;
        assert!(s.complete);
        let ids: Vec<_> = s.candidates.iter().map(|c| c.credential_ref.as_str()).collect();
        // id-2 (10.0.0.110) must NOT match; id-4 is not a login item.
        assert_eq!(ids, vec!["id-1", "id-3"]);

        // Current value fetched at connect time (A16).
        let r = p.resolve("id-1", &q).await.unwrap();
        assert_eq!(&*r.password, "NEW-P1");
        assert!(matches!(p.resolve("id-2", &q).await, Err(ResolveError::NotMatching)));
        assert!(matches!(p.resolve("gone-id", &q).await, Err(ResolveError::Gone)));
        assert!(matches!(p.resolve("bad id;rm", &q).await, Err(ResolveError::Gone)));

        // Saving a typed password: the item goes through stdin, never the command line.
        let new = crate::providers::NewLogin { title: "srv01", address: "10.0.0.12", port: 22, username: "deploy", password: "typed-secret-77" };
        assert_eq!(p.save_login(&new).await.unwrap(), "new-item-1");
        let created: Value = serde_json::from_slice(&std::fs::read(d.path().join("rt").join("created.json")).unwrap()).unwrap();
        assert_eq!(created["login"]["password"], "typed-secret-77");
        assert_eq!(created["login"]["uris"][0]["uri"], "ssh://10.0.0.12");
        assert_eq!(created["name"], "srv01");

        p.lock().await;
        assert!(!d.path().join("rt").join("bw-bw1").exists(), "runtime dir must be wiped on lock");
        assert_eq!(p.status().await.0, ProviderState::Locked);

        let argv = std::fs::read_to_string(d.path().join("rt").join("argv.log")).unwrap();
        for secret in ["master-pw", "csecret", "SESSIONKEY", "NEW-P1", "typed-secret-77"] {
            assert!(!argv.contains(secret), "secret {secret} leaked into argv");
        }
        assert!(argv.contains("config server https://vault.example.test"));
        let ca = std::fs::read_to_string(d.path().join("rt").join("ca.log")).unwrap();
        assert!(ca.lines().all(|l| l.ends_with("extra-ca.pem 1")), "{ca}");
        assert!(p.validate_config().is_ok());
    }

    #[tokio::test]
    async fn remembered_master_password_unlocks_after_restart() {
        let d = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(d.path().join("rt")).unwrap();
        let mk = |remember: bool| {
            let base = provider(d.path());
            let inst = ProviderInstance {
                id: "bw1".into(),
                kind: ProviderKind::Bitwarden,
                name: "Vaultwarden".into(),
                enabled: true,
                endpoint: None,
                server_url: Some("https://vault.example.test".into()),
                cli_path: base.cli_path.clone(),
                ca_cert_path: None,
                use_system_ca: false,
                remember_master_password: remember,
                account: None,
                vault: None,
                key_path: None,
            };
            BitwardenProvider::new(
                &inst,
                Some(Sensitive::new("user.cid".into())),
                Some(Sensitive::new("csecret".into())),
                d.path().join("rt").join("bw-bw1"),
            )
        };
        let q = HostQuery { address: "10.0.0.11".into(), port: 22 };
        // Not opted in: nothing to remember.
        let p = mk(false);
        let o = p.authenticate(AuthInput::MasterPassword(Sensitive::new("master-pw".into()))).await;
        assert!(o.updated_secret.is_none());
        p.lock().await;
        // Opted in: the secret to store includes the master password.
        let p = mk(true);
        let o = p.authenticate(AuthInput::MasterPassword(Sensitive::new("master-pw".into()))).await;
        let master = match o.updated_secret {
            Some(ProviderSecret::Bitwarden { master_password: Some(m), .. }) => m,
            other => panic!("{other:?}"),
        };
        p.lock().await; // app lock/exit: CLI session and data wiped
        // "Restart": new provider with the stored master password unlocks on demand.
        let p = mk(true);
        p.set_stored_master(Some(master));
        let s = p.search(&q).await;
        assert!(s.complete && !s.candidates.is_empty(), "{:?}", s.message);
        p.lock().await;
        // A wrong remembered password is forgotten and the user is asked.
        let p = mk(true);
        p.set_stored_master(Some(Sensitive::new("old-password".into())));
        let s = p.search(&q).await;
        assert_eq!(s.state, ProviderState::Locked);
        assert!(s.message.unwrap_or_default().contains("rejected"));
        let s = p.search(&q).await;
        assert_eq!(s.action, Some(ProviderAction::EnterMasterPassword));
    }

    #[test]
    fn tls_errors_are_recognised() {
        assert!(is_tls_error("request to https://vault.example.test failed, reason: self-signed certificate"));
        assert!(is_tls_error("Error: unable to get local issuer certificate"));
        assert!(is_tls_error("FetchError: ... code: 'DEPTH_ZERO_SELF_SIGNED_CERT'"));
        assert!(!is_tls_error("Invalid master password."));
    }

    #[test]
    fn ca_file_must_be_pem() {
        let d = tempfile::tempdir().unwrap();
        let p = provider(d.path());
        std::fs::write(d.path().join("ca.pem"), b"\x30\x82binary-der").unwrap();
        assert!(p.validate_config().is_err());
    }

    #[tokio::test]
    async fn not_executable_reports_reason() {
        use std::os::unix::fs::PermissionsExt;
        let d = tempfile::tempdir().unwrap();
        let p = provider(d.path());
        std::fs::set_permissions(d.path().join("bw"), std::fs::Permissions::from_mode(0o644)).unwrap();
        let o = p.authenticate(AuthInput::MasterPassword(Sensitive::new("master-pw".into()))).await;
        let m = o.message.unwrap_or_default();
        assert!(m.contains("could not start") && m.contains("chmod +x"), "{m}");
    }

    #[test]
    fn certificate_in_cli_path_is_rejected_with_hint() {
        let d = tempfile::tempdir().unwrap();
        let crt = d.path().join("vaultwarden.crt");
        std::fs::write(&crt, "x").unwrap();
        let e = check_cli_path(&crt.to_string_lossy()).unwrap_err();
        assert!(e.contains("CA certificate file"), "{e}");
    }

    #[test]
    fn der_certificate_is_converted_to_pem() {
        let d = tempfile::tempdir().unwrap();
        let der = d.path().join("ca.crt");
        let mut bytes = vec![0x30, 0x82, 0x01, 0x00];
        bytes.extend(std::iter::repeat(7u8).take(256));
        std::fs::write(&der, &bytes).unwrap();
        let pem = read_ca_as_pem(&der.to_string_lossy()).unwrap();
        assert!(pem.starts_with("-----BEGIN CERTIFICATE-----\n") && pem.trim_end().ends_with("-----END CERTIFICATE-----"));
        std::fs::write(&der, b"not a cert").unwrap();
        assert!(read_ca_as_pem(&der.to_string_lossy()).is_err());
    }

    #[test]
    fn url_and_id_validation() {
        assert!(valid_server_url("https://vault.example.test"));
        assert!(!valid_server_url("https://x\" & calc"));
        assert!(!valid_server_url("file:///etc/passwd"));
        assert!(valid_item_id("0b9c2a8e-1234-4f00-9a1b-abcdef012345"));
        assert!(!valid_item_id("--session"));
    }

    #[test]
    fn server_url_https_only_except_loopback() {
        assert!(valid_server_url("https://vault.example.test"));
        assert!(valid_server_url("http://localhost:8080"));
        assert!(valid_server_url("http://127.0.0.1/"));
        assert!(valid_server_url("http://[::1]:8000"));
        assert!(!valid_server_url("http://vault.example.test"));
        assert!(!valid_server_url("http://localhost.evil.test"));
        assert!(!valid_server_url("http://127.0.0.1@evil.test"));
        assert!(!valid_server_url("http://127.attacker.example/"));
        assert!(!valid_server_url("http://127.0.0.1.nip.io.evil.test"));
        assert!(valid_server_url("http://127.0.0.2:8080"));
    }

    #[test]
    fn nvm_versions_sort_numerically() {
        let mut v: Vec<std::path::PathBuf> = ["v9.11.2", "v22.11.0", "v18.20.4"].iter().map(std::path::PathBuf::from).collect();
        v.sort_by_key(|p| node_version_key(p));
        assert_eq!(v.last().unwrap(), std::path::Path::new("v22.11.0"));
    }
}
