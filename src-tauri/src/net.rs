//! Small HTTPS client for the live host sources (Zabbix, Proxmox VE), DECISIONS D38.
//!
//! * HTTPS only (plain http only to this computer); HTTP/1.1; redirects are never followed;
//!   no proxy (the servers are normally inside the same network).
//! * Trust: the operating system's certificate store plus an optional CA file, or the exact
//!   server certificate the user confirmed (its SHA-256: self-signed servers such as a fresh
//!   Proxmox install). When the certificate is not trusted, the error carries its fingerprint,
//!   so the user can compare it with the one shown on the server before confirming it. Even a
//!   confirmed certificate must prove it holds the private key (handshake signature).
//! * Limits: 10 s to connect, 60 s per request, 32 MiB per response. Bodies are wiped on drop
//!   (servers may echo request data, tokens included, in error answers).
//! * One `Client` per sync: the operating system's certificate store is loaded once, off the
//!   async workers (on Linux it is read and parsed from disk), not for every request.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use http_body_util::{BodyExt, Full, Limited};
use hyper::body::Bytes;
use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
use rustls::crypto::CryptoProvider;
use rustls::pki_types::{CertificateDer, ServerName, UnixTime};
use rustls::{DigitallySignedStruct, SignatureScheme};
use sha2::{Digest, Sha256};
use zeroize::Zeroizing;

pub const MAX_BODY: usize = 32 * 1024 * 1024;
const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
pub const REQUEST_TIMEOUT: Duration = Duration::from_secs(60);

/// Who to trust besides the operating system's certificate store.
#[derive(Debug, Clone, Default)]
pub struct Trust {
    /// CA certificates from a file the user selected.
    pub extra_roots: Vec<CertificateDer<'static>>,
    /// SHA-256 of the server certificate the user confirmed.
    pub pin_sha256: Option<[u8; 32]>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NetError {
    BadUrl(String),
    /// The server's certificate is not trusted. `fingerprint`: SHA-256 of the certificate it
    /// presented ("AB:CD:..."); `changed`: a confirmed certificate was replaced by this one.
    Untrusted { fingerprint: Option<String>, changed: bool, reason: String },
    Connect(String),
    Timeout,
    TooLarge,
    Protocol(String),
}

impl std::fmt::Display for NetError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            NetError::BadUrl(m) => write!(f, "{m}"),
            NetError::Untrusted { changed: true, .. } => {
                f.write_str("The server's certificate changed since you confirmed it: verify it before trusting it.")
            }
            NetError::Untrusted { reason, .. } => write!(f, "The server's certificate is not trusted ({reason})."),
            NetError::Connect(m) => write!(f, "Cannot connect: {m}"),
            NetError::Timeout => f.write_str("The server did not answer in time."),
            NetError::TooLarge => f.write_str("The server's answer is too large."),
            NetError::Protocol(m) => write!(f, "Unexpected answer from the server ({m})."),
        }
    }
}

pub struct Response {
    pub status: u16,
    pub body: Zeroizing<Vec<u8>>,
}

impl std::fmt::Debug for Response {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Response").field("status", &self.status).field("len", &self.body.len()).finish()
    }
}

pub fn sha256(der: &[u8]) -> [u8; 32] {
    let d = Sha256::digest(der);
    let mut out = [0u8; 32];
    out.copy_from_slice(&d);
    out
}

/// "AB:CD:...", as browsers and Proxmox show it.
pub fn format_fingerprint(fp: &[u8; 32]) -> String {
    fp.iter().map(|b| format!("{b:02X}")).collect::<Vec<_>>().join(":")
}

/// Accepts "AB:CD:…", "abcd…", with an optional "SHA256:" / "sha256 " prefix and spaces.
pub fn parse_fingerprint(s: &str) -> Option<[u8; 32]> {
    let t = s.trim();
    let t = t.strip_prefix("SHA256:").or_else(|| t.strip_prefix("sha256:")).unwrap_or(t);
    let hex: String = t.chars().filter(|c| !matches!(c, ':' | ' ' | '-')).collect();
    if hex.len() != 64 || !hex.chars().all(|c| c.is_ascii_hexdigit()) {
        return None;
    }
    let mut out = [0u8; 32];
    for (i, b) in out.iter_mut().enumerate() {
        *b = u8::from_str_radix(&hex[i * 2..i * 2 + 2], 16).ok()?;
    }
    Some(out)
}

/// Certificates as PEM text (for tools that read only PEM, such as Go's `SSL_CERT_FILE`).
pub fn to_pem(certs: &[CertificateDer<'_>]) -> String {
    use base64::Engine;
    let mut out = String::new();
    for c in certs {
        out.push_str("-----BEGIN CERTIFICATE-----\n");
        let b64 = base64::engine::general_purpose::STANDARD.encode(c.as_ref());
        for line in b64.as_bytes().chunks(64) {
            out.push_str(std::str::from_utf8(line).unwrap_or_default());
            out.push('\n');
        }
        out.push_str("-----END CERTIFICATE-----\n");
    }
    out
}

/// Is this file content PEM (as opposed to a DER certificate)?
pub fn is_pem(bytes: &[u8]) -> bool {
    bytes.windows(27).any(|w| w == b"-----BEGIN CERTIFICATE-----")
}

/// CA certificates from a PEM file (one or more) or a single DER certificate.
pub fn load_ca_file(path: &str) -> Result<Vec<CertificateDer<'static>>, String> {
    use rustls::pki_types::pem::PemObject;
    let bytes = std::fs::metadata(path)
        .ok()
        .filter(|m| m.is_file() && m.len() <= 10 * 1024 * 1024)
        .and_then(|_| std::fs::read(path).ok())
        .ok_or_else(|| format!("Cannot read the CA certificate file \"{path}\"."))?;
    if is_pem(&bytes) {
        let certs: Vec<CertificateDer<'static>> = CertificateDer::pem_slice_iter(&bytes).filter_map(Result::ok).collect();
        if certs.is_empty() {
            return Err(format!("\"{path}\" contains no readable certificate."));
        }
        return Ok(certs);
    }
    if bytes.len() > 64 && bytes[0] == 0x30 && (bytes[1] == 0x82 || bytes[1] == 0x81) {
        return Ok(vec![CertificateDer::from(bytes)]);
    }
    Err(format!("\"{path}\" is not an X.509 certificate (PEM or DER)."))
}

/// A real loopback address or exactly "localhost" (not "127.attacker.example").
pub fn is_loopback_host(host: &str) -> bool {
    let h = host.trim_start_matches('[').trim_end_matches(']');
    h.eq_ignore_ascii_case("localhost") || h.parse::<std::net::IpAddr>().is_ok_and(|ip| ip.is_loopback())
}

#[derive(Debug, PartialEq, Eq)]
struct Target {
    https: bool,
    host: String,
    port: u16,
    authority: String,
    path_and_query: String,
}

/// Base URL of a server as typed by the user: https (or http to this computer), no user name or
/// password in it, no query ("?...") or fragment ("#...": paths are appended to it).
pub fn check_base_url(u: &str) -> Result<url::Url, NetError> {
    if u.contains('?') || u.contains('#') {
        return Err(NetError::BadUrl("The address must not contain \"?\" or \"#\": use https://server/path only.".into()));
    }
    check_url(u)
}

/// A request URL: the rules of `check_base_url`, a query allowed.
fn check_url(u: &str) -> Result<url::Url, NetError> {
    let bad = |m: &str| NetError::BadUrl(m.to_string());
    let url = url::Url::parse(u.trim()).map_err(|_| bad("Invalid address: use https://server/..."))?;
    if !url.username().is_empty() || url.password().is_some() {
        return Err(bad("The address must not contain a user name or password."));
    }
    let host = url.host_str().ok_or_else(|| bad("The address has no server name."))?;
    match url.scheme() {
        "https" => {}
        "http" if is_loopback_host(host) => {}
        "http" => return Err(bad("Use https://, or http:// for localhost only.")),
        _ => return Err(bad("Use an https:// address.")),
    }
    if url.fragment().is_some() || u.len() > 512 {
        return Err(bad("Invalid address."));
    }
    Ok(url)
}

fn target(u: &str) -> Result<Target, NetError> {
    let url = check_url(u)?;
    let host = url.host_str().unwrap_or_default().trim_start_matches('[').trim_end_matches(']').to_string();
    let port = url.port_or_known_default().ok_or_else(|| NetError::BadUrl("Invalid port.".into()))?;
    let authority = match url.port() {
        Some(p) => format!("{}:{p}", url.host_str().unwrap_or_default()),
        None => url.host_str().unwrap_or_default().to_string(),
    };
    let mut path_and_query = url.path().to_string();
    if let Some(q) = url.query() {
        path_and_query.push('?');
        path_and_query.push_str(q);
    }
    Ok(Target { https: url.scheme() == "https", host, port, authority, path_and_query })
}

/// Normal verification (OS store + extra CAs), or the confirmed certificate. One per connection:
/// remembers the certificate the server presented, so an "untrusted" error can show its
/// fingerprint. The platform verifier inside is shared by all connections of a `Client`.
#[derive(Debug)]
struct Verifier {
    inner: Arc<rustls_platform_verifier::Verifier>,
    pin: Option<[u8; 32]>,
    provider: Arc<CryptoProvider>,
    seen: Mutex<Option<[u8; 32]>>,
}

/// Work that may wait on the network or disk inside a synchronous callback: moved off the async
/// worker on a multi-threaded runtime (inline on a single-threaded one, where that is not allowed).
/// Only on Windows and macOS, where the system verifier may wait on the network.
fn may_block<R>(f: impl FnOnce() -> R) -> R {
    #[cfg(any(windows, target_vendor = "apple"))]
    if let Ok(tokio::runtime::RuntimeFlavor::MultiThread) = tokio::runtime::Handle::try_current().map(|h| h.runtime_flavor()) {
        return tokio::task::block_in_place(f);
    }
    f()
}

impl ServerCertVerifier for Verifier {
    fn verify_server_cert(
        &self,
        end_entity: &CertificateDer<'_>,
        intermediates: &[CertificateDer<'_>],
        server_name: &ServerName<'_>,
        ocsp_response: &[u8],
        now: UnixTime,
    ) -> Result<ServerCertVerified, rustls::Error> {
        let fp = sha256(end_entity.as_ref());
        *self.seen.lock().unwrap_or_else(|e| e.into_inner()) = Some(fp);
        match self.pin {
            // The exact certificate the user confirmed: name and chain are not checked; the
            // handshake signature below still proves the server holds its private key.
            Some(p) if p == fp => return Ok(ServerCertVerified::assertion()),
            // Any other one is refused, even one a known authority issued: the user confirms
            // the new certificate (a renewal) or finds out who is in between.
            Some(_) => return Err(rustls::Error::InvalidCertificate(rustls::CertificateError::ApplicationVerificationFailure)),
            None => {}
        }
        // Windows and macOS ask the system, which may fetch revocation data over the network
        // (up to 10 s on Windows): not on an async worker. Elsewhere this is quick CPU work.
        may_block(|| self.inner.verify_server_cert(end_entity, intermediates, server_name, ocsp_response, now))
    }

    fn verify_tls12_signature(&self, message: &[u8], cert: &CertificateDer<'_>, dss: &DigitallySignedStruct) -> Result<HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls12_signature(message, cert, dss, &self.provider.signature_verification_algorithms)
    }

    fn verify_tls13_signature(&self, message: &[u8], cert: &CertificateDer<'_>, dss: &DigitallySignedStruct) -> Result<HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls13_signature(message, cert, dss, &self.provider.signature_verification_algorithms)
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.provider.signature_verification_algorithms.supported_schemes()
    }
}

fn cert_problem(e: &std::io::Error) -> Option<String> {
    let inner = e.get_ref()?.downcast_ref::<rustls::Error>()?;
    match inner {
        rustls::Error::InvalidCertificate(c) => Some(
            match c {
                rustls::CertificateError::UnknownIssuer => "self-signed or issued by an unknown authority".to_string(),
                rustls::CertificateError::ApplicationVerificationFailure => "not the certificate you confirmed".to_string(),
                rustls::CertificateError::Expired | rustls::CertificateError::ExpiredContext { .. } => "expired".to_string(),
                rustls::CertificateError::NotValidForName | rustls::CertificateError::NotValidForNameContext { .. } => {
                    "issued for another name".to_string()
                }
                other => format!("{other:?}"),
            },
        ),
        _ => None,
    }
}

/// HTTPS client for one sync (or one test of a source): the trust settings, and the operating
/// system's certificate store loaded once, on the first HTTPS request, off the async workers.
pub struct Client {
    trust: Trust,
    provider: Arc<CryptoProvider>,
    platform: tokio::sync::OnceCell<Arc<rustls_platform_verifier::Verifier>>,
}

impl Client {
    pub fn new(trust: Trust) -> Client {
        Client { trust, provider: Arc::new(rustls::crypto::ring::default_provider()), platform: tokio::sync::OnceCell::new() }
    }

    async fn platform(&self) -> Result<Arc<rustls_platform_verifier::Verifier>, NetError> {
        self.platform
            .get_or_try_init(|| async {
                let (roots, provider) = (self.trust.extra_roots.clone(), self.provider.clone());
                tokio::task::spawn_blocking(move || rustls_platform_verifier::Verifier::new_with_extra_roots(roots, provider))
                    .await
                    .map_err(|_| NetError::Connect("internal error".into()))?
                    .map(Arc::new)
                    .map_err(|e| NetError::Connect(format!("cannot load the system certificates ({e})")))
            })
            .await
            .cloned()
    }

    /// One HTTP request. `headers` may carry an API token; nothing here is ever logged.
    pub async fn request(&self, method: &str, url: &str, headers: &[(&str, &str)], body: Option<&[u8]>) -> Result<Response, NetError> {
        tokio::time::timeout(REQUEST_TIMEOUT, self.request_inner(method, url, headers, body)).await.map_err(|_| NetError::Timeout)?
    }

    async fn request_inner(&self, method: &str, url: &str, headers: &[(&str, &str)], body: Option<&[u8]>) -> Result<Response, NetError> {
        let t = target(url)?;
        let tcp = tokio::time::timeout(CONNECT_TIMEOUT, tokio::net::TcpStream::connect((t.host.as_str(), t.port)))
            .await
            .map_err(|_| NetError::Timeout)?
            .map_err(|e| NetError::Connect(e.to_string()))?;
        let _ = tcp.set_nodelay(true);
        if !t.https {
            return send(hyper_util::rt::TokioIo::new(tcp), &t, method, headers, body).await;
        }
        let verifier = Arc::new(Verifier { inner: self.platform().await?, pin: self.trust.pin_sha256, provider: self.provider.clone(), seen: Mutex::new(None) });
        let cfg = rustls::ClientConfig::builder_with_provider(self.provider.clone())
            .with_safe_default_protocol_versions()
            .map_err(|e| NetError::Connect(e.to_string()))?
            .dangerous()
            .with_custom_certificate_verifier(verifier.clone())
            .with_no_client_auth();
        let name = ServerName::try_from(t.host.clone()).map_err(|_| NetError::BadUrl("Invalid server name.".into()))?;
        match tokio_rustls::TlsConnector::from(Arc::new(cfg)).connect(name, tcp).await {
            Ok(tls) => send(hyper_util::rt::TokioIo::new(tls), &t, method, headers, body).await,
            Err(e) => match cert_problem(&e) {
                Some(reason) => {
                    let seen = *verifier.seen.lock().unwrap_or_else(|p| p.into_inner());
                    let pin = self.trust.pin_sha256;
                    Err(NetError::Untrusted { fingerprint: seen.as_ref().map(format_fingerprint), changed: pin.is_some() && seen.is_some() && seen != pin, reason })
                }
                None => Err(NetError::Connect(e.to_string())),
            },
        }
    }
}

/// One HTTP request with a client of its own (tests and one-off calls; a sync shares a `Client`).
#[cfg(test)]
pub async fn request(method: &str, url: &str, headers: &[(&str, &str)], body: Option<&[u8]>, trust: &Trust) -> Result<Response, NetError> {
    Client::new(trust.clone()).request(method, url, headers, body).await
}

async fn send<I>(io: I, t: &Target, method: &str, headers: &[(&str, &str)], body: Option<&[u8]>) -> Result<Response, NetError>
where
    I: hyper::rt::Read + hyper::rt::Write + Unpin + Send + 'static,
{
    let proto = |e: &dyn std::fmt::Display| NetError::Protocol(e.to_string());
    let (mut sender, conn) = hyper::client::conn::http1::handshake(io).await.map_err(|e| proto(&e))?;
    tokio::spawn(async move {
        let _ = conn.await;
    });
    let mut b = hyper::Request::builder()
        .method(method)
        .uri(&t.path_and_query)
        .header("host", &t.authority)
        .header("user-agent", concat!("Cernux/", env!("CARGO_PKG_VERSION")))
        .header("accept", "application/json")
        .header("connection", "close");
    for (k, v) in headers {
        b = b.header(*k, *v);
    }
    let req = b.body(Full::new(Bytes::from(body.map(<[u8]>::to_vec).unwrap_or_default()))).map_err(|e| proto(&e))?;
    let resp = sender.send_request(req).await.map_err(|e| proto(&e))?;
    let status = resp.status().as_u16();
    let collected = Limited::new(resp.into_body(), MAX_BODY).collect().await.map_err(|e| {
        if e.downcast_ref::<http_body_util::LengthLimitError>().is_some() {
            NetError::TooLarge
        } else {
            NetError::Protocol(e.to_string())
        }
    })?;
    Ok(Response { status, body: Zeroizing::new(collected.to_bytes().to_vec()) })
}

/// Test servers for the HTTPS client and the live sources (no outside network).
#[cfg(test)]
pub(crate) mod testing {
    use super::*;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    /// A CA and a leaf certificate for "localhost" / 127.0.0.1, signed by it.
    pub struct Pki {
        pub ca_pem: String,
        pub leaf_der: CertificateDer<'static>,
        pub key_der: rustls::pki_types::PrivateKeyDer<'static>,
    }

    pub fn pki() -> Pki {
        let ca_key = rcgen::KeyPair::generate().unwrap();
        let mut ca_params = rcgen::CertificateParams::new(Vec::<String>::new()).unwrap();
        ca_params.is_ca = rcgen::IsCa::Ca(rcgen::BasicConstraints::Unconstrained);
        ca_params.distinguished_name.push(rcgen::DnType::CommonName, "Cernux test CA");
        let ca = ca_params.self_signed(&ca_key).unwrap();
        let issuer = rcgen::Issuer::new(ca_params, ca_key);
        let leaf_key = rcgen::KeyPair::generate().unwrap();
        let mut leaf_params = rcgen::CertificateParams::new(vec!["localhost".to_string()]).unwrap();
        leaf_params.subject_alt_names.push(rcgen::SanType::IpAddress("127.0.0.1".parse().unwrap()));
        let leaf = leaf_params.signed_by(&leaf_key, &issuer).unwrap();
        Pki { ca_pem: ca.pem(), leaf_der: leaf.der().clone(), key_der: rustls::pki_types::PrivateKeyDer::Pkcs8(leaf_key.serialize_der().into()) }
    }

    /// Trust exactly the test server's certificate.
    pub fn pinned(p: &Pki) -> Trust {
        Trust { extra_roots: vec![], pin_sha256: Some(sha256(p.leaf_der.as_ref())) }
    }

    /// Request as the handler sees it.
    pub struct Seen {
        pub method: String,
        pub path: String,
        pub headers: Vec<(String, String)>,
        #[allow(dead_code)] // for handlers that check request bodies
        pub body: Vec<u8>,
    }

    impl Seen {
        pub fn header(&self, name: &str) -> Option<&str> {
            self.headers.iter().find(|(k, _)| k.eq_ignore_ascii_case(name)).map(|(_, v)| v.as_str())
        }
    }

    /// Serve HTTPS on 127.0.0.1 with `handler` (status line, body) until the test ends.
    pub async fn serve_with<F>(p: &Pki, handler: F) -> u16
    where
        F: Fn(&Seen) -> (&'static str, Vec<u8>) + Send + Sync + 'static,
    {
        let provider = Arc::new(rustls::crypto::ring::default_provider());
        let cfg = rustls::ServerConfig::builder_with_provider(provider)
            .with_safe_default_protocol_versions()
            .unwrap()
            .with_no_client_auth()
            .with_single_cert(vec![p.leaf_der.clone()], p.key_der.clone_key())
            .unwrap();
        let acceptor = tokio_rustls::TlsAcceptor::from(Arc::new(cfg));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let handler = Arc::new(handler);
        tokio::spawn(async move {
            loop {
                let Ok((tcp, _)) = listener.accept().await else { return };
                let (acceptor, handler) = (acceptor.clone(), handler.clone());
                tokio::spawn(async move {
                    let Ok(mut tls) = acceptor.accept(tcp).await else { return };
                    let mut buf = vec![0u8; 16384];
                    let mut got = Vec::new();
                    let head_end = loop {
                        if let Some(i) = got.windows(4).position(|w| w == b"\r\n\r\n") {
                            break i;
                        }
                        let Ok(k) = tls.read(&mut buf).await else { return };
                        if k == 0 {
                            return;
                        }
                        got.extend_from_slice(&buf[..k]);
                    };
                    let head = String::from_utf8_lossy(&got[..head_end]).to_string();
                    let mut lines = head.split("\r\n");
                    let mut first = lines.next().unwrap_or("").split(' ');
                    let (method, path) = (first.next().unwrap_or("").to_string(), first.next().unwrap_or("").to_string());
                    let headers: Vec<(String, String)> =
                        lines.filter_map(|l| l.split_once(':')).map(|(k, v)| (k.trim().to_string(), v.trim().to_string())).collect();
                    let len: usize = headers.iter().find(|(k, _)| k.eq_ignore_ascii_case("content-length")).and_then(|(_, v)| v.parse().ok()).unwrap_or(0);
                    let mut body = got[head_end + 4..].to_vec();
                    while body.len() < len {
                        let Ok(k) = tls.read(&mut buf).await else { return };
                        if k == 0 {
                            break;
                        }
                        body.extend_from_slice(&buf[..k]);
                    }
                    let (status, out) = handler(&Seen { method, path, headers, body });
                    let resp = format!("HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", out.len());
                    let _ = tls.write_all(resp.as_bytes()).await;
                    let _ = tls.write_all(&out).await;
                    let _ = tls.shutdown().await;
                });
            }
        });
        port
    }

    /// Serve the same answer to every request.
    pub async fn serve(p: &Pki, status: &'static str, body: Vec<u8>) -> u16 {
        serve_with(p, move |_| (status, body.clone())).await
    }
}

#[cfg(test)]
mod tests {
    use super::testing::*;
    use super::*;

    #[test]
    fn fingerprints() {
        let fp = sha256(b"x");
        let s = format_fingerprint(&fp);
        assert_eq!(s.len(), 95);
        assert_eq!(parse_fingerprint(&s), Some(fp));
        assert_eq!(parse_fingerprint(&format!("SHA256:{}", s.to_lowercase())), Some(fp));
        assert_eq!(parse_fingerprint(&s.replace(':', "")), Some(fp));
        assert_eq!(parse_fingerprint("AB:CD"), None);
        assert_eq!(parse_fingerprint(&"zz".repeat(32)), None);
    }

    #[test]
    fn urls() {
        let t = target("https://zabbix.example.test/api_jsonrpc.php").unwrap();
        assert_eq!((t.https, t.host.as_str(), t.port, t.authority.as_str(), t.path_and_query.as_str()), (true, "zabbix.example.test", 443, "zabbix.example.test", "/api_jsonrpc.php"));
        let t = target("https://[2001:db8::5]:8006/api2/json/cluster/resources?type=vm").unwrap();
        assert_eq!((t.host.as_str(), t.port, t.authority.as_str(), t.path_and_query.as_str()), ("2001:db8::5", 8006, "[2001:db8::5]:8006", "/api2/json/cluster/resources?type=vm"));
        assert!(target("http://127.0.0.1:8080/x").is_ok());
        assert!(matches!(target("http://10.0.0.5/x"), Err(NetError::BadUrl(_))));
        assert!(matches!(target("http://127.attacker.example/x"), Err(NetError::BadUrl(_))));
        assert!(matches!(target("https://user:pw@host/x"), Err(NetError::BadUrl(_))));
        assert!(matches!(target("ftp://host/x"), Err(NetError::BadUrl(_))));
        assert!(matches!(target("not a url"), Err(NetError::BadUrl(_))));
        // A typed base address: paths are appended to it, so no query or fragment.
        assert!(check_base_url("https://zabbix.example.test/zabbix").is_ok());
        for bad in ["https://zabbix.example.test/?x=1", "https://zabbix.example.test/zabbix?", "https://pve.example.test:8006/#top", "https://pve.example.test:8006#"] {
            assert!(matches!(check_base_url(bad), Err(NetError::BadUrl(_))), "{bad}");
        }
    }

    #[test]
    fn pem_from_der() {
        let p = pki();
        let pem = to_pem(std::slice::from_ref(&p.leaf_der));
        assert!(is_pem(pem.as_bytes()) && pem.ends_with("-----END CERTIFICATE-----\n"));
        assert!(pem.lines().all(|l| l.len() <= 64));
        let d = tempfile::tempdir().unwrap();
        let f = d.path().join("ca.pem");
        std::fs::write(&f, &pem).unwrap();
        assert_eq!(load_ca_file(&f.to_string_lossy()).unwrap(), vec![p.leaf_der.clone()]);
        assert!(!is_pem(p.leaf_der.as_ref()));
    }

    #[tokio::test]
    async fn untrusted_then_pinned_then_ca() {
        let p = pki();
        let fp = sha256(p.leaf_der.as_ref());
        let port = serve(&p, "200 OK", br#"{"ok":true}"#.to_vec()).await;
        let url = format!("https://127.0.0.1:{port}/api");
        // Unknown issuer: refused, with the fingerprint of the presented certificate.
        match request("GET", &url, &[], None, &Trust::default()).await {
            Err(NetError::Untrusted { fingerprint, changed, .. }) => {
                assert_eq!(fingerprint.as_deref(), Some(format_fingerprint(&fp).as_str()));
                assert!(!changed);
            }
            other => panic!("expected Untrusted, got {other:?}"),
        }
        // The confirmed certificate is accepted.
        let r = request("GET", &url, &[("authorization", "Bearer t")], None, &Trust { extra_roots: vec![], pin_sha256: Some(fp) }).await.unwrap();
        assert_eq!((r.status, r.body.as_slice()), (200, &br#"{"ok":true}"#[..]));
        // A different confirmed certificate: refused, "changed".
        let other = Trust { extra_roots: vec![], pin_sha256: Some(sha256(b"another certificate")) };
        assert!(matches!(request("GET", &url, &[], None, &other).await, Err(NetError::Untrusted { changed: true, .. })));
        // The CA from a file: accepted through normal verification.
        let d = tempfile::tempdir().unwrap();
        let ca = d.path().join("ca.pem");
        std::fs::write(&ca, &p.ca_pem).unwrap();
        let roots = load_ca_file(&ca.to_string_lossy()).unwrap();
        let r = request("GET", &url, &[], None, &Trust { extra_roots: roots.clone(), pin_sha256: None }).await.unwrap();
        assert_eq!(r.status, 200);
        // Confirmed another certificate: refused even though a trusted authority issued this one.
        let both = Trust { extra_roots: roots, pin_sha256: Some(sha256(b"another certificate")) };
        assert!(matches!(request("GET", &url, &[], None, &both).await, Err(NetError::Untrusted { changed: true, .. })));
    }

    #[tokio::test]
    async fn too_large_and_http_errors() {
        let p = pki();
        let fp = sha256(p.leaf_der.as_ref());
        let pin = Trust { extra_roots: vec![], pin_sha256: Some(fp) };
        let port = serve(&p, "200 OK", vec![b'x'; MAX_BODY + 1]).await;
        assert_eq!(request("GET", &format!("https://localhost:{port}/"), &[], None, &pin).await.unwrap_err(), NetError::TooLarge);
        let port = serve(&p, "403 Forbidden", b"{}".to_vec()).await;
        assert_eq!(request("GET", &format!("https://localhost:{port}/"), &[], None, &pin).await.unwrap().status, 403);
        // Nothing listening.
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = l.local_addr().unwrap().port();
        drop(l);
        assert!(matches!(request("GET", &format!("https://127.0.0.1:{port}/"), &[], None, &pin).await, Err(NetError::Connect(_))));
    }

    #[test]
    fn ca_files() {
        let d = tempfile::tempdir().unwrap();
        let bad = d.path().join("x.pem");
        std::fs::write(&bad, "hello").unwrap();
        assert!(load_ca_file(&bad.to_string_lossy()).is_err());
        assert!(load_ca_file("/nonexistent/ca.pem").is_err());
        let p = pki();
        let der = d.path().join("leaf.der");
        std::fs::write(&der, p.leaf_der.as_ref()).unwrap();
        assert_eq!(load_ca_file(&der.to_string_lossy()).unwrap().len(), 1);
    }
}
