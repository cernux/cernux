//! Passbolt through its official command-line tool `passbolt` (go-passbolt-cli), spec §5.4, D39.
//!
//! * Configured: the server address and the path of the user's OpenPGP private key file (the key
//!   is read by the tool, never copied by Cernux). The passphrase is typed when Cernux needs it,
//!   kept in memory only until Cernux locks, and given to the tool on its standard input (never
//!   as an argument, never in its environment, never on disk).
//! * The tool runs with its own configuration file in a private folder (`--config`, deleted on
//!   lock): the user's own passbolt setup is never read or written.
//! * MFA (TOTP) prompts are not supported yet: `--mfaMode none` makes the tool report it.
//! * Search lists only metadata (ID, name, username, URI); the password is decrypted only for
//!   the resource chosen when connecting.

use std::path::PathBuf;
use std::time::Duration;

use async_trait::async_trait;
use serde_json::Value;
use tokio::sync::Mutex;
use zeroize::Zeroizing;

use super::cli::{self, CliErr, CliOut};
use super::*;
use crate::discovery::text_mentions_host;
use crate::secret::{scrub_json, Sensitive};

/// The whole command, decrypting included. The tool's own limit for talking to the server is
/// [`NET_TIMEOUT`], after which it reports the server as not reachable.
const CMD_TIMEOUT: Duration = Duration::from_secs(60);
const NET_TIMEOUT: &str = "30s";

pub struct PassboltProvider {
    server_url: Option<String>,
    key_path: Option<String>,
    cli_path: Option<String>,
    ca_cert_path: Option<String>,
    runtime_dir: PathBuf,
    passphrase: Mutex<Option<Sensitive>>,
    closed: std::sync::atomic::AtomicBool,
    /// The server did not answer: skipped until it does (D49).
    unanswered: reach::Unanswered,
}

#[derive(Debug)]
enum PbErr {
    NotInstalled,
    NoPassphrase,
    BadPassphrase,
    Mfa,
    Tls,
    Offline,
    NotFound,
    /// The server did not answer (now or before): the text says since when.
    Unanswered(String),
    Failed(String),
}

fn classify(out: &CliOut) -> PbErr {
    let e = out.stderr.to_ascii_lowercase();
    if (e.contains("private key") && (e.contains("decrypt") || e.contains("passphrase") || e.contains("password"))) || e.contains("checksum failure") || e.contains("incorrect key") {
        PbErr::BadPassphrase
    } else if e.contains("mfa") || e.contains("totp") {
        PbErr::Mfa
    } else if e.contains("x509") || e.contains("certificate") {
        PbErr::Tls
    } else if ["no such host", "connection refused", "network is unreachable", "i/o timeout", "context deadline exceeded"].iter().any(|m| e.contains(m)) {
        PbErr::Offline
    } else if e.contains("not found") || e.contains("404") || e.contains("does not exist") {
        PbErr::NotFound
    } else {
        PbErr::Failed(cli::first_line(&out.stderr))
    }
}

fn not_ready(e: PbErr) -> (ProviderState, String, Option<ProviderAction>) {
    match e {
        PbErr::NotInstalled => (
            ProviderState::NotConfigured,
            "The Passbolt CLI was not found: install it from github.com/passbolt/go-passbolt-cli or set its path.".into(),
            Some(ProviderAction::Configure),
        ),
        PbErr::NoPassphrase => (ProviderState::Locked, "Enter your Passbolt passphrase.".into(), Some(ProviderAction::EnterMasterPassword)),
        PbErr::BadPassphrase => (ProviderState::AuthRequired, "That passphrase does not open your Passbolt private key.".into(), Some(ProviderAction::EnterMasterPassword)),
        PbErr::Mfa => (
            ProviderState::Error,
            "This Passbolt account requires MFA, which Cernux does not support yet.".into(),
            Some(ProviderAction::Configure),
        ),
        PbErr::Tls => (
            ProviderState::Error,
            "Untrusted server certificate: set the CA certificate (Linux) or install it in the system.".into(),
            Some(ProviderAction::Configure),
        ),
        PbErr::Offline => (ProviderState::Offline, "The Passbolt server cannot be reached.".into(), Some(ProviderAction::Retry)),
        PbErr::NotFound => (ProviderState::NotFound, "Not found.".into(), None),
        PbErr::Unanswered(m) => (ProviderState::Offline, m, Some(ProviderAction::Retry)),
        PbErr::Failed(m) => (ProviderState::Error, format!("Passbolt CLI: {m}"), Some(ProviderAction::Retry)),
    }
}

fn str_at<'a>(v: &'a Value, k: &str) -> Option<&'a str> {
    v.get(k).and_then(Value::as_str)
}

pub fn resource_matches_host(r: &Value, host: &str) -> bool {
    ["name", "uri", "username"].iter().filter_map(|k| str_at(r, k)).any(|t| text_mentions_host(t, host))
}

/// Passbolt resource ids are UUIDs.
fn valid_id(id: &str) -> bool {
    id.len() == 36 && id.chars().all(|c| c.is_ascii_hexdigit() || c == '-')
}

/// The CA file to give the CLI: Go reads only PEM from `SSL_CERT_FILE` (a DER certificate would
/// be ignored without a word), so a DER file is written as PEM into the private folder.
fn cli_ca_file(ca: &str, dir: &std::path::Path) -> Result<PathBuf, String> {
    let bytes = std::fs::read(ca).map_err(|_| format!("cannot read the CA certificate file \"{ca}\""))?;
    if crate::net::is_pem(&bytes) {
        return Ok(PathBuf::from(ca));
    }
    let certs = crate::net::load_ca_file(ca)?;
    let out = dir.join("ca.pem");
    std::fs::write(&out, crate::net::to_pem(&certs)).map_err(|_| "cannot write the CA certificate for the CLI".to_string())?;
    Ok(out)
}

impl PassboltProvider {
    pub fn new(inst: &ProviderInstance, runtime_dir: PathBuf) -> Self {
        PassboltProvider {
            server_url: inst.server_url.as_deref().map(str::trim).filter(|s| !s.is_empty()).map(|s| s.trim_end_matches('/').to_string()),
            key_path: inst.key_path.as_deref().and_then(crate::model::clean_path),
            cli_path: inst.cli_path.as_deref().and_then(crate::model::clean_path),
            ca_cert_path: inst.ca_cert_path.as_deref().and_then(crate::model::clean_path),
            runtime_dir,
            passphrase: Mutex::new(None),
            closed: std::sync::atomic::AtomicBool::new(false),
            unanswered: reach::Unanswered::default(),
        }
    }

    fn is_closed(&self) -> bool {
        self.closed.load(std::sync::atomic::Ordering::SeqCst)
    }

    fn skipped(&self) -> PbErr {
        PbErr::Unanswered(self.unanswered.note("The Passbolt server"))
    }

    /// Run `passbolt <args>` with the passphrase on standard input. Not at all while the server
    /// is marked as not answering; a failure to reach it marks it.
    async fn passbolt(&self, args: &[&str], passphrase: &Sensitive) -> Result<CliOut, PbErr> {
        if self.is_closed() {
            return Err(PbErr::NoPassphrase);
        }
        if self.unanswered.is_marked() {
            return Err(self.skipped());
        }
        let (Some(url), Some(key)) = (&self.server_url, &self.key_path) else {
            return Err(PbErr::Failed("the server address and the private key file are required".into()));
        };
        crate::vault::ensure_private_dir(&self.runtime_dir).map_err(|_| PbErr::Failed("cannot create the CLI folder".into()))?;
        let config = self.runtime_dir.join("cernux-passbolt.toml");
        let config = config.to_string_lossy().to_string();
        let mut full: Vec<&str> = args.to_vec();
        full.extend(["--config", config.as_str(), "--serverAddress", url.as_str(), "--userPrivateKeyFile", key.as_str(), "--mfaMode", "none", "--timeout", NET_TIMEOUT]);
        let names: &[&str] = if cfg!(windows) { &["passbolt.exe"] } else { &["passbolt"] };
        let exes = cli::executables(names, self.cli_path.as_deref());
        // Go reads extra trusted CAs from SSL_CERT_FILE on Linux and other Unix systems.
        let ca_file = match &self.ca_cert_path {
            Some(ca) => Some(cli_ca_file(ca, &self.runtime_dir).map_err(PbErr::Failed)?),
            None => None,
        };
        let mut env: Vec<(&str, &std::ffi::OsStr)> = Vec::new();
        if let Some(ca) = &ca_file {
            env.push(("SSL_CERT_FILE", ca.as_os_str()));
        }
        let mut input = Zeroizing::new(passphrase.expose().as_bytes().to_vec());
        input.push(b'\n');
        match cli::run(&exes, &full, &env, Some(&input), &self.runtime_dir, CMD_TIMEOUT).await {
            Ok(out) if out.ok => {
                self.unanswered.clear();
                Ok(out)
            }
            Ok(out) if matches!(classify(&out), PbErr::Offline) => {
                self.unanswered.mark();
                Err(self.skipped())
            }
            // It answered (an error the callers read), or failed before reaching the server.
            Ok(out) => Ok(out),
            Err(CliErr::Timeout) => {
                self.unanswered.mark();
                Err(self.skipped())
            }
            Err(CliErr::NotInstalled) => Err(PbErr::NotInstalled),
            Err(CliErr::Failed(m)) => Err(PbErr::Failed(m)),
        }
    }

    async fn current_passphrase(&self) -> Result<Sensitive, PbErr> {
        self.passphrase.lock().await.clone().ok_or(PbErr::NoPassphrase)
    }
}

#[async_trait]
impl CredentialProvider for PassboltProvider {
    fn validate_config(&self) -> Result<(), String> {
        match &self.server_url {
            Some(u) if crate::providers::bitwarden::valid_server_url(u) => {}
            _ => return Err("Passbolt server address: use https://, or http:// for localhost only.".into()),
        }
        let key = self.key_path.as_deref().ok_or("Select your Passbolt private key file (.asc, from your recovery kit).")?;
        let meta = std::fs::metadata(key).map_err(|_| format!("The private key file \"{key}\" cannot be read."))?;
        if !meta.is_file() || meta.len() > 1024 * 1024 {
            return Err(format!("\"{key}\" is not a private key file."));
        }
        let text = Zeroizing::new(std::fs::read_to_string(key).unwrap_or_default());
        if !text.contains("BEGIN PGP PRIVATE KEY BLOCK") {
            return Err(format!("\"{key}\" is not an OpenPGP private key."));
        }
        if let Some(p) = &self.cli_path {
            cli::check_cli_path(p, "passbolt")?;
        }
        if let Some(ca) = &self.ca_cert_path {
            crate::net::load_ca_file(ca)?;
        }
        Ok(())
    }

    async fn status(&self) -> (ProviderState, Option<String>, Option<ProviderAction>) {
        if self.is_closed() || self.passphrase.lock().await.is_none() {
            let (s, m, a) = not_ready(PbErr::NoPassphrase);
            return (s, Some(m), a);
        }
        if self.unanswered.is_marked() {
            let (s, m, a) = not_ready(self.skipped());
            return (s, Some(m), a);
        }
        (ProviderState::Ready, None, None)
    }

    async fn authenticate(&self, input: AuthInput) -> AuthOutcome {
        let AuthInput::MasterPassword(pw) = input else {
            return AuthOutcome { state: ProviderState::Locked, message: Some("Enter your Passbolt passphrase.".into()), updated_secret: None };
        };
        // Asked by the user: the server is tried even if it did not answer before.
        self.unanswered.clear();
        // Check it by logging in (listing folders is the smallest call that needs the key).
        let res = match self.passbolt(&["list", "folder", "--json"], &pw).await {
            Ok(out) if out.ok => Ok(()),
            Ok(out) => Err(classify(&out)),
            Err(e) => Err(e),
        };
        match res {
            Ok(()) => {
                *self.passphrase.lock().await = Some(pw);
                AuthOutcome { state: ProviderState::Ready, message: Some("Unlocked.".into()), updated_secret: None }
            }
            Err(e) => {
                let (state, m, _) = not_ready(e);
                let state = if state == ProviderState::Error { ProviderState::AuthRequired } else { state };
                AuthOutcome { state, message: Some(m), updated_secret: None }
            }
        }
    }

    async fn search(&self, query: &HostQuery) -> SearchOutcome {
        let pw = match self.current_passphrase().await {
            Ok(p) => p,
            Err(e) => {
                let (s, m, a) = not_ready(e);
                return SearchOutcome::not_ready(s, m, a);
            }
        };
        let out = match self.passbolt(&["list", "resource", "--json", "-c", "ID", "-c", "Name", "-c", "Username", "-c", "URI", "-c", "FolderParentID"], &pw).await {
            Ok(o) if o.ok => o,
            Ok(o) => {
                let e = classify(&o);
                if matches!(e, PbErr::BadPassphrase) {
                    *self.passphrase.lock().await = None;
                }
                let (s, m, a) = not_ready(e);
                return SearchOutcome::not_ready(s, m, a);
            }
            Err(e) => {
                let (s, m, a) = not_ready(e);
                return SearchOutcome::not_ready(s, m, a);
            }
        };
        let Ok(mut v) = serde_json::from_slice::<Value>(&out.stdout) else {
            return SearchOutcome::not_ready(ProviderState::Error, "Passbolt CLI: unexpected answer.", Some(ProviderAction::Retry));
        };
        let candidates = v
            .as_array()
            .map(|list| {
                list.iter()
                    .filter(|r| resource_matches_host(r, &query.address))
                    .filter_map(|r| {
                        Some(Candidate {
                            credential_ref: str_at(r, "id").filter(|id| valid_id(id))?.to_string(),
                            title: str_at(r, "name").unwrap_or("(untitled)").to_string(),
                            username: str_at(r, "username").filter(|s| !s.is_empty()).map(str::to_string),
                            location: str_at(r, "folder_parent_id").filter(|s| !s.is_empty()).map(|_| "Folder".to_string()),
                        })
                    })
                    .collect()
            })
            .unwrap_or_default();
        scrub_json(&mut v);
        SearchOutcome { state: ProviderState::Ready, candidates, complete: true, message: None, action: None }
    }

    async fn resolve(&self, credential_ref: &str, query: &HostQuery) -> Result<Resolved, ResolveError> {
        if !valid_id(credential_ref) {
            return Err(ResolveError::Gone);
        }
        let unavailable = |e: PbErr| {
            let (state, message, action) = not_ready(e);
            ResolveError::Unavailable { state, message, action }
        };
        let pw = self.current_passphrase().await.map_err(unavailable)?;
        let out = self.passbolt(&["get", "resource", "--id", credential_ref, "--json"], &pw).await.map_err(unavailable)?;
        if !out.ok {
            return match classify(&out) {
                PbErr::NotFound => Err(ResolveError::Gone),
                e => Err(unavailable(e)),
            };
        }
        let mut r: Value = serde_json::from_slice(&out.stdout).map_err(|_| unavailable(PbErr::Failed("unexpected answer".into())))?;
        let result = if !resource_matches_host(&r, &query.address) {
            Err(ResolveError::NotMatching)
        } else {
            match str_at(&r, "password").filter(|p| !p.is_empty()) {
                Some(p) => Ok(Resolved {
                    username: str_at(&r, "username").filter(|s| !s.is_empty()).map(str::to_string),
                    password: Zeroizing::new(p.to_string()),
                    title: str_at(&r, "name").map(str::to_string),
                }),
                None => Err(unavailable(PbErr::Failed("this resource has no password".into()))),
            }
        };
        scrub_json(&mut r);
        result
    }

    fn close(&self) {
        self.closed.store(true, std::sync::atomic::Ordering::SeqCst);
    }

    async fn lock(&self) {
        self.close();
        *self.passphrase.lock().await = None;
        let _ = std::fs::remove_dir_all(&self.runtime_dir);
    }

    fn unanswered(&self) -> Option<&reach::Unanswered> {
        Some(&self.unanswered)
    }

    async fn answers(&self) -> bool {
        match &self.server_url {
            Some(url) if !self.is_closed() => reach::server_answers(url, "/healthcheck/status.json", self.ca_cert_path.as_deref()).await,
            _ => true,
        }
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use crate::model::ProviderKind;
    use std::os::unix::fs::PermissionsExt;

    /// Fake `passbolt` following go-passbolt-cli: the passphrase arrives on standard input.
    /// Records argv to check that no secret ever appears there.
    const FAKE_PASSBOLT: &str = r#"#!/bin/sh
LOG="$(dirname "$0")/argv.log"
echo "$@" >> "$LOG"
read -r PW
[ -e "$(dirname "$0")/down" ] && { echo 'Error: Login: Get "https://passbolt.example.test/auth/verify.json": dial tcp: lookup passbolt.example.test: no such host' >&2; exit 1; }
[ "$PW" = "correct horse" ] || { echo "Error: Login: Decrypting User Private Key: openpgp: invalid data: private key checksum failure" >&2; exit 1; }
case "$1 $2" in
  "list folder") echo '[]' ;;
  "list resource") cat <<'EOF'
[{"id":"11111111-2222-3333-4444-555555555555","name":"web01","username":"deploy","uri":"ssh://10.20.0.11","folder_parent_id":"f"},
 {"id":"22222222-2222-3333-4444-555555555555","name":"web10","username":"deploy","uri":"ssh://10.20.0.110"},
 {"id":"33333333-2222-3333-4444-555555555555","name":"db01 (10.20.0.11 replica)","username":"admin","uri":""}]
EOF
  ;;
  "get resource")
    case "$4" in
      11111111-2222-3333-4444-555555555555) echo '{"id":"11111111-2222-3333-4444-555555555555","name":"web01","username":"deploy","uri":"ssh://10.20.0.11","password":"PB-SECRET-1"}' ;;
      22222222-2222-3333-4444-555555555555) echo '{"id":"22222222-2222-3333-4444-555555555555","name":"web10","username":"deploy","uri":"ssh://10.20.0.110","password":"x"}' ;;
      *) echo "Error: Getting Resource: Resource not found" >&2; exit 1 ;;
    esac ;;
esac
"#;

    #[tokio::test]
    async fn unlock_search_resolve_with_fake_cli() {
        let d = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(d.path().join("rt")).unwrap();
        let exe = d.path().join("passbolt");
        std::fs::write(&exe, FAKE_PASSBOLT).unwrap();
        std::fs::set_permissions(&exe, std::fs::Permissions::from_mode(0o755)).unwrap();
        let key = d.path().join("passbolt_private.asc");
        std::fs::write(&key, "-----BEGIN PGP PRIVATE KEY BLOCK-----\nfictitious\n-----END PGP PRIVATE KEY BLOCK-----\n").unwrap();
        let mut inst = ProviderInstance::new_kind(ProviderKind::Passbolt, "Passbolt");
        inst.server_url = Some("https://passbolt.example.test/".into());
        inst.key_path = Some(key.to_string_lossy().into());
        inst.cli_path = Some(exe.to_string_lossy().into());
        let p = PassboltProvider::new(&inst, d.path().join("rt").join("pb-1"));
        p.validate_config().unwrap();
        let q = HostQuery { address: "10.20.0.11".into(), port: 22 };

        assert_eq!(p.status().await.2, Some(ProviderAction::EnterMasterPassword));
        assert!(!p.search(&q).await.complete);
        let bad = p.authenticate(AuthInput::MasterPassword(Sensitive::new("wrong".into()))).await;
        assert_eq!(bad.state, ProviderState::AuthRequired);
        assert!(bad.message.unwrap().contains("does not open"));
        let ok = p.authenticate(AuthInput::MasterPassword(Sensitive::new("correct horse".into()))).await;
        assert_eq!(ok.state, ProviderState::Ready);

        let s = p.search(&q).await;
        assert!(s.complete);
        let ids: Vec<&str> = s.candidates.iter().map(|c| c.credential_ref.as_str()).collect();
        assert_eq!(ids, vec!["11111111-2222-3333-4444-555555555555", "33333333-2222-3333-4444-555555555555"]);
        assert_eq!(s.candidates[0].location.as_deref(), Some("Folder"));

        let r = p.resolve("11111111-2222-3333-4444-555555555555", &q).await.unwrap();
        assert_eq!((r.username.as_deref(), r.password.as_str()), (Some("deploy"), "PB-SECRET-1"));
        assert!(matches!(p.resolve("22222222-2222-3333-4444-555555555555", &q).await, Err(ResolveError::NotMatching)));
        assert!(matches!(p.resolve("99999999-2222-3333-4444-555555555555", &q).await, Err(ResolveError::Gone)));

        p.lock().await;
        assert_eq!(p.status().await.0, ProviderState::Locked);
        assert!(!d.path().join("rt").join("pb-1").exists());
        let argv = std::fs::read_to_string(d.path().join("argv.log")).unwrap();
        for secret in ["correct horse", "PB-SECRET-1", "fictitious"] {
            assert!(!argv.contains(secret), "{secret} leaked into argv");
        }
        assert!(argv.contains("--mfaMode none") && argv.contains("--config"));

        // A DER CA file reaches the CLI as PEM, written in its private folder.
        let der = d.path().join("ca.der");
        let pki = crate::net::testing::pki();
        std::fs::write(&der, pki.leaf_der.as_ref()).unwrap();
        let rt = d.path().join("rt").join("pb-2");
        crate::vault::ensure_private_dir(&rt).unwrap();
        let copy = cli_ca_file(&der.to_string_lossy(), &rt).unwrap();
        assert_eq!(copy, rt.join("ca.pem"));
        assert_eq!(crate::net::load_ca_file(&copy.to_string_lossy()).unwrap(), vec![pki.leaf_der.clone()]);
        assert!(crate::net::is_pem(&std::fs::read(&copy).unwrap()));
        let pem = d.path().join("ca.pem");
        std::fs::write(&pem, crate::net::to_pem(std::slice::from_ref(&pki.leaf_der))).unwrap();
        assert_eq!(cli_ca_file(&pem.to_string_lossy(), &rt).unwrap(), pem, "a PEM file is used as it is");

        // Configuration checks.
        let mut bad = inst.clone();
        bad.server_url = Some("http://passbolt.example.test".into());
        assert!(PassboltProvider::new(&bad, d.path().join("x")).validate_config().is_err());
        let mut bad = inst.clone();
        bad.key_path = Some(exe.to_string_lossy().into());
        assert!(PassboltProvider::new(&bad, d.path().join("x")).validate_config().unwrap_err().contains("not an OpenPGP private key"));
    }

    /// D49: a server that cannot be reached is not asked again until it answers.
    #[tokio::test]
    async fn a_server_that_does_not_answer_is_skipped_until_it_does() {
        let d = tempfile::tempdir().unwrap();
        let exe = d.path().join("passbolt");
        std::fs::write(&exe, FAKE_PASSBOLT).unwrap();
        std::fs::set_permissions(&exe, std::fs::Permissions::from_mode(0o755)).unwrap();
        let key = d.path().join("passbolt_private.asc");
        std::fs::write(&key, "-----BEGIN PGP PRIVATE KEY BLOCK-----\nfictitious\n-----END PGP PRIVATE KEY BLOCK-----\n").unwrap();
        // The background check asks this server (its certificate is not trusted: an answer all the same).
        let port = crate::net::testing::serve(&crate::net::testing::pki(), "200 OK", b"{}".to_vec()).await;
        let mut inst = ProviderInstance::new_kind(ProviderKind::Passbolt, "Passbolt");
        inst.server_url = Some(format!("https://localhost:{port}"));
        inst.key_path = Some(key.to_string_lossy().into());
        inst.cli_path = Some(exe.to_string_lossy().into());
        let p = PassboltProvider::new(&inst, d.path().join("pb-1"));
        let q = HostQuery { address: "10.20.0.11".into(), port: 22 };
        let calls = || std::fs::read_to_string(d.path().join("argv.log")).unwrap_or_default().lines().count();
        let down = d.path().join("down");
        let pw = || AuthInput::MasterPassword(Sensitive::new("correct horse".into()));
        assert_eq!(p.authenticate(pw()).await.state, ProviderState::Ready);

        std::fs::write(&down, "").unwrap();
        let s = p.search(&q).await;
        assert!(!s.complete && s.state == ProviderState::Offline && s.action == Some(ProviderAction::Retry));
        assert!(s.message.unwrap().contains("did not answer (just now): skipped"));
        let n = calls();
        // Skipped at once: the tool is not run again.
        assert!(!p.search(&q).await.complete);
        let Err(ResolveError::Unavailable { state, .. }) = p.resolve("11111111-2222-3333-4444-555555555555", &q).await else { panic!() };
        assert_eq!(state, ProviderState::Offline);
        assert_eq!(p.status().await.0, ProviderState::Offline);
        assert_eq!(calls(), n);

        // The background check: the server answers again.
        std::fs::remove_file(&down).unwrap();
        assert!(p.answers().await);
        p.unanswered().unwrap().end_check(true);
        assert!(p.search(&q).await.complete);

        // Retry forgets it at once; so does unlocking again.
        std::fs::write(&down, "").unwrap();
        assert!(!p.search(&q).await.complete);
        std::fs::remove_file(&down).unwrap();
        p.unanswered().unwrap().clear();
        assert!(p.search(&q).await.complete);
        std::fs::write(&down, "").unwrap();
        assert!(!p.search(&q).await.complete);
        std::fs::remove_file(&down).unwrap();
        assert_eq!(p.authenticate(pw()).await.state, ProviderState::Ready);
        assert!(p.search(&q).await.complete);
    }
}
