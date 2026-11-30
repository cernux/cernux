//! 1Password through the official `op` CLI with the desktop app integration (spec §5.3, D39).
//!
//! * Cernux never sees the 1Password password: `op` asks the 1Password app, which shows its own
//!   approval (Touch ID, Windows Hello, system password...). This needs 1Password › Settings ›
//!   Developer › "Integrate with 1Password CLI". No service-account token is used.
//! * `op` runs with its own empty configuration folder (`OP_CONFIG_DIR`, deleted on lock): the
//!   user's own `op` setup is never touched. No secret is ever passed as an argument.
//! * Search: login, password, server and database items whose title, website or username
//!   mention the host (exact, boundary-checked match). The value is fetched only when connecting.

use std::path::PathBuf;
use std::time::Duration;

use async_trait::async_trait;
use serde_json::Value;
use tokio::sync::Mutex;
use zeroize::Zeroizing;

use super::cli::{self, CliErr, CliOut};
use super::*;
use crate::discovery::text_mentions_host;
use crate::secret::scrub_json;

/// Long enough for the user to approve in the 1Password app.
const CMD_TIMEOUT: Duration = Duration::from_secs(120);

pub struct OnePasswordProvider {
    cli_path: Option<String>,
    account: Option<String>,
    vault: Option<String>,
    runtime_dir: PathBuf,
    /// One `op` command at a time (approval prompts must not pile up).
    lock: Mutex<()>,
    closed: std::sync::atomic::AtomicBool,
}

#[derive(Debug)]
enum OpErr {
    NotInstalled,
    NeedsSignIn,
    Denied,
    NotFound,
    Timeout,
    Failed(String),
}

fn classify(out: &CliOut) -> OpErr {
    let e = out.stderr.to_ascii_lowercase();
    if e.contains("isn't an item") || e.contains("not found") && e.contains("item") {
        OpErr::NotFound
    } else if e.contains("dismissed") || e.contains("denied") || e.contains("declined") {
        OpErr::Denied
    } else if ["not currently signed in", "not signed in", "no account", "account is not", "sign in", "signin", "desktop app", "app is locked", "session expired", "authorization"]
        .iter()
        .any(|m| e.contains(m))
    {
        OpErr::NeedsSignIn
    } else {
        OpErr::Failed(cli::first_line(&out.stderr))
    }
}

fn not_ready(e: OpErr) -> (ProviderState, String, Option<ProviderAction>) {
    match e {
        OpErr::NotInstalled => (
            ProviderState::NotConfigured,
            "The 1Password CLI (op) was not found. Install it (developer.1password.com/docs/cli) or set its path in Settings › Password managers › Edit.".into(),
            Some(ProviderAction::Configure),
        ),
        OpErr::NeedsSignIn => (
            ProviderState::Locked,
            "Sign in to 1Password: click Sign in, then approve Cernux in the 1Password app (1Password › Settings › Developer › \u{201c}Integrate with 1Password CLI\u{201d} must be on).".into(),
            Some(ProviderAction::SignIn),
        ),
        OpErr::Denied => (ProviderState::Denied, "The request was not approved in 1Password.".into(), Some(ProviderAction::SignIn)),
        OpErr::NotFound => (ProviderState::NotFound, "Not found.".into(), None),
        OpErr::Timeout => (ProviderState::Offline, "1Password did not answer in time (was the approval prompt left open?).".into(), Some(ProviderAction::Retry)),
        OpErr::Failed(m) => (ProviderState::Error, format!("1Password CLI: {m}"), Some(ProviderAction::Retry)),
    }
}

fn str_at<'a>(v: &'a Value, k: &str) -> Option<&'a str> {
    v.get(k).and_then(Value::as_str)
}

/// Texts of an item that may name the host: title, website URLs, the list's username hint, and
/// plain (not concealed) fields.
fn host_texts(item: &Value) -> Vec<&str> {
    let mut t: Vec<&str> = Vec::new();
    t.extend(str_at(item, "title"));
    t.extend(str_at(item, "additional_information"));
    if let Some(urls) = item.get("urls").and_then(Value::as_array) {
        t.extend(urls.iter().filter_map(|u| str_at(u, "href")));
    }
    if let Some(fields) = item.get("fields").and_then(Value::as_array) {
        t.extend(fields.iter().filter(|f| str_at(f, "type") != Some("CONCEALED")).filter_map(|f| str_at(f, "value")));
    }
    t
}

pub fn item_matches_host(item: &Value, host: &str) -> bool {
    host_texts(item).iter().any(|t| text_mentions_host(t, host))
}

fn valid_item_id(id: &str) -> bool {
    !id.is_empty() && id.len() <= 64 && id.chars().all(|c| c.is_ascii_alphanumeric())
}

/// (username, password) of an `op item get` answer: by purpose, then by id/label.
pub fn credentials(item: &Value) -> (Option<String>, Option<String>) {
    let fields = item.get("fields").and_then(Value::as_array).map(Vec::as_slice).unwrap_or_default();
    let find = |purpose: &str, name: &str| {
        fields
            .iter()
            .find(|f| str_at(f, "purpose") == Some(purpose))
            .or_else(|| fields.iter().find(|f| str_at(f, "id") == Some(name) || str_at(f, "label").is_some_and(|l| l.eq_ignore_ascii_case(name))))
            .and_then(|f| str_at(f, "value"))
            .filter(|v| !v.is_empty())
            .map(str::to_string)
    };
    let user = find("USERNAME", "username");
    let pass = find("PASSWORD", "password").or_else(|| {
        fields.iter().find(|f| str_at(f, "type") == Some("CONCEALED")).and_then(|f| str_at(f, "value")).filter(|v| !v.is_empty()).map(str::to_string)
    });
    (user, pass)
}

fn candidate(item: &Value) -> Option<Candidate> {
    Some(Candidate {
        credential_ref: str_at(item, "id").filter(|id| valid_item_id(id))?.to_string(),
        title: str_at(item, "title").unwrap_or("(untitled)").to_string(),
        username: str_at(item, "additional_information").filter(|s| !s.is_empty()).map(str::to_string),
        location: item.get("vault").and_then(|v| str_at(v, "name")).map(str::to_string),
    })
}

impl OnePasswordProvider {
    pub fn new(inst: &ProviderInstance, runtime_dir: PathBuf) -> Self {
        let clean = |o: &Option<String>| o.as_deref().map(str::trim).filter(|s| !s.is_empty()).map(str::to_string);
        OnePasswordProvider {
            cli_path: inst.cli_path.as_deref().and_then(crate::model::clean_path),
            account: clean(&inst.account),
            vault: clean(&inst.vault),
            runtime_dir,
            lock: Mutex::new(()),
            closed: std::sync::atomic::AtomicBool::new(false),
        }
    }

    fn is_closed(&self) -> bool {
        self.closed.load(std::sync::atomic::Ordering::SeqCst)
    }

    async fn op(&self, args: &[&str]) -> Result<CliOut, OpErr> {
        if self.is_closed() {
            return Err(OpErr::NeedsSignIn);
        }
        crate::vault::ensure_private_dir(&self.runtime_dir).map_err(|_| OpErr::Failed("cannot create the CLI folder".into()))?;
        let mut full: Vec<&str> = args.to_vec();
        if let Some(a) = &self.account {
            full.extend(["--account", a.as_str()]);
        }
        let names: &[&str] = if cfg!(windows) { &["op.exe"] } else { &["op"] };
        let exes = cli::executables(names, self.cli_path.as_deref());
        let cfg = self.runtime_dir.as_os_str();
        cli::run(&exes, &full, &[("OP_CONFIG_DIR", cfg)], None, &self.runtime_dir, CMD_TIMEOUT).await.map_err(|e| match e {
            CliErr::NotInstalled => OpErr::NotInstalled,
            CliErr::Timeout => OpErr::Timeout,
            CliErr::Failed(m) => OpErr::Failed(m),
        })
    }

    async fn whoami(&self) -> Result<(), OpErr> {
        let out = self.op(&["whoami", "--format", "json"]).await?;
        if out.ok {
            Ok(())
        } else {
            Err(classify(&out))
        }
    }
}

#[async_trait]
impl CredentialProvider for OnePasswordProvider {
    fn capabilities(&self) -> Capabilities {
        Capabilities { search_by_host: true, needs_external_app: true, lockable: true, returns_secrets_with_metadata: false }
    }

    fn validate_config(&self) -> Result<(), String> {
        if let Some(p) = &self.cli_path {
            cli::check_cli_path(p, "op")?;
        }
        for (what, v) in [("account", &self.account), ("vault", &self.vault)] {
            if v.as_deref().is_some_and(|s| s.len() > 200 || s.starts_with('-') || s.chars().any(char::is_control)) {
                return Err(format!("Invalid 1Password {what}."));
            }
        }
        Ok(())
    }

    async fn status(&self) -> (ProviderState, Option<String>, Option<ProviderAction>) {
        let _g = self.lock.lock().await;
        match self.whoami().await {
            Ok(()) => (ProviderState::Ready, None, None),
            Err(e) => {
                let (s, m, a) = not_ready(e);
                (s, Some(m), a)
            }
        }
    }

    async fn authenticate(&self, _input: AuthInput) -> AuthOutcome {
        let _g = self.lock.lock().await;
        // Any command that needs the account makes the 1Password app ask for approval.
        let res = match self.op(&["vault", "list", "--format", "json"]).await {
            Ok(out) if out.ok => Ok(()),
            Ok(out) => Err(classify(&out)),
            Err(e) => Err(e),
        };
        match res {
            Ok(()) => AuthOutcome { state: ProviderState::Ready, message: Some("Signed in to 1Password.".into()), updated_secret: None },
            Err(e) => {
                let (state, m, _) = not_ready(e);
                AuthOutcome { state, message: Some(m), updated_secret: None }
            }
        }
    }

    async fn search(&self, query: &HostQuery) -> SearchOutcome {
        let _g = self.lock.lock().await;
        let mut args = vec!["item", "list", "--categories", "Login,Password,Server,Database", "--format", "json"];
        if let Some(v) = &self.vault {
            args.extend(["--vault", v.as_str()]);
        }
        let out = match self.op(&args).await {
            Ok(o) if o.ok => o,
            Ok(o) => {
                let (s, m, a) = not_ready(classify(&o));
                return SearchOutcome::not_ready(s, m, a);
            }
            Err(e) => {
                let (s, m, a) = not_ready(e);
                return SearchOutcome::not_ready(s, m, a);
            }
        };
        let Ok(mut v) = serde_json::from_slice::<Value>(&out.stdout) else {
            return SearchOutcome::not_ready(ProviderState::Error, "1Password CLI: unexpected answer.", Some(ProviderAction::Retry));
        };
        let candidates: Vec<Candidate> = v.as_array().map(|items| items.iter().filter(|i| item_matches_host(i, &query.address)).filter_map(candidate).collect()).unwrap_or_default();
        scrub_json(&mut v);
        SearchOutcome { state: ProviderState::Ready, candidates, complete: true, message: None, action: None }
    }

    async fn resolve(&self, credential_ref: &str, query: &HostQuery) -> Result<Resolved, ResolveError> {
        if !valid_item_id(credential_ref) {
            return Err(ResolveError::Gone);
        }
        let _g = self.lock.lock().await;
        let unavailable = |e: OpErr| {
            let (state, message, action) = not_ready(e);
            ResolveError::Unavailable { state, message, action }
        };
        let mut out = self.op(&["item", "get", credential_ref, "--format", "json", "--reveal"]).await.map_err(unavailable)?;
        if !out.ok && out.stderr.contains("unknown flag") {
            // op before 2.20 shows concealed values in JSON without --reveal.
            out = self.op(&["item", "get", credential_ref, "--format", "json"]).await.map_err(unavailable)?;
        }
        if !out.ok {
            return match classify(&out) {
                OpErr::NotFound => Err(ResolveError::Gone),
                e => Err(unavailable(e)),
            };
        }
        let mut item: Value = serde_json::from_slice(&out.stdout).map_err(|_| unavailable(OpErr::Failed("unexpected answer".into())))?;
        let result = if !item_matches_host(&item, &query.address) {
            Err(ResolveError::NotMatching)
        } else {
            match credentials(&item) {
                (user, Some(p)) => Ok(Resolved { username: user, password: Zeroizing::new(p), title: str_at(&item, "title").map(str::to_string) }),
                _ => Err(unavailable(OpErr::Failed("this item has no password".into()))),
            }
        };
        scrub_json(&mut item);
        result
    }

    fn close(&self) {
        self.closed.store(true, std::sync::atomic::Ordering::SeqCst);
    }

    async fn lock(&self) {
        self.close();
        let _g = self.lock.lock().await;
        // End this app's CLI authorization; the 1Password app itself is not locked by Cernux.
        let names: &[&str] = if cfg!(windows) { &["op.exe"] } else { &["op"] };
        let exes = cli::executables(names, self.cli_path.as_deref());
        if self.runtime_dir.exists() {
            let mut args = vec!["signout"];
            if let Some(a) = &self.account {
                args.extend(["--account", a.as_str()]);
            }
            let _ = cli::run(&exes, &args, &[("OP_CONFIG_DIR", self.runtime_dir.as_os_str())], None, &self.runtime_dir, Duration::from_secs(10)).await;
        }
        let _ = std::fs::remove_dir_all(&self.runtime_dir);
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use crate::model::ProviderKind;
    use std::os::unix::fs::PermissionsExt;

    /// Fake `op` following the documented CLI behaviour; records argv to check that no secret
    /// ever appears there. Approval happens when "approved" exists (the 1Password app's prompt).
    const FAKE_OP: &str = r#"#!/bin/sh
D="$OP_CONFIG_DIR"
echo "$@" >> "$D/../argv.log"
signed() { [ -f "$D/../approved" ]; }
case "$1 $2" in
  "whoami --format") signed || { echo "[ERROR] 2026/11/30 account is not signed in" >&2; exit 1; }; echo '{"url":"my.1password.com","email":"demo@example.test"}' ;;
  "vault list") [ -f "$D/../will-approve" ] && touch "$D/../approved"; signed || { echo "[ERROR] authorization prompt dismissed, please try again" >&2; exit 1; }; echo '[{"id":"v1","name":"Servers"}]' ;;
  "item list")
    signed || { echo "[ERROR] account is not signed in" >&2; exit 1; }
    cat <<'EOF'
[{"id":"aaaa1111","title":"web01 deploy","vault":{"id":"v1","name":"Servers"},"category":"LOGIN","additional_information":"deploy","urls":[{"primary":true,"href":"ssh://10.20.0.11"}]},
 {"id":"bbbb2222","title":"web10","vault":{"id":"v1","name":"Servers"},"category":"LOGIN","additional_information":"deploy","urls":[{"href":"ssh://10.20.0.110"}]},
 {"id":"cccc3333","title":"root on 10.20.0.11","vault":{"id":"v2","name":"Private"},"category":"SERVER"}]
EOF
    ;;
  "item get")
    signed || { echo "[ERROR] account is not signed in" >&2; exit 1; }
    case "$3" in
      aaaa1111) echo '{"id":"aaaa1111","title":"web01 deploy","urls":[{"href":"ssh://10.20.0.11"}],"fields":[{"id":"username","type":"STRING","purpose":"USERNAME","label":"username","value":"deploy"},{"id":"password","type":"CONCEALED","purpose":"PASSWORD","label":"password","value":"OP-SECRET-1"}]}' ;;
      bbbb2222) echo '{"id":"bbbb2222","title":"web10","urls":[{"href":"ssh://10.20.0.110"}],"fields":[{"id":"password","type":"CONCEALED","purpose":"PASSWORD","value":"x"}]}' ;;
      *) echo "[ERROR] \"$3\" isn't an item. Specify the item with its UUID, name, or domain." >&2; exit 1 ;;
    esac ;;
  "signout "*|"signout") rm -f "$D/../approved" ;;
esac
"#;

    #[tokio::test]
    async fn sign_in_search_resolve_with_fake_cli() {
        let d = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(d.path().join("rt")).unwrap();
        let exe = d.path().join("op");
        std::fs::write(&exe, FAKE_OP).unwrap();
        std::fs::set_permissions(&exe, std::fs::Permissions::from_mode(0o755)).unwrap();
        let mut inst = ProviderInstance::new_kind(ProviderKind::Onepassword, "1Password");
        inst.cli_path = Some(exe.to_string_lossy().into());
        let p = OnePasswordProvider::new(&inst, d.path().join("rt").join("op-1"));
        let q = HostQuery { address: "10.20.0.11".into(), port: 22 };
        assert!(p.validate_config().is_ok());

        // Not signed in: no search, and the UI offers "Sign in".
        let (s, _, a) = p.status().await;
        assert_eq!((s, a), (ProviderState::Locked, Some(ProviderAction::SignIn)));
        assert!(!p.search(&q).await.complete);
        // The user dismisses the 1Password prompt, then approves it.
        assert_eq!(p.authenticate(AuthInput::None).await.state, ProviderState::Denied);
        std::fs::write(d.path().join("rt").join("will-approve"), "").unwrap();
        assert_eq!(p.authenticate(AuthInput::None).await.state, ProviderState::Ready);
        assert_eq!(p.status().await.0, ProviderState::Ready);

        let s = p.search(&q).await;
        assert!(s.complete);
        let found: Vec<(&str, Option<&str>)> = s.candidates.iter().map(|c| (c.credential_ref.as_str(), c.location.as_deref())).collect();
        assert_eq!(found, vec![("aaaa1111", Some("Servers")), ("cccc3333", Some("Private"))], "10.20.0.110 must not match");

        let r = p.resolve("aaaa1111", &q).await.unwrap();
        assert_eq!((r.username.as_deref(), r.password.as_str()), (Some("deploy"), "OP-SECRET-1"));
        assert!(matches!(p.resolve("bbbb2222", &q).await, Err(ResolveError::NotMatching)));
        assert!(matches!(p.resolve("dddd4444", &q).await, Err(ResolveError::Gone)));
        assert!(matches!(p.resolve("bad;id", &q).await, Err(ResolveError::Gone)));

        p.lock().await;
        assert!(!d.path().join("rt").join("op-1").exists(), "the CLI folder is deleted on lock");
        assert!(!d.path().join("rt").join("approved").exists(), "signed out on lock");
        let argv = std::fs::read_to_string(d.path().join("rt").join("argv.log")).unwrap();
        assert!(!argv.contains("OP-SECRET-1"));
    }
}
