//! KeePassXC (and KeePass 2 + KeePassNatMsg) connector using the local
//! keepassxc-browser protocol (see docs/integrations/KEEPASS.md for sources).
//!
//! * The external app must be running with its database unlocked. We never ask for,
//!   receive or store the KeePass master password, and never open KDBX files.
//! * Pairing ("associate") makes KeePassXC show its own dialog where the user approves
//!   and names this client. Access to entries may show KeePassXC's confirmation dialog.
//! * Messages are encrypted with NaCl crypto_box (X25519 + XSalsa20-Poly1305), libsodium
//!   "easy" layout (MAC || ciphertext). Response nonce = request nonce incremented
//!   (little-endian, like sodium_increment) and is verified.
//! * We never call `lock-database`: locking KeePass is the user's decision.

use std::time::Duration;

use async_trait::async_trait;
use base64::engine::general_purpose::STANDARD as B64;
use base64::Engine;
use crypto_box::aead::AeadInPlace;
use crypto_box::{Nonce, PublicKey, SalsaBox, SecretKey};
use serde_json::{json, Map, Value};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::sync::Mutex;
use zeroize::Zeroizing;

use super::*;
use crate::model::{KeePassAssociation, ProviderInstance, ProviderKind, ProviderSecret};
use crate::secret::scrub_json;

const MAX_MESSAGE: usize = 1024 * 1024; // KeePassXC SOCKET_BUFFER_SIZE
const T_NORMAL: Duration = Duration::from_secs(20);
const T_INTERACTIVE: Duration = Duration::from_secs(120);

// errorCode values from keepassxc-browser / KeePassXC BrowserAction.
const E_DATABASE_NOT_OPENED: i64 = 1;
const E_CLIENT_PUBLIC_KEY_NOT_RECEIVED: i64 = 3;
const E_CANNOT_DECRYPT_MESSAGE: i64 = 4;
const E_ACTION_CANCELLED_OR_DENIED: i64 = 6;
const E_ASSOCIATION_FAILED: i64 = 8;
const E_ENCRYPTION_KEY_UNRECOGNIZED: i64 = 10;
const E_NO_LOGINS_FOUND: i64 = 15;

trait Stream: AsyncRead + AsyncWrite + Unpin + Send {}
impl<T: AsyncRead + AsyncWrite + Unpin + Send> Stream for T {}

#[derive(Debug)]
enum KpError {
    Offline,
    /// The app is locking (`close`): no new connection.
    Closed,
    Timeout,
    Code(i64, String),
    Protocol(&'static str),
}

struct Conn {
    stream: Box<dyn Stream>,
    client_id: String,
    secret: SecretKey,
    public_b64: String,
    host_public: Option<PublicKey>,
    associated: bool,
    buf: Vec<u8>,
}

struct Inner {
    conn: Option<Conn>,
    associations: Vec<KeePassAssociation>,
}

pub struct KeePassProvider {
    flavor: ProviderKind,
    endpoint: Option<String>,
    inner: Mutex<Inner>,
    closed: std::sync::atomic::AtomicBool,
}

/// Windows: an endpoint override must be a local named pipe. A UNC path (\\host\pipe\x) would
/// make Windows authenticate to that host over SMB (NTLM).
fn endpoint_allowed(p: &str) -> bool {
    if cfg!(windows) {
        p.len() > 9 && p.get(..9).is_some_and(|x| x.eq_ignore_ascii_case(r"\\.\pipe\"))
    } else {
        true
    }
}

pub fn increment_nonce(n: &mut [u8; 24]) {
    for b in n.iter_mut() {
        let (v, carry) = b.overflowing_add(1);
        *b = v;
        if !carry {
            break;
        }
    }
}

fn random<const N: usize>() -> [u8; N] {
    crate::vault::rand_bytes::<N>()
}

/// libsodium crypto_box_easy layout: MAC(16) || ciphertext.
pub fn box_seal(peer: &PublicKey, own: &SecretKey, nonce: &[u8; 24], pt: &[u8]) -> Vec<u8> {
    let b = SalsaBox::new(peer, own);
    let mut buf = pt.to_vec();
    let tag = b
        .encrypt_in_place_detached(Nonce::from_slice(nonce), b"", &mut buf)
        .expect("in-memory encryption cannot fail");
    let mut out = tag.to_vec();
    out.extend_from_slice(&buf);
    out
}

pub fn box_open(peer: &PublicKey, own: &SecretKey, nonce: &[u8; 24], data: &[u8]) -> Option<Zeroizing<Vec<u8>>> {
    if data.len() < 16 {
        return None;
    }
    let b = SalsaBox::new(peer, own);
    let mut buf = Zeroizing::new(data[16..].to_vec());
    let tag = crypto_box::Tag::clone_from_slice(&data[..16]);
    b.decrypt_in_place_detached(Nonce::from_slice(nonce), b"", buf.as_mut_slice(), &tag).ok()?;
    Some(buf)
}

fn parse_error(v: &Value) -> Option<KpError> {
    let code = v.get("errorCode")?;
    let n = match code {
        Value::String(s) => s.parse().unwrap_or(-1),
        Value::Number(n) => n.as_i64().unwrap_or(-1),
        _ => -1,
    };
    let msg = v.get("error").and_then(|e| e.as_str()).unwrap_or("").chars().take(200).collect();
    Some(KpError::Code(n, msg))
}

fn host_url(scheme: &str, address: &str) -> String {
    if address.contains(':') {
        format!("{scheme}://[{address}]")
    } else {
        format!("{scheme}://{address}")
    }
}

/// URL forms tried for a host, most specific convention first.
pub fn url_variants(address: &str, port: u16) -> Vec<String> {
    let host = if address.contains(':') { format!("[{address}]") } else { address.to_string() };
    let mut v = vec![
        host_url("ssh", address),
        format!("ssh://{host}:{port}"),
        host_url("https", address),
        host_url("http", address),
        format!("{host}:{port}"),
        host.clone(),
    ];
    v.dedup();
    v
}

/// Candidate socket/pipe locations, most specific first.
fn endpoints(flavor: ProviderKind, override_path: &Option<String>) -> Vec<String> {
    if let Some(p) = override_path.as_ref().filter(|p| !p.trim().is_empty()) {
        return if endpoint_allowed(p.trim()) { vec![p.trim().to_string()] } else { vec![] };
    }
    let mut v = Vec::new();
    #[cfg(windows)]
    {
        let user = std::env::var("USERNAME").unwrap_or_default();
        match flavor {
            ProviderKind::Keepass2Natmsg => v.push(format!(r"\\.\pipe\keepassxc\{user}\kpxc_server")),
            _ => {
                // KeePassXC uses QLocalServer("/org.keepassxc.KeePassXC.BrowserServer_" + USERNAME);
                // exact Qt pipe-name mapping not yet verified on Windows: try both forms + legacy.
                v.push(format!(r"\\.\pipe\org.keepassxc.KeePassXC.BrowserServer_{user}"));
                v.push(format!(r"\\.\pipe\/org.keepassxc.KeePassXC.BrowserServer_{user}"));
                v.push(format!(r"\\.\pipe\keepassxc\{user}\org.keepassxc.KeePassXC.BrowserServer"));
            }
        }
    }
    #[cfg(target_os = "macos")]
    {
        let tmp = darwin_user_temp_dir();
        match flavor {
            ProviderKind::Keepass2Natmsg => {
                v.push(format!("{tmp}/kpxc_server"));
                v.push("/tmp/kpxc_server".into());
            }
            _ => v.push(format!("{tmp}/org.keepassxc.KeePassXC.BrowserServer")),
        }
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        let rt = std::env::var("XDG_RUNTIME_DIR").ok().filter(|s| !s.is_empty());
        match flavor {
            ProviderKind::Keepass2Natmsg => {
                if let Some(rt) = &rt {
                    v.push(format!("{rt}/kpxc_server"));
                }
                v.push("/tmp/kpxc_server".into());
            }
            _ => {
                if let Some(rt) = &rt {
                    v.push(format!("{rt}/app/org.keepassxc.KeePassXC/org.keepassxc.KeePassXC.BrowserServer"));
                    v.push(format!("{rt}/org.keepassxc.KeePassXC.BrowserServer"));
                }
                if let Ok(home) = std::env::var("HOME") {
                    v.push(format!("{home}/snap/keepassxc/common/org.keepassxc.KeePassXC.BrowserServer"));
                }
            }
        }
    }
    v
}

#[cfg(target_os = "macos")]
fn darwin_user_temp_dir() -> String {
    let mut buf = vec![0u8; 1024];
    // SAFETY: buffer is valid for buf.len() bytes; confstr writes a NUL-terminated string.
    let n = unsafe { libc::confstr(libc::_CS_DARWIN_USER_TEMP_DIR, buf.as_mut_ptr() as *mut libc::c_char, buf.len()) };
    if n == 0 || n > buf.len() {
        return std::env::var("TMPDIR").unwrap_or_else(|_| "/tmp".into()).trim_end_matches('/').to_string();
    }
    String::from_utf8_lossy(&buf[..n - 1]).trim_end_matches('/').to_string()
}

async fn open_endpoint(path: &str) -> std::io::Result<Box<dyn Stream>> {
    let untrusted = || std::io::Error::new(std::io::ErrorKind::PermissionDenied, "untrusted endpoint");
    #[cfg(unix)]
    {
        use std::os::unix::fs::{FileTypeExt, MetadataExt};
        let meta = std::fs::metadata(path)?;
        // Refuse sockets owned by another user (e.g. a fake socket planted in /tmp)...
        // SAFETY: getuid has no preconditions.
        let uid = unsafe { libc::getuid() };
        if !meta.file_type().is_socket() || meta.uid() != uid {
            return Err(untrusted());
        }
        let s = tokio::net::UnixStream::connect(path).await?;
        // ...and check the process actually listening (the path could have been swapped between
        // the check above and connect): it must run as this user.
        if s.peer_cred()?.uid() != uid {
            return Err(untrusted());
        }
        Ok(Box::new(s))
    }
    #[cfg(windows)]
    {
        if !endpoint_allowed(path) {
            return Err(untrusted());
        }
        let s = tokio::net::windows::named_pipe::ClientOptions::new().open(path)?;
        // Pipe names are machine-wide: another user (shared/RDS computer) could create this name
        // before KeePassXC starts. The server process must run as this user.
        use std::os::windows::io::AsRawHandle;
        if !win_owner::pipe_server_is_current_user(s.as_raw_handle()) {
            return Err(untrusted());
        }
        Ok(Box::new(s))
    }
}

#[cfg(windows)]
mod win_owner {
    use windows_sys::Win32::Foundation::{CloseHandle, HANDLE};
    use windows_sys::Win32::Security::{EqualSid, GetTokenInformation, TokenUser, TOKEN_QUERY, TOKEN_USER};
    use windows_sys::Win32::System::Pipes::GetNamedPipeServerProcessId;
    use windows_sys::Win32::System::Threading::{GetCurrentProcess, OpenProcess, OpenProcessToken, PROCESS_QUERY_LIMITED_INFORMATION};

    /// TOKEN_USER of a process, in a u64 buffer (pointer-aligned).
    unsafe fn token_user(process: HANDLE) -> Option<Vec<u64>> {
        let mut token: HANDLE = std::ptr::null_mut();
        if OpenProcessToken(process, TOKEN_QUERY, &mut token) == 0 {
            return None;
        }
        let mut len = 0u32;
        GetTokenInformation(token, TokenUser, std::ptr::null_mut(), 0, &mut len);
        let mut buf = vec![0u64; (len as usize).div_ceil(8).max(1)];
        let ok = GetTokenInformation(token, TokenUser, buf.as_mut_ptr().cast(), (buf.len() * 8) as u32, &mut len);
        CloseHandle(token);
        (ok != 0).then_some(buf)
    }

    pub fn pipe_server_is_current_user(pipe: std::os::windows::io::RawHandle) -> bool {
        // SAFETY: plain Win32 calls on handles we own or that the OS gives us; every handle opened
        // here is closed; the TOKEN_USER buffers outlive the SID pointers read from them.
        unsafe {
            let mut pid = 0u32;
            if GetNamedPipeServerProcessId(pipe as HANDLE, &mut pid) == 0 {
                return false;
            }
            let process = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
            if process.is_null() {
                return false;
            }
            let other = token_user(process);
            CloseHandle(process);
            let me = token_user(GetCurrentProcess());
            match (other, me) {
                (Some(a), Some(b)) => {
                    let a = &*(a.as_ptr() as *const TOKEN_USER);
                    let b = &*(b.as_ptr() as *const TOKEN_USER);
                    EqualSid(a.User.Sid, b.User.Sid) != 0
                }
                _ => false,
            }
        }
    }
}

impl Conn {
    async fn write_json(&mut self, v: &Value) -> Result<(), KpError> {
        let bytes = serde_json::to_vec(v).map_err(|_| KpError::Protocol("serialize"))?;
        if bytes.len() > MAX_MESSAGE {
            return Err(KpError::Protocol("message too large"));
        }
        // One complete write per message (KeePassXC's reader splits on read boundaries).
        self.stream.write_all(&bytes).await.map_err(|_| KpError::Offline)?;
        self.stream.flush().await.map_err(|_| KpError::Offline)
    }

    async fn read_json(&mut self) -> Result<Value, KpError> {
        let mut chunk = [0u8; 16 * 1024];
        loop {
            if !self.buf.is_empty() {
                let mut it = serde_json::Deserializer::from_slice(&self.buf).into_iter::<Value>();
                match it.next() {
                    Some(Ok(v)) => {
                        let off = it.byte_offset();
                        self.buf.drain(..off);
                        return Ok(v);
                    }
                    Some(Err(e)) if e.is_eof() => {}
                    Some(Err(_)) => {
                        self.buf.clear();
                        return Err(KpError::Protocol("invalid JSON from KeePass"));
                    }
                    None => self.buf.clear(),
                }
            }
            let n = self.stream.read(&mut chunk).await.map_err(|_| KpError::Offline)?;
            if n == 0 {
                return Err(KpError::Offline);
            }
            if self.buf.len() + n > MAX_MESSAGE * 2 {
                return Err(KpError::Protocol("response too large"));
            }
            self.buf.extend_from_slice(&chunk[..n]);
        }
    }

    /// Read until a reply for `action` arrives (KeePassXC also broadcasts unsolicited
    /// notifications such as "database-locked").
    async fn read_reply(&mut self, action: &str) -> Result<Value, KpError> {
        loop {
            let v = self.read_json().await?;
            if v.get("errorCode").is_some() || v.get("action").and_then(|a| a.as_str()) == Some(action) {
                return Ok(v);
            }
        }
    }

    async fn handshake(&mut self) -> Result<(), KpError> {
        let nonce = random::<24>();
        let msg = json!({
            "action": "change-public-keys",
            "publicKey": self.public_b64,
            "nonce": B64.encode(nonce),
            "clientID": self.client_id,
        });
        self.write_json(&msg).await?;
        let r = self.read_reply("change-public-keys").await?;
        if let Some(e) = parse_error(&r) {
            return Err(e);
        }
        let mut expected = nonce;
        increment_nonce(&mut expected);
        if r.get("nonce").and_then(|n| n.as_str()) != Some(&B64.encode(expected)) {
            return Err(KpError::Protocol("nonce mismatch"));
        }
        let pk = r
            .get("publicKey")
            .and_then(|p| p.as_str())
            .and_then(|p| B64.decode(p).ok())
            .and_then(|b| <[u8; 32]>::try_from(b.as_slice()).ok())
            .ok_or(KpError::Protocol("missing host key"))?;
        self.host_public = Some(PublicKey::from(pk));
        Ok(())
    }

    /// Encrypted request/response with nonce verification.
    async fn request(&mut self, action: &str, mut payload: Map<String, Value>, trigger_unlock: bool) -> Result<Value, KpError> {
        let host = self.host_public.clone().ok_or(KpError::Protocol("no session"))?;
        let nonce = random::<24>();
        payload.insert("action".into(), json!(action));
        // The payload may hold a password (set-login): wipe the JSON and its serialized copy.
        let mut v = Value::Object(payload);
        let pt = crate::vault::to_json_zeroizing(&v, 0).map_err(|_| KpError::Protocol("serialize"));
        scrub_json(&mut v);
        let pt = pt?;
        let ct = box_seal(&host, &self.secret, &nonce, &pt);
        let mut outer = json!({
            "action": action,
            "message": B64.encode(ct),
            "nonce": B64.encode(nonce),
            "clientID": self.client_id,
        });
        if trigger_unlock {
            outer["triggerUnlock"] = json!("true");
        }
        self.write_json(&outer).await?;
        let r = self.read_reply(action).await?;
        if let Some(e) = parse_error(&r) {
            return Err(e);
        }
        let mut expected = nonce;
        increment_nonce(&mut expected);
        let exp_b64 = B64.encode(expected);
        if r.get("nonce").and_then(|n| n.as_str()) != Some(exp_b64.as_str()) {
            return Err(KpError::Protocol("nonce mismatch"));
        }
        let data = r
            .get("message")
            .and_then(|m| m.as_str())
            .and_then(|m| B64.decode(m).ok())
            .ok_or(KpError::Protocol("missing message"))?;
        let pt = box_open(&host, &self.secret, &expected, &data).ok_or(KpError::Protocol("cannot decrypt reply"))?;
        let inner: Value = serde_json::from_slice(&pt).map_err(|_| KpError::Protocol("invalid reply"))?;
        if inner.get("nonce").and_then(|n| n.as_str()) != Some(exp_b64.as_str()) {
            return Err(KpError::Protocol("inner nonce mismatch"));
        }
        if let Some(e) = parse_error(&inner) {
            return Err(e);
        }
        Ok(inner)
    }
}

impl KeePassProvider {
    pub fn new(inst: &ProviderInstance, associations: Vec<KeePassAssociation>) -> Self {
        KeePassProvider {
            flavor: inst.kind,
            endpoint: inst.endpoint.clone(),
            inner: Mutex::new(Inner { conn: None, associations }),
            closed: std::sync::atomic::AtomicBool::new(false),
        }
    }

    fn app_name(&self) -> &'static str {
        match self.flavor {
            ProviderKind::Keepass2Natmsg => "KeePass (KeePassNatMsg)",
            _ => "KeePassXC",
        }
    }

    async fn connect(&self) -> Result<Conn, KpError> {
        if self.closed.load(std::sync::atomic::Ordering::SeqCst) {
            return Err(KpError::Closed);
        }
        for ep in endpoints(self.flavor, &self.endpoint) {
            if let Ok(stream) = open_endpoint(&ep).await {
                let secret = SecretKey::from(random::<32>());
                let public_b64 = B64.encode(secret.public_key().as_bytes());
                let mut c = Conn {
                    stream,
                    client_id: B64.encode(random::<24>()),
                    secret,
                    public_b64,
                    host_public: None,
                    associated: false,
                    buf: Vec::new(),
                };
                tokio::time::timeout(T_NORMAL, c.handshake()).await.map_err(|_| KpError::Timeout)??;
                return Ok(c);
            }
        }
        Err(KpError::Offline)
    }

    async fn ensure_conn<'a>(&self, inner: &'a mut Inner) -> Result<&'a mut Conn, KpError> {
        if self.closed.load(std::sync::atomic::Ordering::SeqCst) {
            inner.conn = None;
            return Err(KpError::Closed);
        }
        if inner.conn.is_none() {
            inner.conn = Some(self.connect().await?);
        }
        Ok(inner.conn.as_mut().expect("just set"))
    }

    /// test-associate with stored associations; marks the session associated.
    async fn ensure_associated(&self, inner: &mut Inner, trigger_unlock: bool) -> Result<(), KpError> {
        let assocs = inner.associations.clone();
        if assocs.is_empty() {
            return Err(KpError::Code(E_ASSOCIATION_FAILED, String::new()));
        }
        let conn = self.ensure_conn(inner).await?;
        if conn.associated {
            return Ok(());
        }
        let mut last = KpError::Code(E_ASSOCIATION_FAILED, String::new());
        for a in &assocs {
            let mut p = Map::new();
            p.insert("id".into(), json!(a.id));
            p.insert("key".into(), json!(a.id_key));
            match tokio::time::timeout(T_NORMAL, conn.request("test-associate", p, trigger_unlock)).await {
                Err(_) => return Err(KpError::Timeout),
                Ok(Ok(_)) => {
                    conn.associated = true;
                    return Ok(());
                }
                Ok(Err(KpError::Code(E_ASSOCIATION_FAILED, m))) => last = KpError::Code(E_ASSOCIATION_FAILED, m),
                Ok(Err(e)) => return Err(e),
            }
        }
        Err(last)
    }

    /// Run `f` with one reconnect on transport/session errors.
    async fn get_logins(&self, query: &HostQuery) -> Result<Vec<Value>, KpError> {
        let mut inner = self.inner.lock().await;
        for attempt in 0..2 {
            let res = self.get_logins_once(&mut inner, query).await;
            match res {
                Err(KpError::Offline)
                | Err(KpError::Protocol(_))
                | Err(KpError::Code(E_CLIENT_PUBLIC_KEY_NOT_RECEIVED | E_CANNOT_DECRYPT_MESSAGE | E_ENCRYPTION_KEY_UNRECOGNIZED, _))
                    if attempt == 0 =>
                {
                    inner.conn = None;
                    continue;
                }
                Err(KpError::Timeout) => {
                    // Unknown stream state after a timeout: drop the connection.
                    inner.conn = None;
                    return Err(KpError::Timeout);
                }
                other => return other,
            }
        }
        Err(KpError::Offline)
    }

    async fn get_logins_once(&self, inner: &mut Inner, query: &HostQuery) -> Result<Vec<Value>, KpError> {
        self.ensure_associated(inner, true).await?;
        let keys: Vec<Value> = inner.associations.iter().map(|a| json!({"id": a.id, "key": a.id_key})).collect();
        let conn = inner.conn.as_mut().ok_or(KpError::Offline)?;
        // KeePassXC matches by URL host; a port in the entry URL must equal the requested
        // one, and with "match URL scheme" enabled the scheme must match too. Try the forms
        // people actually store, stopping at the first that returns entries (each request
        // may show KeePassXC's access dialog only when something matches).
        for url in url_variants(&query.address, query.port) {
            let mut p = Map::new();
            p.insert("url".into(), json!(url));
            p.insert("keys".into(), Value::Array(keys.clone()));
            match tokio::time::timeout(T_INTERACTIVE, conn.request("get-logins", p, true)).await {
                Err(_) => return Err(KpError::Timeout),
                Ok(Err(KpError::Code(E_NO_LOGINS_FOUND, _))) => continue,
                Ok(Err(e)) => return Err(e),
                Ok(Ok(mut v)) => {
                    let entries = match v.get_mut("entries").map(Value::take) {
                        Some(Value::Array(a)) => a,
                        _ => vec![],
                    };
                    scrub_json(&mut v);
                    if !entries.is_empty() {
                        return Ok(entries);
                    }
                }
            }
        }
        Ok(vec![])
    }

    fn map_error(&self, e: KpError) -> (ProviderState, String, Option<ProviderAction>) {
        let app = self.app_name();
        match e {
            KpError::Offline => (
                ProviderState::Offline,
                format!("{app} is not running, or browser integration is disabled. Open {app} and retry."),
                Some(ProviderAction::OpenExternalApp),
            ),
            KpError::Timeout => (ProviderState::Error, format!("{app} did not answer in time."), Some(ProviderAction::Retry)),
            KpError::Closed => (ProviderState::Locked, "Cernux is locked.".into(), None),
            KpError::Code(E_DATABASE_NOT_OPENED, _) => (
                ProviderState::Locked,
                format!("The database is locked. Unlock it in {app} (never here), then retry."),
                Some(ProviderAction::OpenExternalApp),
            ),
            KpError::Code(E_ASSOCIATION_FAILED, _) => (
                ProviderState::AuthRequired,
                format!("Cernux is not paired with the open {app} database. Pair to continue."),
                Some(ProviderAction::Pair),
            ),
            KpError::Code(E_ACTION_CANCELLED_OR_DENIED, _) => {
                (ProviderState::Denied, format!("Access was cancelled or denied in {app}."), Some(ProviderAction::Retry))
            }
            KpError::Code(c, m) => (ProviderState::Error, format!("{app} error {c}: {m}"), Some(ProviderAction::Retry)),
            KpError::Protocol(m) => (ProviderState::Error, format!("{app} protocol error: {m}"), Some(ProviderAction::Retry)),
        }
    }
}

fn entry_str(e: &Value, k: &str) -> Option<String> {
    e.get(k).and_then(|v| v.as_str()).map(|s| s.to_string()).filter(|s| !s.is_empty())
}

#[async_trait]
impl CredentialProvider for KeePassProvider {
    fn capabilities(&self) -> Capabilities {
        Capabilities { search_by_host: true, needs_external_app: true, lockable: false, returns_secrets_with_metadata: true }
    }

    fn validate_config(&self) -> Result<(), String> {
        if let Some(p) = self.endpoint.as_deref().map(str::trim).filter(|p| !p.is_empty()) {
            if p.len() > 512 || p.chars().any(|c| c.is_control()) {
                return Err("Invalid endpoint path.".into());
            }
            if !endpoint_allowed(p) {
                return Err(r"The endpoint must be a local named pipe (\\.\pipe\...).".into());
            }
        }
        Ok(())
    }

    async fn status(&self) -> (ProviderState, Option<String>, Option<ProviderAction>) {
        let mut inner = self.inner.lock().await;
        if inner.associations.is_empty() {
            if let Err(e) = self.ensure_conn(&mut inner).await {
                inner.conn = None;
                let (s, m, a) = self.map_error(e);
                return (s, Some(m), a);
            }
            return (ProviderState::AuthRequired, Some("Not paired yet.".into()), Some(ProviderAction::Pair));
        }
        match self.ensure_associated(&mut inner, false).await {
            Ok(()) => (ProviderState::Ready, None, None),
            Err(e) => {
                if matches!(e, KpError::Offline | KpError::Timeout | KpError::Protocol(_)) {
                    inner.conn = None;
                }
                let (s, m, a) = self.map_error(e);
                (s, Some(m), a)
            }
        }
    }

    async fn authenticate(&self, _input: AuthInput) -> AuthOutcome {
        let mut inner = self.inner.lock().await;
        inner.conn = None; // fresh session for pairing
        let res: Result<KeePassAssociation, KpError> = async {
            let conn = self.ensure_conn(&mut inner).await?;
            // Fails early (and asks KeePassXC to show its unlock dialog) if locked.
            tokio::time::timeout(T_NORMAL, conn.request("get-databasehash", Map::new(), true))
                .await
                .map_err(|_| KpError::Timeout)??;
            let id_secret = SecretKey::from(random::<32>());
            let id_key = B64.encode(id_secret.public_key().as_bytes());
            drop(id_secret); // only the public identification key is ever used
            let mut p = Map::new();
            p.insert("key".into(), json!(conn.public_b64));
            p.insert("idKey".into(), json!(id_key));
            let r = tokio::time::timeout(T_INTERACTIVE, conn.request("associate", p, false))
                .await
                .map_err(|_| KpError::Timeout)??;
            let id = entry_str(&r, "id").ok_or(KpError::Protocol("missing association id"))?;
            let hash = entry_str(&r, "hash").unwrap_or_default();
            conn.associated = true;
            Ok(KeePassAssociation { id, id_key, db_hash: hash })
        }
        .await;
        match res {
            Ok(a) => {
                inner.associations.retain(|x| x.db_hash != a.db_hash || a.db_hash.is_empty());
                inner.associations.push(a);
                AuthOutcome {
                    state: ProviderState::Ready,
                    message: Some("Paired.".into()),
                    updated_secret: Some(ProviderSecret::Keepass { associations: inner.associations.clone() }),
                }
            }
            Err(e) => {
                inner.conn = None;
                let (state, m, _) = self.map_error(e);
                let state = if state == ProviderState::Denied { ProviderState::Cancelled } else { state };
                AuthOutcome { state, message: Some(m), updated_secret: None }
            }
        }
    }

    async fn save_login(&self, login: &super::NewLogin<'_>) -> Result<String, String> {
        let url = host_url("ssh", login.address);
        let mut inner = self.inner.lock().await;
        self.ensure_associated(&mut inner, true).await.map_err(|e| self.map_error(e).1)?;
        let assoc_id = inner.associations.first().map(|a| a.id.clone()).ok_or_else(|| format!("{} is not paired.", self.app_name()))?;
        {
            let conn = inner.conn.as_mut().ok_or_else(|| format!("{} is not running.", self.app_name()))?;
            let mut p = Map::new();
            p.insert("url".into(), json!(url));
            p.insert("submitUrl".into(), json!(url));
            p.insert("id".into(), json!(assoc_id));
            p.insert("login".into(), json!(login.username));
            p.insert("password".into(), json!(login.password));
            p.insert("uuid".into(), json!(""));
            match tokio::time::timeout(T_INTERACTIVE, conn.request("set-login", p, true)).await {
                Err(_) => {
                    inner.conn = None;
                    return Err(format!("{} did not answer in time.", self.app_name()));
                }
                Ok(Err(e)) => {
                    inner.conn = None;
                    return Err(self.map_error(e).1);
                }
                Ok(Ok(_)) => {}
            }
        }
        // The protocol does not return the new entry: find it (same user name and password).
        let mut entries = self
            .get_logins_once(&mut inner, &HostQuery { address: login.address.to_string(), port: login.port })
            .await
            .map_err(|e| self.map_error(e).1)?;
        let found = entries
            .iter()
            .find(|e| entry_str(e, "login").as_deref() == Some(login.username) && e.get("password").and_then(Value::as_str) == Some(login.password))
            .and_then(|e| entry_str(e, "uuid"));
        entries.iter_mut().for_each(scrub_json);
        found.ok_or_else(|| format!("The entry was saved in {} but could not be found again; search for it when connecting.", self.app_name()))
    }

    async fn search(&self, query: &HostQuery) -> SearchOutcome {
        match self.get_logins(query).await {
            Ok(mut entries) => {
                let cands = entries
                    .iter()
                    .filter_map(|e| {
                        Some(Candidate {
                            credential_ref: entry_str(e, "uuid")?,
                            title: entry_str(e, "name").unwrap_or_else(|| "(untitled)".into()),
                            username: entry_str(e, "login"),
                            location: entry_str(e, "group"),
                        })
                    })
                    .collect();
                entries.iter_mut().for_each(scrub_json);
                SearchOutcome {
                    state: ProviderState::Ready,
                    candidates: cands,
                    complete: true,
                    message: Some(format!(
                        "Matched by {}'s URL rules (KeePassXC may also report no entries when access is denied).",
                        self.app_name()
                    )),
                    action: None,
                }
            }
            Err(e) => {
                let (s, m, a) = self.map_error(e);
                SearchOutcome::not_ready(s, m, a)
            }
        }
    }

    async fn resolve(&self, credential_ref: &str, query: &HostQuery) -> Result<Resolved, ResolveError> {
        let mut entries = self.get_logins(query).await.map_err(|e| {
            let (state, message, action) = self.map_error(e);
            ResolveError::Unavailable { state, message, action }
        })?;
        let found = entries.iter_mut().find(|e| entry_str(e, "uuid").as_deref() == Some(credential_ref));
        let res = match found {
            Some(e) => match e.get("password").and_then(|p| p.as_str()).filter(|p| !p.is_empty()) {
                Some(p) => Ok(Resolved { username: entry_str(e, "login"), password: Zeroizing::new(p.to_string()), title: entry_str(e, "name") }),
                // Never send an empty password (Ctrl+Shift+P would type a bare Enter).
                None => Err(ResolveError::Unavailable {
                    state: ProviderState::Error,
                    message: format!("This {} entry has no password.", self.app_name()),
                    action: None,
                }),
            },
            // Not returned for this host: moved, deleted or access denied - cannot tell apart,
            // so never mark it stale here.
            None => Err(ResolveError::NotMatching),
        };
        entries.iter_mut().for_each(scrub_json);
        res
    }

    fn close(&self) {
        self.closed.store(true, std::sync::atomic::Ordering::SeqCst);
    }

    async fn lock(&self) {
        // Only drop our own session; KeePass itself is never locked by us.
        self.close();
        self.inner.lock().await.conn = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nonce_increment_little_endian_with_carry() {
        let mut n = [0u8; 24];
        increment_nonce(&mut n);
        assert_eq!(n[0], 1);
        let mut n = [0xffu8; 24];
        n[2] = 0x10;
        n[1] = 0xff;
        increment_nonce(&mut n);
        assert_eq!(&n[..3], &[0, 0, 0x11]);
    }

    #[test]
    fn crypto_box_layout_roundtrip() {
        let a = SecretKey::from(random::<32>());
        let b = SecretKey::from(random::<32>());
        let nonce = random::<24>();
        let ct = box_seal(&b.public_key(), &a, &nonce, b"{\"x\":1}");
        assert_eq!(ct.len(), 16 + 7);
        let pt = box_open(&a.public_key(), &b, &nonce, &ct).unwrap();
        assert_eq!(&pt[..], b"{\"x\":1}");
        let mut bad = ct.clone();
        bad[20] ^= 1;
        assert!(box_open(&a.public_key(), &b, &nonce, &bad).is_none());
    }

    #[test]
    fn error_code_string_or_number() {
        assert!(matches!(parse_error(&json!({"errorCode":"15","error":"No logins found"})), Some(KpError::Code(15, _))));
        assert!(matches!(parse_error(&json!({"errorCode":1})), Some(KpError::Code(1, _))));
        assert!(parse_error(&json!({"action":"x"})).is_none());
    }

    #[test]
    fn url_variants_cover_common_entry_forms() {
        let v = url_variants("10.0.0.1", 22);
        for u in ["ssh://10.0.0.1", "ssh://10.0.0.1:22", "https://10.0.0.1", "http://10.0.0.1", "10.0.0.1:22", "10.0.0.1"] {
            assert!(v.contains(&u.to_string()), "{u}");
        }
        assert!(url_variants("2001:db8::1", 2222).contains(&"ssh://[2001:db8::1]:2222".to_string()));
    }

    #[test]
    fn url_forms() {
        assert_eq!(host_url("ssh", "10.0.0.1"), "ssh://10.0.0.1");
        assert_eq!(host_url("ssh", "2001:db8::1"), "ssh://[2001:db8::1]");
    }

    /// Mock KeePassXC server implementing the documented protocol, to test the client
    /// end-to-end over a real Unix socket. This validates our implementation against
    /// our reading of the protocol - NOT against a real KeePassXC (see docs).
    #[cfg(unix)]
    #[tokio::test]
    async fn mock_server_pair_search_resolve() {
        use tokio::net::UnixListener;
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("kpxc.sock");
        let listener = UnixListener::bind(&path).unwrap();
        tokio::spawn(async move {
            loop {
                let (s, _) = listener.accept().await.unwrap();
                tokio::spawn(mock_conn(s));
            }
        });
        async fn mock_conn(mut s: tokio::net::UnixStream) {
            let host_secret = SecretKey::from(random::<32>());
            let mut client_pub: Option<PublicKey> = None;
            let mut associated = false;
            let mut created: Vec<Value> = Vec::new();
            let mut buf = Vec::new();
            let mut chunk = [0u8; 65536];
            loop {
                let n = s.read(&mut chunk).await.unwrap();
                if n == 0 {
                    return;
                }
                buf.extend_from_slice(&chunk[..n]);
                let req: Value = match serde_json::from_slice(&buf) {
                    Ok(v) => {
                        buf.clear();
                        v
                    }
                    Err(_) => continue,
                };
                let action = req["action"].as_str().unwrap().to_string();
                let nonce_b = B64.decode(req["nonce"].as_str().unwrap()).unwrap();
                let mut nonce: [u8; 24] = nonce_b.try_into().unwrap();
                increment_nonce(&mut nonce);
                if action == "change-public-keys" {
                    let pk: [u8; 32] = B64.decode(req["publicKey"].as_str().unwrap()).unwrap().try_into().unwrap();
                    client_pub = Some(PublicKey::from(pk));
                    let r = json!({"action": action, "publicKey": B64.encode(host_secret.public_key().as_bytes()),
                        "nonce": B64.encode(nonce), "success": "true", "version": "2.7.9"});
                    s.write_all(&serde_json::to_vec(&r).unwrap()).await.unwrap();
                    continue;
                }
                // Unsolicited broadcast before the reply, as KeePassXC may do.
                s.write_all(br#"{"action":"database-unlocked"}"#).await.unwrap();
                let cp = client_pub.clone().unwrap();
                let mut req_nonce: [u8; 24] = nonce;
                // decrypt with original nonce
                let orig: [u8; 24] = B64.decode(req["nonce"].as_str().unwrap()).unwrap().try_into().unwrap();
                let pt = box_open(&cp, &host_secret, &orig, &B64.decode(req["message"].as_str().unwrap()).unwrap()).unwrap();
                let inner: Value = serde_json::from_slice(&pt).unwrap();
                assert_eq!(inner["action"], action);
                let body = match action.as_str() {
                    "get-databasehash" => json!({"hash": "abc"}),
                    "associate" => {
                        associated = true;
                        json!({"id": "ssh-client-test", "hash": "abc"})
                    }
                    "test-associate" => {
                        if inner["id"] == "ssh-client-test" {
                            associated = true;
                            json!({"id": "ssh-client-test", "hash": "abc"})
                        } else {
                            let e = json!({"action": action, "errorCode": "8", "error": "assoc failed"});
                            s.write_all(&serde_json::to_vec(&e).unwrap()).await.unwrap();
                            continue;
                        }
                    }
                    "set-login" => {
                        assert!(associated);
                        assert_eq!(inner["id"], "ssh-client-test");
                        assert_eq!(inner["uuid"], "");
                        created.push(json!({"login": inner["login"], "name": inner["url"], "password": inner["password"], "uuid": format!("new-{}", created.len() + 1)}));
                        json!({"count": null, "entries": null, "error": ""})
                    }
                    "get-logins" => {
                        assert!(associated);
                        if inner["url"] == "ssh://10.0.0.11" {
                            let mut list = vec![
                                json!({"login": "admin", "name": "web01 admin", "password": "pw-admin", "uuid": "u1", "group": "Servers"}),
                                json!({"login": "root", "name": "web01 root", "password": "pw-root", "uuid": "u2"}),
                            ];
                            list.extend(created.iter().cloned());
                            json!({"count": list.len(), "entries": list})
                        } else {
                            let e = json!({"action": action, "errorCode": "15", "error": "No logins found"});
                            s.write_all(&serde_json::to_vec(&e).unwrap()).await.unwrap();
                            continue;
                        }
                    }
                    _ => panic!("unexpected action {action}"),
                };
                let mut body = body.as_object().unwrap().clone();
                body.insert("nonce".into(), json!(B64.encode(nonce)));
                body.insert("success".into(), json!("true"));
                let ct = box_seal(&cp, &host_secret, &req_nonce, &serde_json::to_vec(&Value::Object(body)).unwrap());
                req_nonce = nonce;
                let r = json!({"action": action, "message": B64.encode(ct), "nonce": B64.encode(req_nonce)});
                s.write_all(&serde_json::to_vec(&r).unwrap()).await.unwrap();
            }
        }

        let inst = ProviderInstance {
            id: "kp".into(),
            kind: ProviderKind::Keepassxc,
            name: "kp".into(),
            enabled: true,
            endpoint: Some(path.to_string_lossy().into()),
            server_url: None,
            cli_path: None,
            ca_cert_path: None,
            use_system_ca: true,
            remember_master_password: false,
            account: None,
            vault: None,
            key_path: None,
        };
        let p = KeePassProvider::new(&inst, vec![]);
        let q = HostQuery { address: "10.0.0.11".into(), port: 22 };
        assert_eq!(p.status().await.0, ProviderState::AuthRequired);
        let out = p.authenticate(AuthInput::None).await;
        assert_eq!(out.state, ProviderState::Ready);
        assert!(matches!(out.updated_secret, Some(ProviderSecret::Keepass { ref associations }) if associations.len() == 1));
        let s = p.search(&q).await;
        assert!(s.complete);
        assert_eq!(s.candidates.len(), 2);
        assert_eq!(s.candidates[0].username.as_deref(), Some("admin"));
        let r = p.resolve("u2", &q).await.unwrap();
        assert_eq!(&*r.password, "pw-root");
        assert!(matches!(p.resolve("zzz", &q).await, Err(ResolveError::NotMatching)));
        let none = p.search(&HostQuery { address: "10.0.0.99".into(), port: 22 }).await;
        assert!(none.complete && none.candidates.is_empty());
        // Saving a typed password creates an entry and returns its reference.
        let new = super::super::NewLogin { title: "srv", address: "10.0.0.11", port: 22, username: "deploy", password: "typed-pw" };
        let r = p.save_login(&new).await.unwrap();
        assert_eq!(r, "new-1");
        assert_eq!(&*p.resolve("new-1", &q).await.unwrap().password, "typed-pw");
    }

    #[tokio::test]
    async fn offline_when_no_endpoint() {
        let inst = ProviderInstance {
            id: "kp".into(),
            kind: ProviderKind::Keepassxc,
            name: "kp".into(),
            enabled: true,
            endpoint: Some("/nonexistent/socket/path".into()),
            server_url: None,
            cli_path: None,
            ca_cert_path: None,
            use_system_ca: true,
            remember_master_password: false,
            account: None,
            vault: None,
            key_path: None,
        };
        let p = KeePassProvider::new(&inst, vec![]);
        let s = p.search(&HostQuery { address: "10.0.0.1".into(), port: 22 }).await;
        assert_eq!(s.state, ProviderState::AuthRequired);
        assert!(!s.complete);
        assert_eq!(p.status().await.0, ProviderState::Offline);
    }
}
