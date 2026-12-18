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
/// The key exchange that opens a connection: KeePassXC answers it at once, without asking.
const T_HANDSHAKE: Duration = if cfg!(test) { Duration::from_millis(300) } else { Duration::from_secs(5) };
const T_NORMAL: Duration = Duration::from_secs(20);
const T_INTERACTIVE: Duration = Duration::from_secs(120);

/// An answer without entries that took this long: the user was asked and said no (KeePassXC itself
/// answers in a few milliseconds).
const ASKED: Duration = Duration::from_millis(700);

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
    /// It took the connection but did not answer the key exchange (hanging), now or before:
    /// skipped until it answers (D49).
    Unanswered,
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
    /// A request was sent and its reply not read yet. Found set by the next request when the one
    /// before was abandoned (the user cancelled the connection while KeePassXC was asking): its
    /// reply would be taken for the new one's.
    waiting: bool,
}

struct Inner {
    conn: Option<Conn>,
    associations: Vec<KeePassAssociation>,
}

pub struct KeePassProvider {
    id: String,
    learned: SharedLearned,
    flavor: ProviderKind,
    endpoint: Option<String>,
    inner: Mutex<Inner>,
    closed: std::sync::atomic::AtomicBool,
    unanswered: reach::Unanswered,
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

/// KeePassXC (browser integration on) seems to run for this user: one of its usual socket or
/// pipe paths exists. Nothing is opened.
pub fn running() -> bool {
    endpoints(ProviderKind::Keepassxc, &None).iter().any(|p| std::path::Path::new(p).exists())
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
        if !crate::winsec::pipe_server_is_current_user(s.as_raw_handle()) {
            return Err(untrusted());
        }
        Ok(Box::new(s))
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
        let pt = crate::vault::to_json_zeroizing(&v).map_err(|_| KpError::Protocol("serialize"));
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
        self.waiting = true;
        self.write_json(&outer).await?;
        let r = self.read_reply(action).await?;
        self.waiting = false;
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
            id: inst.id.clone(),
            learned: SharedLearned::default(),
            flavor: inst.kind,
            endpoint: inst.endpoint.clone(),
            inner: Mutex::new(Inner { conn: None, associations }),
            closed: std::sync::atomic::AtomicBool::new(false),
            unanswered: reach::Unanswered::default(),
        }
    }

    /// Where the database of each entry is reported.
    pub fn report_to(&mut self, l: SharedLearned) {
        self.learned = l;
    }

    fn app_name(&self) -> &'static str {
        match self.flavor {
            ProviderKind::Keepass2Natmsg => "KeePass (KeePassNatMsg)",
            _ => "KeePassXC",
        }
    }

    /// A connection, unless it did not answer before (D49).
    async fn connect(&self) -> Result<Conn, KpError> {
        if self.closed.load(std::sync::atomic::Ordering::SeqCst) {
            return Err(KpError::Closed);
        }
        if self.unanswered.is_marked() {
            return Err(KpError::Unanswered);
        }
        match self.open().await {
            Ok(c) => {
                self.unanswered.clear();
                Ok(c)
            }
            Err(KpError::Unanswered) => {
                self.unanswered.mark();
                Err(KpError::Unanswered)
            }
            Err(e) => Err(e),
        }
    }

    /// Open a connection and exchange keys.
    async fn open(&self) -> Result<Conn, KpError> {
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
                    waiting: false,
                };
                tokio::time::timeout(T_HANDSHAKE, c.handshake()).await.map_err(|_| KpError::Unanswered)??;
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
        if inner.conn.as_ref().is_none_or(|c| c.waiting) {
            inner.conn = None;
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

    /// The pairings to send, one request for each item. KeePassXC searches the databases whose
    /// keys it gets, and asks the user about every entry there that matches and is not allowed
    /// yet: one database at a time, the one with `entry` alone when it is known, so that having
    /// chosen an entry never brings up a question about the same server in another database.
    /// Otherwise the most used first. (KeePassNatMsg does not look at the keys: one request.)
    fn databases(&self, inner: &Inner, entry: Option<&str>) -> Vec<Vec<KeePassAssociation>> {
        if self.flavor == ProviderKind::Keepass2Natmsg || inner.associations.is_empty() {
            return vec![inner.associations.clone()];
        }
        if let Some(a) = entry.and_then(|e| inner.associations.iter().find(|a| a.entries.contains(e))) {
            return vec![vec![a.clone()]];
        }
        let mut all: Vec<_> = inner.associations.clone();
        all.sort_by_key(|a| std::cmp::Reverse(a.entries.len()));
        all.into_iter().map(|a| vec![a]).collect()
    }

    /// The entries for a host in the databases of `keys`, with one reconnect on transport or
    /// session errors.
    async fn get_logins(&self, inner: &mut Inner, query: &HostQuery, keys: &[KeePassAssociation]) -> Result<Vec<Value>, KpError> {
        for attempt in 0..2 {
            match self.get_logins_once(inner, query, keys).await {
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
                Ok(entries) => {
                    if let [db] = keys {
                        self.learn(inner, &entries, &db.id_key);
                    }
                    return Ok(entries);
                }
                other => return other,
            }
        }
        Err(KpError::Offline)
    }

    /// Remember the database of these entries, here and (soon) in the vault.
    fn learn(&self, inner: &mut Inner, entries: &[Value], id_key: &str) {
        for uuid in entries.iter().filter_map(|e| entry_str(e, "uuid")) {
            if KeePassAssociation::place_entry(&mut inner.associations, &uuid, id_key) {
                let mut l = self.learned.lock().unwrap_or_else(|e| e.into_inner());
                l.entry_databases.insert((self.id.clone(), uuid), crate::secret::Sensitive::new(id_key.to_string()));
            }
        }
    }

    async fn get_logins_once(&self, inner: &mut Inner, query: &HostQuery, keys: &[KeePassAssociation]) -> Result<Vec<Value>, KpError> {
        self.ensure_associated(inner, true).await?;
        let keys: Vec<Value> = keys.iter().map(|a| json!({"id": a.id, "key": a.id_key})).collect();
        let conn = inner.conn.as_mut().ok_or(KpError::Offline)?;
        // KeePassXC matches by URL host; a port in the entry URL must equal the requested
        // one, and with "match URL scheme" enabled the scheme must match too. Try the forms
        // people actually store, stopping at the first that returns entries, or at a refusal
        // (the next form would ask the same again).
        for url in url_variants(&query.address, query.port) {
            let mut p = Map::new();
            p.insert("url".into(), json!(url));
            p.insert("keys".into(), Value::Array(keys.clone()));
            let start = std::time::Instant::now();
            match tokio::time::timeout(T_INTERACTIVE, conn.request("get-logins", p, true)).await {
                Err(_) => return Err(KpError::Timeout),
                // (KeePassXC 2.7.4 gives a refusal the same error as no match.)
                Ok(Err(KpError::Code(E_NO_LOGINS_FOUND, _))) if start.elapsed() < ASKED => continue,
                Ok(Err(KpError::Code(E_NO_LOGINS_FOUND, _))) => return Ok(vec![]),
                Ok(Err(e)) => return Err(e),
                Ok(Ok(mut v)) => {
                    let entries = match v.get_mut("entries").map(Value::take) {
                        Some(Value::Array(a)) => a,
                        _ => vec![],
                    };
                    scrub_json(&mut v);
                    // (Newer ones answer a refusal with an empty list; without a match, an error.)
                    if !entries.is_empty() || self.flavor == ProviderKind::Keepassxc {
                        return Ok(entries);
                    }
                }
            }
        }
        Ok(vec![])
    }

    /// The first entry for a host that satisfies `is_it`, looking in the database of `entry`
    /// when it is known.
    async fn find_entry(&self, inner: &mut Inner, query: &HostQuery, entry: Option<&str>, is_it: impl Fn(&Value) -> bool) -> Result<Option<Value>, KpError> {
        for keys in self.databases(inner, entry) {
            let mut entries = self.get_logins(inner, query, &keys).await?;
            let found = entries.iter().position(&is_it).map(|i| entries.swap_remove(i));
            entries.iter_mut().for_each(scrub_json);
            if found.is_some() {
                return Ok(found);
            }
        }
        Ok(None)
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
            KpError::Unanswered => (ProviderState::Offline, self.unanswered.note(app), Some(ProviderAction::Retry)),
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
        self.unanswered.clear(); // asked by the user: tried even if it did not answer before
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
            Ok(KeePassAssociation { id, id_key, db_hash: hash, entries: Default::default() })
        }
        .await;
        match res {
            Ok(mut a) => {
                // Paired again: what is known of that database stays.
                for x in inner.associations.iter_mut().filter(|x| x.db_hash == a.db_hash && !a.db_hash.is_empty()) {
                    a.entries.append(&mut x.entries);
                }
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
        let is_it = |e: &Value| entry_str(e, "login").as_deref() == Some(login.username) && e.get("password").and_then(Value::as_str) == Some(login.password);
        let mut entry = self
            .find_entry(&mut inner, &HostQuery { address: login.address.to_string(), port: login.port }, None, is_it)
            .await
            .map_err(|e| self.map_error(e).1)?;
        let found = entry.as_ref().and_then(|e| entry_str(e, "uuid"));
        entry.iter_mut().for_each(scrub_json);
        found.ok_or_else(|| format!("The entry was saved in {} but could not be found again; search for it when connecting.", self.app_name()))
    }

    async fn search(&self, query: &HostQuery) -> SearchOutcome {
        let mut inner = self.inner.lock().await;
        let mut all: Result<Vec<Value>, KpError> = Ok(vec![]);
        for keys in self.databases(&inner, None) {
            match (self.get_logins(&mut inner, query, &keys).await, &mut all) {
                (Ok(more), Ok(list)) => list.extend(more),
                (Err(e), Ok(list)) => {
                    list.iter_mut().for_each(scrub_json);
                    all = Err(e);
                    break;
                }
                (_, Err(_)) => break,
            }
        }
        match all {
            Ok(mut entries) => {
                let cands: Vec<Candidate> = entries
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
                // The caveat only matters when nothing came back: a denied request looks the same.
                let message = cands
                    .is_empty()
                    .then(|| format!("Nothing matched {}'s URL rules (a denied request looks the same).", self.app_name()));
                SearchOutcome { state: ProviderState::Ready, candidates: cands, complete: true, message, action: None }
            }
            Err(e) => {
                let (s, m, a) = self.map_error(e);
                SearchOutcome::not_ready(s, m, a)
            }
        }
    }

    async fn resolve(&self, credential_ref: &str, query: &HostQuery) -> Result<Resolved, ResolveError> {
        let mut inner = self.inner.lock().await;
        let mut found = self
            .find_entry(&mut inner, query, Some(credential_ref), |e| entry_str(e, "uuid").as_deref() == Some(credential_ref))
            .await
            .map_err(|e| {
                let (state, message, action) = self.map_error(e);
                ResolveError::Unavailable { state, message, action }
            })?;
        let res = match &found {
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
        found.iter_mut().for_each(scrub_json);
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

    fn unanswered(&self) -> Option<&reach::Unanswered> {
        Some(&self.unanswered)
    }

    /// A key exchange on a connection of its own (no pairing used, nothing asked). Not running
    /// at all counts as an answer: the next use says so at once.
    async fn answers(&self) -> bool {
        self.closed.load(std::sync::atomic::Ordering::SeqCst) || !matches!(self.open().await, Err(KpError::Unanswered))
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

    /// What the simulated KeePassXC answers: after how many milliseconds, and the reply or an
    /// error code.
    type Answer = (u64, Result<Value, i64>);
    #[cfg(unix)]
    type Answers = std::sync::Arc<dyn Fn(&str, &Value) -> Answer + Send + Sync>;

    /// Mock KeePassXC server implementing the documented protocol, to test the client
    /// end-to-end over a real Unix socket. This validates our implementation against
    /// our reading of the protocol - NOT against a real KeePassXC (see docs).
    #[cfg(unix)]
    fn mock_server(path: &std::path::Path, answers: Answers) {
        let listener = tokio::net::UnixListener::bind(path).unwrap();
        tokio::spawn(async move {
            loop {
                let (s, _) = listener.accept().await.unwrap();
                tokio::spawn(mock_conn(s, answers.clone()));
            }
        });
    }

    #[cfg(unix)]
    async fn mock_conn(mut s: tokio::net::UnixStream, answers: Answers) {
        let host_secret = SecretKey::from(random::<32>());
        let mut client_pub: Option<PublicKey> = None;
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
            let orig: [u8; 24] = B64.decode(req["nonce"].as_str().unwrap()).unwrap().try_into().unwrap();
            let mut nonce = orig;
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
            let pt = box_open(&cp, &host_secret, &orig, &B64.decode(req["message"].as_str().unwrap()).unwrap()).unwrap();
            let inner: Value = serde_json::from_slice(&pt).unwrap();
            assert_eq!(inner["action"], action);
            let (delay, answer) = answers(&action, &inner);
            tokio::time::sleep(Duration::from_millis(delay)).await;
            let r = match answer {
                Err(code) => json!({"action": action, "errorCode": code.to_string(), "error": "mock"}),
                Ok(body) => {
                    let mut body = body.as_object().unwrap().clone();
                    body.insert("nonce".into(), json!(B64.encode(nonce)));
                    body.insert("success".into(), json!("true"));
                    let ct = box_seal(&cp, &host_secret, &nonce, &serde_json::to_vec(&Value::Object(body)).unwrap());
                    json!({"action": action, "message": B64.encode(ct), "nonce": B64.encode(nonce)})
                }
            };
            let _ = s.write_all(&serde_json::to_vec(&r).unwrap()).await;
        }
    }

    fn instance(endpoint: &str) -> ProviderInstance {
        ProviderInstance {
            id: "kp".into(),
            kind: ProviderKind::Keepassxc,
            name: "kp".into(),
            enabled: true,
            endpoint: Some(endpoint.into()),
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

    #[cfg(unix)]
    #[tokio::test]
    async fn mock_server_pair_search_resolve() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("kpxc.sock");
        let created: std::sync::Mutex<Vec<Value>> = Default::default();
        mock_server(
            &path,
            std::sync::Arc::new(move |action, req| match action {
                "get-databasehash" => (0, Ok(json!({"hash": "abc"}))),
                "associate" => (0, Ok(json!({"id": "ssh-client-test", "hash": "abc"}))),
                "test-associate" => {
                    assert_eq!(req["id"], "ssh-client-test");
                    (0, Ok(json!({"id": "ssh-client-test", "hash": "abc"})))
                }
                "set-login" => {
                    assert_eq!(req["id"], "ssh-client-test");
                    assert_eq!(req["uuid"], "");
                    let mut c = created.lock().unwrap();
                    let uuid = format!("new-{}", c.len() + 1);
                    c.push(json!({"login": req["login"], "name": req["url"], "password": req["password"], "uuid": uuid}));
                    (0, Ok(json!({"count": null, "entries": null, "error": ""})))
                }
                // The user answers KeePassXC's question late, with a refusal.
                "get-logins" if req["url"].as_str().is_some_and(|u| u.contains("10.0.0.77")) => (300, Err(6)),
                "get-logins" if req["url"] == "ssh://10.0.0.11" => {
                    let mut list = vec![
                        json!({"login": "admin", "name": "web01 admin", "password": "pw-admin", "uuid": "u1", "group": "Servers"}),
                        json!({"login": "root", "name": "web01 root", "password": "pw-root", "uuid": "u2"}),
                    ];
                    list.extend(created.lock().unwrap().iter().cloned());
                    (0, Ok(json!({"count": list.len(), "entries": list})))
                }
                "get-logins" => (0, Err(15)),
                _ => panic!("unexpected action {action}"),
            }),
        );
        let p = KeePassProvider::new(&instance(&path.to_string_lossy()), vec![]);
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
        // A request given up while KeePassXC was asking: its late refusal is not the next one's.
        let late = HostQuery { address: "10.0.0.77".into(), port: 22 };
        assert!(tokio::time::timeout(Duration::from_millis(100), p.search(&late)).await.is_err());
        tokio::time::sleep(Duration::from_millis(400)).await;
        let s = p.search(&q).await;
        assert!(s.complete && s.candidates.len() == 2, "{:?}", s.message);
        // Saving a typed password creates an entry and returns its reference.
        let new = super::super::NewLogin { title: "srv", address: "10.0.0.11", port: 22, username: "deploy", password: "typed-pw" };
        let r = p.save_login(&new).await.unwrap();
        assert_eq!(r, "new-1");
        assert_eq!(&*p.resolve("new-1", &q).await.unwrap().password, "typed-pw");
    }

    /// Two databases with the same server. KeePassXC asks about each entry it was not told to
    /// allow, in the databases whose keys it gets (as its `BrowserService::searchEntries`).
    #[cfg(unix)]
    #[tokio::test]
    async fn a_chosen_entry_never_asks_about_another_database() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("kpxc.sock");
        // Every question shown: the database. The entry of "work" is allowed and remembered; the
        // one of "home" is asked about and refused. `new`: how a refusal is answered.
        let asked: std::sync::Arc<std::sync::Mutex<Vec<String>>> = Default::default();
        let new = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(true));
        let (log, newer) = (asked.clone(), new.clone());
        mock_server(
            &path,
            std::sync::Arc::new(move |action, req| match action {
                "test-associate" => (0, Ok(json!({"id": req["id"], "hash": "x"}))),
                "get-logins" => {
                    let has = |k: &str| req["keys"].as_array().unwrap().iter().any(|x| x["key"] == k);
                    let mut list = vec![];
                    if !req["url"].as_str().unwrap().contains("10.0.0.11") {
                        return (0, Err(15));
                    }
                    if has("key-work") {
                        list.push(json!({"login": "root", "name": "web", "password": "pw-work", "uuid": "w1"}));
                    }
                    let ask = has("key-home");
                    if ask {
                        log.lock().unwrap().push("home".into());
                    }
                    let refused_only = ask && list.is_empty();
                    let answer = if refused_only && !newer.load(std::sync::atomic::Ordering::SeqCst) { Err(15) } else { Ok(json!({"count": list.len(), "entries": list})) };
                    (if ask { 900 } else { 0 }, answer)
                }
                _ => panic!("unexpected action {action}"),
            }),
        );
        let pairing = |k: &str, entries: &[&str]| KeePassAssociation {
            id: "cernux".into(),
            id_key: format!("key-{k}"),
            db_hash: k.into(),
            entries: entries.iter().map(|e| e.to_string()).collect(),
        };
        let questions = || std::mem::take(&mut *asked.lock().unwrap()).len();
        let q = HostQuery { address: "10.0.0.11".into(), port: 22 };
        for is_new in [true, false] {
            new.store(is_new, std::sync::atomic::Ordering::SeqCst);
            // A search shows everything: the other database asks, once (not once for each form of
            // the address).
            let mut p = KeePassProvider::new(&instance(&path.to_string_lossy()), vec![pairing("home", &[]), pairing("work", &[])]);
            let learned = SharedLearned::default();
            p.report_to(learned.clone());
            let s = p.search(&q).await;
            assert!(s.complete && s.candidates.len() == 1 && questions() == 1);
            // Connecting with the chosen entry: its own database only.
            for _ in 0..3 {
                assert_eq!(&*p.resolve("w1", &q).await.unwrap().password, "pw-work");
            }
            assert_eq!(questions(), 0);
            let l = std::mem::take(&mut *learned.lock().unwrap()).entry_databases;
            assert_eq!(l.iter().map(|((m, e), k)| (m.as_str(), e.as_str(), k.expose())).collect::<Vec<_>>(), [("kp", "w1", "key-work")]);
        }
        // Chosen before this was remembered: at most one last question, then none.
        let p = KeePassProvider::new(&instance(&path.to_string_lossy()), vec![pairing("home", &[]), pairing("work", &[])]);
        assert!(p.resolve("w1", &q).await.is_ok() && p.resolve("w1", &q).await.is_ok());
        assert_eq!(questions(), 1);
        // The database that has the other hosts' entries goes first: none at all.
        let p = KeePassProvider::new(&instance(&path.to_string_lossy()), vec![pairing("home", &["h9"]), pairing("work", &["w7", "w8"])]);
        assert!(p.resolve("w1", &q).await.is_ok());
        assert_eq!(questions(), 0);
        // Not in its database any more: said at once, so that the interface searches everywhere.
        let p = KeePassProvider::new(&instance(&path.to_string_lossy()), vec![pairing("home", &[]), pairing("work", &["gone"])]);
        assert!(matches!(p.resolve("gone", &q).await, Err(ResolveError::NotMatching)));
        assert_eq!(questions(), 0);
        assert_eq!((p.search(&q).await.candidates.len(), questions()), (1, 1));
        // KeePassNatMsg does not look at the keys: one request with all of them, as before.
        let mut i = instance(&path.to_string_lossy());
        i.kind = ProviderKind::Keepass2Natmsg;
        let p = KeePassProvider::new(&i, vec![pairing("home", &[]), pairing("work", &[])]);
        assert_eq!((p.search(&q).await.candidates.len(), questions()), (1, 1));
    }

    /// The same with a real KeePassXC (scripts/test-keepassxc.sh): its questions are counted.
    #[cfg(unix)]
    #[tokio::test]
    #[ignore]
    async fn kpxc_real_a_chosen_entry_never_asks_about_another_database() {
        let (Ok(socket), Ok(log)) = (std::env::var("KPXC_IT_SOCKET"), std::env::var("KPXC_IT_ASKED")) else { return };
        let pairing = |k: &str| KeePassAssociation { id: "cernux".into(), id_key: format!("key-{k}"), db_hash: k.into(), entries: Default::default() };
        let pairings = || vec![pairing("home"), pairing("work")];
        let seen = std::cell::Cell::new(0);
        let questions = || {
            let n = std::fs::read_to_string(&log).unwrap().lines().count();
            n - seen.replace(n)
        };
        let q = HostQuery { address: "10.0.0.11".into(), port: 22 };
        let names = |s: &SearchOutcome| s.candidates.iter().map(|c| c.title.clone()).collect::<Vec<_>>();
        // As until 0.3.7 (all the keys at once, which KeePassNatMsg still gets): asked each time.
        let mut i = instance(&socket);
        i.kind = ProviderKind::Keepass2Natmsg;
        let before = KeePassProvider::new(&i, pairings());
        let s = before.search(&q).await;
        assert_eq!((names(&s), questions()), (vec!["web (work)".to_string()], 1), "{:?}", s.message);
        let work = s.candidates[0].credential_ref.clone();
        assert!(before.resolve(&work, &q).await.is_ok());
        assert_eq!(questions(), 1, "the complaint: an entry is chosen and the other one is asked about");
        drop(before);
        // Now: the search asks once, connections with the chosen entry never.
        let p = KeePassProvider::new(&instance(&socket), pairings());
        assert_eq!((names(&p.search(&q).await), questions()), (vec!["web (work)".to_string()], 1));
        for _ in 0..3 {
            assert_eq!(&*p.resolve(&work, &q).await.unwrap().password, "pw-work");
        }
        assert_eq!(questions(), 0);
        // Chosen with an older version (its database is not known yet): one last question.
        let p = KeePassProvider::new(&instance(&socket), pairings());
        for _ in 0..3 {
            assert!(p.resolve(&work, &q).await.is_ok());
        }
        assert_eq!(questions(), 1);
        // No entry for the server: nothing asked.
        assert!(p.search(&HostQuery { address: "10.0.0.99".into(), port: 22 }).await.candidates.is_empty());
        assert_eq!(questions(), 0);
    }

    /// D49: a KeePassXC that takes the connection but does not answer is not waited for again.
    #[cfg(unix)]
    #[tokio::test]
    async fn a_hanging_keepassxc_is_skipped_until_it_answers() {
        use std::sync::atomic::{AtomicUsize, Ordering::SeqCst};
        let d = tempfile::tempdir().unwrap();
        let path = d.path().join("kp.sock");
        let listener = tokio::net::UnixListener::bind(&path).unwrap();
        let accepted = std::sync::Arc::new(AtomicUsize::new(0));
        let a = accepted.clone();
        let hang = tokio::spawn(async move {
            let mut held = Vec::new();
            loop {
                let (s, _) = listener.accept().await.unwrap();
                a.fetch_add(1, SeqCst);
                held.push(s);
            }
        });
        let p = KeePassProvider::new(&instance(&path.to_string_lossy()), vec![]);
        let (state, msg, action) = p.status().await;
        assert_eq!((state, action), (ProviderState::Offline, Some(ProviderAction::Retry)));
        assert!(msg.unwrap().contains("KeePassXC did not answer (just now)"));
        assert_eq!(accepted.load(SeqCst), 1);
        // Skipped at once, without connecting.
        let t = std::time::Instant::now();
        assert_eq!(p.status().await.0, ProviderState::Offline);
        assert!(t.elapsed() < Duration::from_millis(100));
        assert_eq!(accepted.load(SeqCst), 1);
        // The background check connects on its own.
        assert!(!p.answers().await);
        assert_eq!(accepted.load(SeqCst), 2);

        // Running normally again: the check says so, and the next use connects.
        hang.abort();
        let _ = hang.await;
        std::fs::remove_file(&path).unwrap();
        mock_server(&path, std::sync::Arc::new(|_: &str, _: &Value| (0, Err(15))));
        assert!(p.answers().await);
        p.unanswered().unwrap().end_check(true);
        assert_eq!(p.status().await.0, ProviderState::AuthRequired);
        // Not running at all is no reason to skip it: that is said at once anyway.
        std::fs::remove_file(&path).unwrap();
        assert!(p.answers().await);
    }

    #[tokio::test]
    async fn offline_when_no_endpoint() {
        let p = KeePassProvider::new(&instance("/nonexistent/socket/path"), vec![]);
        let s = p.search(&HostQuery { address: "10.0.0.1".into(), port: 22 }).await;
        assert_eq!(s.state, ProviderState::AuthRequired);
        assert!(!s.complete);
        assert_eq!(p.status().await.0, ProviderState::Offline);
    }
}
