//! Integration tests against a REAL, disposable OpenSSH server (tests/sshd, run by
//! scripts/test-ssh-integration.sh). Ignored by default; they need SSHC_IT_ADDR and
//! SSHC_IT_KEY. Never point them at real infrastructure.

use std::sync::Arc;
use std::time::Duration;

use serde_json::Value;
use tauri::ipc::{Channel, InvokeResponseBody};
use tokio::sync::mpsc;

use super::connect::{self, ConnectRequest, CredentialChoice, Ctx, Target};
use super::TermEvent;
use crate::model::{Context, Host, SudoConfig, SudoMethod, SudoSource};
use crate::state::AppState;

fn env() -> Option<(String, u16, String)> {
    let a = std::env::var("SSHC_IT_ADDR").ok()?;
    let (h, p) = a.rsplit_once(':')?;
    Some((h.to_string(), p.parse().ok()?, std::env::var("SSHC_IT_KEY").ok()?))
}

fn json_channel<T>() -> (Channel<T>, mpsc::UnboundedReceiver<Value>) {
    let (tx, rx) = mpsc::unbounded_channel();
    let ch = Channel::new(move |b| {
        if let InvokeResponseBody::Json(s) = b {
            let _ = tx.send(serde_json::from_str(&s).unwrap_or(Value::Null));
        }
        Ok(())
    });
    (ch, rx)
}

struct H {
    app: Arc<AppState>,
    _dir: tempfile::TempDir,
}

async fn harness(addr: &str, port: u16, user: &str) -> H {
    let dir = tempfile::tempdir().unwrap();
    let app = Arc::new(AppState::new(dir.path().to_path_buf()));
    app.create("integration test master pw".into()).await.unwrap();
    app.mutate(|s| {
        s.contexts.push(Context { id: "ctx".into(), name: "it".into(), allowed_providers: None });
        s.hosts.push(Host {
            id: "h1".into(),
            context_id: "ctx".into(),
            address: addr.into(),
            port,
            hostname: None,
            label: None,
            username: Some(user.into()),
            inventory_ids: vec!["i".into()],
            associations: vec![],
            preferred_reference: None,
            sudo: SudoConfig::default(),
            login_key: None,
            entry_title: None,
            missing: false,
            ai: Default::default(),
        });
        Ok(())
    })
    .await
    .unwrap();
    H { app, _dir: dir }
}

/// Drive a connection, answering prompts like a user would. Returns all events.
async fn drive(h: &H, req: ConnectRequest, answers: Vec<(&'static str, Option<String>)>, accept_key: bool) -> Vec<Value> {
    let (ch, mut rx) = json_channel();
    let ctx = Arc::new(Ctx { app: h.app.clone(), events: ch, epoch: h.app.epoch(), quiet: None });
    tokio::spawn(connect::run(ctx, req));
    let mut out = Vec::new();
    let mut answers = answers.into_iter();
    loop {
        let ev = tokio::time::timeout(Duration::from_secs(60), rx.recv()).await.expect("timeout").expect("closed");
        let ty = ev["type"].as_str().unwrap_or("").to_string();
        out.push(ev.clone());
        let rid = ev["request_id"].as_str().map(|s| s.to_string());
        let resp = match ty.as_str() {
            "host_key_unknown" => Some(connect::ConnectResponse::HostKey { accept: accept_key }),
            "input_required" => {
                let (kind, val) = answers.next().expect("unexpected input prompt");
                assert_eq!(ev["kind"], kind);
                Some(connect::ConnectResponse::Input { value: val })
            }
            "done" => break,
            _ => None,
        };
        if let (Some(r), Some(id)) = (resp, rid) {
            let tx = h.app.pending.lock().unwrap().remove(&id).unwrap();
            tx.send(r).unwrap();
        }
    }
    out
}

fn has(evs: &[Value], ty: &str) -> bool {
    evs.iter().any(|e| e["type"] == ty)
}

async fn run_cmd(h: &H, session_id: &str, cmd: &str, expect: &str) -> String {
    let (ch, mut rx) = json_channel::<TermEvent>();
    h.app.sessions.attach(session_id, ch, "main".into()).unwrap();
    h.app.sessions.get(session_id).unwrap().send(cmd.as_bytes()).await.unwrap();
    let mut buf = String::new();
    let deadline = tokio::time::Instant::now() + Duration::from_secs(20);
    while !buf.contains(expect) {
        match tokio::time::timeout_at(deadline, rx.recv()).await {
            Ok(Some(v)) => buf.push_str(v["data"].as_str().unwrap_or("")),
            _ => break,
        }
    }
    buf
}

fn req(cred: CredentialChoice, sudo: Option<SudoSource>) -> ConnectRequest {
    req_m(cred, sudo, SudoMethod::SudoI)
}

fn req_m(cred: CredentialChoice, sudo: Option<SudoSource>, sudo_method: SudoMethod) -> ConnectRequest {
    ConnectRequest {
        target: Target::Host { host_id: "h1".into() },
        credential: Some(cred),
        username: None,
        sudo,
        sudo_method,
        cols: 100,
        rows: 30,
        purpose: Default::default(),
        replace_key: None,
        continues: None,
        tunnel: None,
    }
}

fn sudo_statuses(evs: &[Value]) -> Vec<String> {
    evs.iter().filter(|e| e["type"] == "sudo").map(|e| e["status"].as_str().unwrap().to_string()).collect()
}

fn sudo_message(evs: &[Value], status: &str) -> String {
    evs.iter().find(|e| e["type"] == "sudo" && e["status"] == status).map(|e| e["message"].as_str().unwrap().to_string()).unwrap_or_default()
}

fn session_id(evs: &[Value]) -> String {
    evs.iter().find(|e| e["type"] == "connected").expect("connected")["session_id"].as_str().unwrap().to_string()
}

/// Wait (max 10 s) until the session's "root" badge has the expected value.
async fn wait_elevated(h: &H, sid: &str, want: bool) -> super::ConnSummary {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    loop {
        let sum = h.app.sessions.list().into_iter().find(|s| s.id == sid).unwrap().summary;
        if sum.elevated == want || tokio::time::Instant::now() >= deadline {
            return sum;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

#[tokio::test(flavor = "multi_thread")]
#[ignore]
async fn ssh_it_password_hostkey_and_sudo() {
    let Some((addr, port, _)) = env() else { return };
    let h = harness(&addr, port, "alice").await;

    // A22: unknown key -> user rejects -> no credential is requested.
    let evs = drive(&h, req(CredentialChoice::AskPassword, None), vec![], false).await;
    assert!(has(&evs, "host_key_unknown"));
    assert!(has(&evs, "failed"));
    assert!(!has(&evs, "input_required"), "no credential before host verification");

    // A21: password auth (asked at connect time, not stored) + A23 sudo with same password.
    let evs = drive(
        &h,
        req(CredentialChoice::AskPassword, Some(SudoSource::SamePassword)),
        vec![("password", Some("alice-pass-123".into()))],
        true,
    )
    .await;
    assert!(has(&evs, "connected"), "{evs:?}");
    let sudo: Vec<_> = evs.iter().filter(|e| e["type"] == "sudo").map(|e| e["status"].as_str().unwrap().to_string()).collect();
    assert!(sudo.contains(&"password_sent".to_string()), "{sudo:?}");
    assert!(sudo.contains(&"elevated".to_string()), "{sudo:?}");
    let sid = evs.iter().find(|e| e["type"] == "connected").unwrap()["session_id"].as_str().unwrap().to_string();
    let out = run_cmd(&h, &sid, "echo UID=$(id -u)\n", "UID=0").await;
    assert!(out.contains("UID=0"), "{out}");
    assert!(!out.contains("alice-pass-123"), "password must never be echoed");
    // The sudo exchange (command, prompt, marker) is hidden after success.
    assert!(!out.contains("SSHC"), "sudo exchange must not be displayed: {out}");
    let sum = &evs.iter().find(|e| e["type"] == "connected").unwrap()["summary"];
    assert_eq!(sum["user"], "alice");
    assert!(sum["login"].as_str().unwrap().contains("typed by you"), "{sum}");
    assert!(sum["host_key"].as_str().unwrap().contains("confirmed by you now"), "{sum}");
    let info = h.app.sessions.list().into_iter().find(|s| s.id == sid).unwrap();
    assert!(info.summary.sudo.as_deref().unwrap_or("").starts_with("Elevated"), "{:?}", info.summary);
    // Known host persisted; second connection does not prompt.
    let evs = drive(&h, req(CredentialChoice::AskPassword, None), vec![("password", Some("alice-pass-123".into()))], false).await;
    assert!(!has(&evs, "host_key_unknown"));
    assert!(has(&evs, "connected"));

    // Wrong password: exactly one attempt, no fallback.
    let evs = drive(&h, req(CredentialChoice::AskPassword, None), vec![("password", Some("wrong".into()))], false).await;
    assert!(has(&evs, "failed"));
    // Lets the UI fall back to the normal search/choice (no automatic retry).
    assert_eq!(evs.iter().find(|e| e["type"] == "failed").unwrap()["credential_status"], "rejected");
    assert_eq!(evs.iter().filter(|e| e["type"] == "input_required").count(), 1);

    // A22: changed host key blocks BEFORE authentication.
    h.app
        .mutate(|s| {
            s.known_hosts[0].fingerprint = "SHA256:AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA".into();
            Ok(())
        })
        .await
        .unwrap();
    let evs = drive(&h, req(CredentialChoice::AskPassword, None), vec![], true).await;
    assert!(has(&evs, "host_key_changed"));
    assert!(has(&evs, "failed"));
    assert!(!has(&evs, "input_required"));

    // "Replace key": only exactly the presented key over exactly the saved one; the saved key
    // stays when anything else comes.
    let changed = evs.iter().find(|e| e["type"] == "host_key_changed").unwrap().clone();
    let (old, new) = (changed["expected_fingerprint"].as_str().unwrap().to_string(), changed["presented_fingerprint"].as_str().unwrap().to_string());
    let with_replace = |old: &str, new: &str| {
        let mut r = req(CredentialChoice::AskPassword, None);
        r.replace_key = Some(crate::ssh::connect::KeyReplace { old: old.into(), new: new.into() });
        r
    };
    let saved = || async { h.app.read(|s| s.known_hosts[0].fingerprint.clone()).await.unwrap() };
    let evs = drive(&h, with_replace(&old, "SHA256:BBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBB"), vec![], true).await;
    assert!(has(&evs, "host_key_changed") && !has(&evs, "input_required"), "another key than agreed: blocked");
    assert_eq!(saved().await, old, "saved key kept");
    let evs = drive(&h, with_replace("SHA256:CCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCC", &new), vec![], true).await;
    assert!(has(&evs, "host_key_changed") && !has(&evs, "input_required"), "saved key not the one the warning showed: blocked");
    assert_eq!(saved().await, old, "saved key kept");
    let evs = drive(&h, with_replace(&old, &new), vec![("password", Some("alice-pass-123".into()))], false).await;
    assert!(!has(&evs, "host_key_changed") && !has(&evs, "host_key_unknown"), "{evs:?}");
    assert!(has(&evs, "connected"), "{evs:?}");
    assert_eq!(saved().await, new, "replaced");
    assert_eq!(h.app.read(|s| s.known_hosts.len()).await.unwrap(), 1, "replaced, not added");
    h.app.sessions.close_all().await;
}

#[tokio::test(flavor = "multi_thread")]
#[ignore]
async fn ssh_it_nopasswd_sudo_sends_no_secret() {
    let Some((addr, port, _)) = env() else { return };
    let h = harness(&addr, port, "bob").await;
    let evs = drive(
        &h,
        req(CredentialChoice::AskPassword, Some(SudoSource::SamePassword)),
        vec![("password", Some("bob-pass-123".into()))],
        true,
    )
    .await;
    let sudo = sudo_statuses(&evs);
    assert!(sudo.contains(&"elevated".to_string()), "{sudo:?}");
    assert!(!sudo.contains(&"password_sent".to_string()), "NOPASSWD must not send a secret");
    // Only the login password was asked.
    assert_eq!(evs.iter().filter(|e| e["type"] == "input_required").count(), 1);
    h.app.sessions.close_all().await;
}

/// `Defaults:gina rootpw`: sudo asks for root's password (`%p` = root), so the login password is
/// never sent (no failed attempt in the server's logs, D42); the prompt is left to the user with
/// the bar, the user types root's password and the root shell is recognised.
#[tokio::test(flavor = "multi_thread")]
#[ignore]
async fn ssh_it_sudo_rootpw_never_tries_the_login_password() {
    let Some((addr, port, _)) = env() else { return };
    let h = harness(&addr, port, "gina").await;
    let evs = drive(
        &h,
        req(CredentialChoice::AskPassword, Some(SudoSource::SamePassword)),
        vec![("password", Some("gina-pass-123".into()))],
        true,
    )
    .await;
    let sudo = sudo_statuses(&evs);
    assert!(!sudo.contains(&"password_sent".to_string()) && !sudo.contains(&"rejected".to_string()), "{sudo:?}");
    assert!(sudo_message(&evs, "not_confirmed").contains("root's password"), "{evs:?}");
    let sid = session_id(&evs);
    let s = h.app.sessions.get(&sid).unwrap();
    assert_eq!(s.sudo_ui(), Some(super::SudoUi::NeedsPassword { command: "sudo -i".into(), for_user: Some("root".into()) }));
    assert!(!s.summary().elevated);
    let out = run_cmd(&h, &sid, "root-pass-123\n", "root@").await;
    assert!(!out.contains("root-pass-123") && !out.contains("gina-pass-123"), "{out}");
    let sum = wait_elevated(&h, &sid, true).await;
    assert!(sum.elevated && sum.sudo.as_deref().unwrap_or("").contains("typed by you"), "{sum:?}");
    assert_eq!(s.sudo_ui(), None, "typed by hand: nothing to remember");
    let out = run_cmd(&h, &sid, "echo UID=$(id -u)\n", "UID=0").await;
    assert!(out.contains("UID=0"), "{out}");
    // Nothing was rejected, so nothing is remembered as rejected.
    assert_eq!(h.app.read(|st| st.hosts[0].sudo.login_rejected.clone()).await.unwrap(), None);
    h.app.sessions.close_all().await;
}

/// The user chooses a password-manager entry for the waiting sudo prompt (the bar /
/// Ctrl+Shift+P); the root shell opens and Cernux offers to remember it; remembered, the next
/// "Connect as root" sends it once by itself (D42).
#[tokio::test(flavor = "multi_thread")]
#[ignore]
async fn ssh_it_sudo_entry_chosen_then_remembered() {
    let Some((addr, port, _)) = env() else { return };
    let h = harness(&addr, port, "gina").await;
    add_test_vault(&h).await;
    let evs = drive(
        &h,
        req(CredentialChoice::AskPassword, Some(SudoSource::SamePassword)),
        vec![("password", Some("gina-pass-123".into()))],
        true,
    )
    .await;
    let sid = session_id(&evs);
    let s = h.app.sessions.get(&sid).unwrap();
    assert!(matches!(s.sudo_ui(), Some(super::SudoUi::NeedsPassword { .. })), "{:?}", s.sudo_ui());
    // Nothing to remember yet.
    assert!(crate::commands::sudo_answer(&h.app, &sid, true).await.is_err());
    crate::commands::send_password_to_prompt(&h.app, &sid, "vault", "root-entry").await.unwrap();
    let sum = wait_elevated(&h, &sid, true).await;
    assert!(sum.sudo.as_deref().unwrap_or("").contains("chosen by you"), "{sum:?}");
    let ui = s.sudo_ui();
    assert!(
        matches!(&ui, Some(super::SudoUi::Remember { provider_id, credential_ref, .. }) if provider_id == "vault" && credential_ref == "root-entry"),
        "{ui:?}"
    );
    crate::commands::sudo_answer(&h.app, &sid, true).await.unwrap();
    assert_eq!(s.sudo_ui(), None);
    let src = h.app.read(|st| st.hosts[0].sudo.source.clone()).await.unwrap();
    assert!(matches!(&src, SudoSource::ProviderRef { credential_ref, title: Some(_), .. } if credential_ref == "root-entry"), "{src:?}");
    h.app.sessions.close_all().await;
    // Next time: sent once, automatically.
    let evs = drive(&h, req(CredentialChoice::AskPassword, Some(src)), vec![("password", Some("gina-pass-123".into()))], false).await;
    let sudo = sudo_statuses(&evs);
    assert!(sudo.contains(&"password_sent".to_string()) && sudo.contains(&"elevated".to_string()), "{sudo:?}");
    let sid = session_id(&evs);
    let out = run_cmd(&h, &sid, "echo UID=$(id -u)\n", "UID=0").await;
    assert!(out.contains("UID=0") && !out.contains("SSHC"), "{out}");
    h.app.sessions.close_all().await;
    // A learned entry that sudo rejects (root's password changed) is sent once, then forgotten.
    let stale = SudoSource::ProviderRef { provider_id: "vault".into(), credential_ref: "carol-wrong".into(), title: Some("old".into()) };
    let saved = stale.clone();
    h.app.mutate(move |st| Ok(st.hosts[0].sudo.source = saved)).await.unwrap();
    let evs = drive(&h, req(CredentialChoice::AskPassword, Some(stale)), vec![("password", Some("gina-pass-123".into()))], false).await;
    let sudo = sudo_statuses(&evs);
    assert_eq!(sudo.iter().filter(|s| *s == "password_sent").count(), 1, "{sudo:?}");
    assert!(sudo_message(&evs, "rejected").contains("no longer used for this host"), "{evs:?}");
    let src = h.app.read(|st| st.hosts[0].sudo.source.clone()).await.unwrap();
    assert_eq!(src, SudoSource::SamePassword);
    h.app.sessions.close_all().await;
    // And nothing is sent next time (sudo wants root's password, not gina's).
    let evs = drive(&h, req(CredentialChoice::AskPassword, Some(src)), vec![("password", Some("gina-pass-123".into()))], false).await;
    assert!(!sudo_statuses(&evs).contains(&"password_sent".to_string()), "{evs:?}");
    h.app.sessions.close_all().await;
}

/// Owner's report (0.2.1): sudo rule without a password only for the shell
/// (`erin ALL=(ALL) NOPASSWD: /bin/bash`): `sudo -i` works without a password, but the old
/// `sudo true` check asked for one (and sent it).
#[tokio::test(flavor = "multi_thread")]
#[ignore]
async fn ssh_it_sudo_shell_only_nopasswd() {
    let Some((addr, port, _)) = env() else { return };
    let h = harness(&addr, port, "erin").await;
    for (i, method) in [SudoMethod::SudoI, SudoMethod::SudoS].into_iter().enumerate() {
        let evs = drive(
            &h,
            req_m(CredentialChoice::AskPassword, Some(SudoSource::SamePassword), method),
            vec![("password", Some("erin-pass-123".into()))],
            i == 0,
        )
        .await;
        let sudo = sudo_statuses(&evs);
        assert!(sudo.contains(&"elevated".to_string()), "{method:?}: {sudo:?}");
        assert!(!sudo.contains(&"password_sent".to_string()), "no password may be sent: {sudo:?}");
        let sid = session_id(&evs);
        // The root shell's prompt is shown (owner's report: it was cut away with the exchange
        // when sudo did not ask for a password).
        let shown = h.app.sessions.get(&sid).unwrap().last_line().unwrap_or_default();
        assert!(shown.ends_with('#'), "{method:?}: root prompt shown: {shown:?}");
        let out = run_cmd(&h, &sid, "echo UID=$(id -u)\n", "UID=0").await;
        assert!(out.contains("UID=0"), "{out}");
        assert!(!out.contains("SSHC") && !out.contains("5379"), "exchange hidden: {out}");
        let sum = wait_elevated(&h, &sid, true).await;
        assert!(sum.sudo.as_deref().unwrap_or("").contains("no password needed"), "{sum:?}");
        // Leaving the root shell removes the "root" badge.
        run_cmd(&h, &sid, "exit\n", "erin@").await;
        let sum = wait_elevated(&h, &sid, false).await;
        assert!(!sum.elevated, "{sum:?}");
        assert!(sum.sudo.as_deref().unwrap_or("").ends_with("root shell closed"), "{sum:?}");
    }
    // "sudo su -" is not allowed for erin: sudo refuses (sudo 1.9 first asks for the password
    // and it is sent once; sudo-rs refuses at once). The reason is reported.
    let evs = drive(
        &h,
        req_m(CredentialChoice::AskPassword, Some(SudoSource::SamePassword), SudoMethod::SudoSu),
        vec![("password", Some("erin-pass-123".into()))],
        false,
    )
    .await;
    let sudo = sudo_statuses(&evs);
    assert!(sudo.contains(&"failed".to_string()) && !sudo.contains(&"elevated".to_string()), "{sudo:?}");
    let m = sudo_message(&evs, "failed");
    assert!(m.contains("not allowed") || m.contains("can't do that"), "{evs:?}");
    h.app.sessions.close_all().await;
}

/// `frank ALL=(ALL) NOPASSWD: /usr/bin/su -`: only "sudo su -" works without a password.
#[tokio::test(flavor = "multi_thread")]
#[ignore]
async fn ssh_it_sudo_su_only_nopasswd() {
    let Some((addr, port, _)) = env() else { return };
    let h = harness(&addr, port, "frank").await;
    let evs = drive(
        &h,
        req_m(CredentialChoice::AskPassword, Some(SudoSource::SamePassword), SudoMethod::SudoSu),
        vec![("password", Some("frank-pass-123".into()))],
        true,
    )
    .await;
    let sudo = sudo_statuses(&evs);
    assert!(sudo.contains(&"elevated".to_string()) && !sudo.contains(&"password_sent".to_string()), "{sudo:?}");
    let sid = session_id(&evs);
    let out = run_cmd(&h, &sid, "echo UID=$(id -u) HOME=$HOME\n", "UID=0").await;
    assert!(out.contains("UID=0 HOME=/root"), "{out}");
    h.app.sessions.close_all().await;
}

/// Methods with a password (alice: `ALL=(ALL) ALL`), and `su -` with root's password typed by
/// the user: Cernux never answers su's generic prompt, but recognises the root shell.
#[tokio::test(flavor = "multi_thread")]
#[ignore]
async fn ssh_it_sudo_methods_with_password_and_su() {
    let Some((addr, port, _)) = env() else { return };
    let h = harness(&addr, port, "alice").await;
    let evs = drive(
        &h,
        req_m(CredentialChoice::AskPassword, Some(SudoSource::SamePassword), SudoMethod::SudoS),
        vec![("password", Some("alice-pass-123".into()))],
        true,
    )
    .await;
    let sudo = sudo_statuses(&evs);
    assert!(sudo.contains(&"password_sent".to_string()) && sudo.contains(&"elevated".to_string()), "{sudo:?}");
    let sid = session_id(&evs);
    let out = run_cmd(&h, &sid, "echo UID=$(id -u) PWD=$PWD\n", "UID=0").await;
    assert!(out.contains("UID=0 PWD=/home/alice"), "sudo -s keeps the folder: {out}");

    let evs = drive(
        &h,
        req_m(CredentialChoice::AskPassword, Some(SudoSource::SamePassword), SudoMethod::SudoSu),
        vec![("password", Some("alice-pass-123".into()))],
        false,
    )
    .await;
    let sudo = sudo_statuses(&evs);
    assert!(sudo.contains(&"password_sent".to_string()) && sudo.contains(&"elevated".to_string()), "{sudo:?}");

    // A narrow terminal: the shell breaks the echo of the command over several lines.
    let mut narrow = req_m(CredentialChoice::AskPassword, Some(SudoSource::SamePassword), SudoMethod::SudoI);
    narrow.cols = 40;
    let evs = drive(&h, narrow, vec![("password", Some("alice-pass-123".into()))], false).await;
    let sudo = sudo_statuses(&evs);
    assert!(sudo.contains(&"password_sent".to_string()) && sudo.contains(&"elevated".to_string()), "{sudo:?}");
    let out = run_cmd(&h, &session_id(&evs), "echo UID=$(id -u)\n", "UID=0").await;
    assert!(out.contains("UID=0") && !out.contains("SSHC"), "{out}");

    // Key login (no password to send) and sudo asks: the prompt is left to the user.
    let Some((_, _, key)) = env() else { return };
    let evs = drive(
        &h,
        req_m(CredentialChoice::KeyFile { path: key, passphrase_ref: None, entry: None }, Some(SudoSource::SamePassword), SudoMethod::SudoI),
        vec![("key_passphrase", Some("key-pass-123".into()))],
        false,
    )
    .await;
    let sudo = sudo_statuses(&evs);
    assert!(sudo.contains(&"not_confirmed".to_string()) && !sudo.contains(&"password_sent".to_string()), "{sudo:?}");
    assert!(sudo_message(&evs, "not_confirmed").contains("has none"), "{evs:?}");
    // The prompt is shown; the user answers it and the root shell is recognised.
    let sid = session_id(&evs);
    let out = run_cmd(&h, &sid, "", "SSHC%").await;
    assert!(out.contains("SSHC%"), "{out}");
    run_cmd(&h, &sid, "alice-pass-123\n", "root@").await;
    assert!(wait_elevated(&h, &sid, true).await.elevated);

    // su -: the prompt is left to the user; nothing is sent automatically.
    let evs = drive(
        &h,
        req_m(CredentialChoice::AskPassword, Some(SudoSource::SamePassword), SudoMethod::Su),
        vec![("password", Some("alice-pass-123".into()))],
        false,
    )
    .await;
    let sudo = sudo_statuses(&evs);
    assert!(sudo.contains(&"not_confirmed".to_string()) && !sudo.contains(&"password_sent".to_string()), "{sudo:?}");
    assert!(sudo_message(&evs, "not_confirmed").contains("root's password"), "{evs:?}");
    let sid = session_id(&evs);
    assert!(!h.app.sessions.list().into_iter().find(|s| s.id == sid).unwrap().summary.elevated);
    // The user types root's password: the root shell is recognised.
    let out = run_cmd(&h, &sid, "root-pass-123\n", "root@").await;
    assert!(!out.contains("root-pass-123"), "{out}");
    let sum = wait_elevated(&h, &sid, true).await;
    assert!(sum.elevated && sum.sudo.as_deref().unwrap_or("").contains("typed by you"), "{sum:?}");
    let out = run_cmd(&h, &sid, "echo UID=$(id -u)\n", "UID=0").await;
    assert!(out.contains("UID=0"), "{out}");
    run_cmd(&h, &sid, "exit\n", "alice@").await;
    assert!(!wait_elevated(&h, &sid, false).await.elevated);
    h.app.sessions.close_all().await;
}

#[tokio::test(flavor = "multi_thread")]
#[ignore]
async fn ssh_it_key_file_auth() {
    let Some((addr, port, key)) = env() else { return };
    let h = harness(&addr, port, "alice").await;
    let evs = drive(&h, req(CredentialChoice::KeyFile { path: key, passphrase_ref: None, entry: None }, None), vec![("key_passphrase", Some("key-pass-123".into()))], true).await;
    assert!(has(&evs, "connected"), "{evs:?}");
    let sid = evs.iter().find(|e| e["type"] == "connected").unwrap()["session_id"].as_str().unwrap().to_string();
    let out = run_cmd(&h, &sid, "echo KEY-$((40+2))\n", "KEY-42").await;
    assert!(out.contains("KEY-42"));
    // Encrypted PKCS#8 key (parse error without passphrase): passphrase must be asked;
    // a wrong passphrase is retried locally, then the right one works.
    if let Ok(key2) = std::env::var("SSHC_IT_KEY2") {
        let evs = drive(
            &h,
            req(CredentialChoice::KeyFile { path: key2, passphrase_ref: None, entry: None }, None),
            vec![("key_passphrase", Some("wrong".into())), ("key_passphrase", Some("key-pass-123".into()))],
            false,
        )
        .await;
        assert!(has(&evs, "connected"), "{evs:?}");
    }
    // Passphrase encrypted in a Windows code page: typed normally (Unicode) it must work.
    if let Ok(k) = std::env::var("SSHC_IT_KEY_CP850") {
        let evs = drive(
            &h,
            req(CredentialChoice::KeyFile { path: k, passphrase_ref: None, entry: None }, None),
            vec![("key_passphrase", Some("Pass \u{e7}\u{e3}\u{20ac} 1".into()))],
            false,
        )
        .await;
        assert!(has(&evs, "connected"), "cp850 passphrase: {evs:?}");
    }
    // OpenSSH key encrypted with the legacy 3des-cbc cipher (bcrypt 100 rounds), $ @ , passphrase.
    if let Ok(k) = std::env::var("SSHC_IT_KEY_3DES") {
        let evs = drive(
            &h,
            req(CredentialChoice::KeyFile { path: k, passphrase_ref: None, entry: None }, None),
            vec![("key_passphrase", Some("k$y@pass,123".into()))],
            false,
        )
        .await;
        assert!(has(&evs, "connected"), "3des-cbc OpenSSH key: {evs:?}");
    }
    // Legacy OpenSSL PEM keys (AES-256-CBC, DES-EDE3-CBC, EC): correct passphrase must work.
    if let Ok(dir) = std::env::var("SSHC_PEM_DIR") {
        for name in ["rsa_pem_aes256", "rsa_pem_des3", "ec_pem_aes256", "ed_pkcs8_sha1_aes", "ed_pkcs8_sha1_des3"] {
            let path = format!("{dir}/{name}");
            let evs = drive(
                &h,
                req(CredentialChoice::KeyFile { path, passphrase_ref: None, entry: None }, None),
                vec![("key_passphrase", Some("key-pass-123".into()))],
                false,
            )
            .await;
            assert!(has(&evs, "connected"), "{name}: {evs:?}");
        }
    }
    // Lock: the session is kept (default policy).
    h.app.lock("test").await;
    assert!(!h.app.is_unlocked());
    assert!(h.app.sessions.get(&sid).is_ok());
    h.app.sessions.close_all().await;
}

/// In-memory password manager for tests: one entry for the host whose password is the key
/// passphrase.
struct TestVault;

#[async_trait::async_trait]
impl crate::providers::CredentialProvider for TestVault {
    fn validate_config(&self) -> Result<(), String> {
        Ok(())
    }
    async fn status(&self) -> (crate::providers::ProviderState, Option<String>, Option<crate::providers::ProviderAction>) {
        (crate::providers::ProviderState::Ready, None, None)
    }
    async fn authenticate(&self, _: crate::providers::AuthInput) -> crate::providers::AuthOutcome {
        crate::providers::AuthOutcome { state: crate::providers::ProviderState::Ready, message: None, updated_secret: None }
    }
    async fn search(&self, _: &crate::providers::HostQuery) -> crate::providers::SearchOutcome {
        crate::providers::SearchOutcome {
            state: crate::providers::ProviderState::Ready,
            candidates: vec![
                crate::providers::Candidate { credential_ref: "not-it".into(), title: "other".into(), username: None, location: None },
                crate::providers::Candidate { credential_ref: "key-entry".into(), title: "key".into(), username: Some("alice".into()), location: None },
            ],
            complete: true,
            message: None,
            action: None,
        }
    }
    async fn resolve(&self, r: &str, _: &crate::providers::HostQuery) -> Result<crate::providers::Resolved, crate::providers::ResolveError> {
        let (user, pw) = match r {
            "key-entry" => ("alice", "key-pass-123"),
            "carol-entry" => ("carol", "carol-pass-123"),
            "alice-entry" => ("alice", "alice-pass-123"),
            "root-entry" => ("root", "root-pass-123"),
            "carol-wrong" => ("carol", "not-carols-password"),
            // The manager is locked, or not running.
            "locked-entry" | "closed-entry" => {
                let action = if r == "locked-entry" { crate::providers::ProviderAction::EnterMasterPassword } else { crate::providers::ProviderAction::OpenExternalApp };
                return Err(crate::providers::ResolveError::Unavailable { state: crate::providers::ProviderState::Locked, message: "not now".into(), action: Some(action) });
            }
            _ => ("alice", "unrelated"),
        };
        Ok(crate::providers::Resolved { username: Some(user.into()), password: zeroize::Zeroizing::new(pw.into()), title: Some(r.into()) })
    }
    fn close(&self) {}
    async fn lock(&self) {}
}

#[tokio::test(flavor = "multi_thread")]
#[ignore]
async fn ssh_it_key_passphrase_from_password_manager() {
    let Some((addr, port, key)) = env() else { return };
    let h = harness(&addr, port, "alice").await;
    h.app
        .mutate(|s| {
            s.providers.push(crate::model::ProviderInstance {
                id: "vault".into(),
                kind: crate::model::ProviderKind::Keepassxc,
                name: "test vault".into(),
                enabled: true,
                endpoint: None,
                server_url: None,
                cli_path: None,
                ca_cert_path: None,
                use_system_ca: true,
                remember_master_password: false,
                account: None,
                vault: None,
                key_path: None,
            });
            Ok(())
        })
        .await
        .unwrap();
    h.app.providers.write().await.insert("vault".into(), Arc::new(TestVault));
    // No passphrase prompt expected: it must come from the password manager.
    let evs = drive(&h, req(CredentialChoice::KeyFile { path: key, passphrase_ref: None, entry: None }, None), vec![], true).await;
    assert!(has(&evs, "connected"), "{evs:?}");
    let from = evs.iter().find(|e| e["type"] == "passphrase_from_vault").expect("passphrase_from_vault event");
    assert_eq!(from["credential_ref"], "key-entry");
    assert!(!has(&evs, "input_required"));

    // "Key file..." chosen together with an entry, host without username: username and
    // passphrase come from the entry, nothing is asked, and the key is remembered.
    let key = std::env::var("SSHC_IT_KEY").unwrap();
    h.app.mutate(|s| { s.hosts[0].username = None; Ok(()) }).await.unwrap();
    let entry = crate::model::CredentialRef { provider_id: "vault".into(), credential_ref: "key-entry".into() };
    let evs = drive(&h, req(CredentialChoice::KeyFile { path: key.clone(), passphrase_ref: None, entry: Some(entry) }, None), vec![], false).await;
    assert!(has(&evs, "connected") && !has(&evs, "input_required"), "{evs:?}");
    let lk = h.app.read(|s| s.hosts[0].login_key.clone()).await.unwrap();
    assert!(matches!(lk, Some(crate::model::LoginKey::File { ref path, .. }) if *path == key), "{lk:?}");
    // Next click (remembered entry only): the remembered key is used even though this server
    // also accepts passwords.
    let evs = drive(&h, req(CredentialChoice::ProviderRef { provider_id: "vault".into(), credential_ref: "key-entry".into() }, None), vec![], false).await;
    assert!(has(&evs, "connected"), "{evs:?}");
    let sum = &evs.iter().find(|e| e["type"] == "connected").unwrap()["summary"];
    assert!(sum["login"].as_str().unwrap().contains("remembered for this host"), "{sum}");
    h.app.sessions.close_all().await;
}

/// The chosen entry's manager is locked: the interface is told what it needs, to connect again
/// with the same entry. A manager that cannot answer is a failure: another entry is searched.
#[tokio::test(flavor = "multi_thread")]
#[ignore]
async fn ssh_it_chosen_entry_in_a_locked_manager() {
    let Some((addr, port, _)) = env() else { return };
    let h = harness(&addr, port, "alice").await;
    add_test_vault(&h).await;
    let entry = |r: &str| CredentialChoice::ProviderRef { provider_id: "vault".into(), credential_ref: r.into() };
    let evs = drive(&h, req(entry("locked-entry"), None), vec![], true).await;
    let at = |t: &str| evs.iter().position(|e| e["type"] == t).unwrap_or_else(|| panic!("no {t}: {evs:?}"));
    assert!(at("manager_not_ready") < at("failed"));
    let e = &evs[at("manager_not_ready")];
    assert_eq!((e["provider_id"].as_str(), e["action"].as_str(), e["state"].as_str()), (Some("vault"), Some("enter_master_password"), Some("LOCKED")), "{e}");
    assert_eq!(evs[at("failed")]["credential_status"], "unavailable");
    let evs = drive(&h, req(entry("closed-entry"), None), vec![], false).await;
    assert!(has(&evs, "failed") && !has(&evs, "manager_not_ready"), "{evs:?}");
    let evs = drive(&h, req(entry("alice-entry"), None), vec![], false).await;
    assert!(has(&evs, "connected"), "{evs:?}");
    h.app.sessions.close_all().await;
}

/// Key-only server user (password login disabled) whose sudo needs the password stored in the
/// password-manager entry: everything must be automatic (key found in ~/.ssh, its passphrase
/// found in the password manager, sudo with the entry's password), and remembered.
#[tokio::test(flavor = "multi_thread")]
#[ignore]
async fn ssh_it_key_only_login_with_entry_password_for_sudo() {
    let Some((addr, port, _)) = env() else { return };
    let Ok(home) = std::env::var("SSHC_IT_HOME") else { return };
    // Tests run with --test-threads=1: changing HOME/agent socket is safe here.
    std::env::set_var("HOME", &home);
    std::env::remove_var("SSH_AUTH_SOCK");
    let h = harness(&addr, port, "carol").await;
    h.app
        .mutate(|s| {
            s.hosts[0].username = None;
            s.providers.push(crate::model::ProviderInstance {
                id: "vault".into(),
                kind: crate::model::ProviderKind::Keepassxc,
                name: "test vault".into(),
                enabled: true,
                endpoint: None,
                server_url: None,
                cli_path: None,
                ca_cert_path: None,
                use_system_ca: true,
                remember_master_password: false,
                account: None,
                vault: None,
                key_path: None,
            });
            Ok(())
        })
        .await
        .unwrap();
    h.app.providers.write().await.insert("vault".into(), Arc::new(TestVault));
    let cred = CredentialChoice::ProviderRef { provider_id: "vault".into(), credential_ref: "carol-entry".into() };
    let evs = drive(&h, req(cred.clone(), Some(SudoSource::SamePassword)), vec![], true).await;
    assert!(has(&evs, "connected"), "{evs:?}");
    assert!(!has(&evs, "input_required"), "nothing should be asked: {evs:?}");
    assert!(evs.iter().any(|e| e["type"] == "stage" && e["stage"] == "key_login"), "key login must be used: {evs:?}");
    let sudo: Vec<_> = evs.iter().filter(|e| e["type"] == "sudo").map(|e| e["status"].as_str().unwrap().to_string()).collect();
    assert!(sudo.contains(&"elevated".to_string()), "{sudo:?}");
    let sid = evs.iter().find(|e| e["type"] == "connected").unwrap()["session_id"].as_str().unwrap().to_string();
    let out = run_cmd(&h, &sid, "echo UID=$(id -u)\n", "UID=0").await;
    assert!(out.contains("UID=0"), "{out}");
    assert!(!out.contains("SSHC"), "{out}");
    let sum = &evs.iter().find(|e| e["type"] == "connected").unwrap()["summary"];
    assert!(sum["login"].as_str().unwrap().contains("SSH key"), "{sum}");
    let det = sum["detail"].as_str().unwrap_or("");
    assert!(det.contains("Key passphrase from test vault") && det.contains("kept for sudo"), "{sum}");
    let key = h.app.read(|s| s.hosts[0].login_key.clone()).await.unwrap();
    assert!(matches!(key, Some(crate::model::LoginKey::File { ref passphrase_ref, .. }) if passphrase_ref.as_ref().is_some_and(|r| r.credential_ref == "key-entry")), "{key:?}");
    // Second time: still fully automatic.
    let evs = drive(&h, req(cred, Some(SudoSource::SamePassword)), vec![], false).await;
    assert!(has(&evs, "connected") && !has(&evs, "input_required"), "{evs:?}");
    h.app.sessions.close_all().await;
}

/// sudo rejects the entry's password (key login, the entry is only for sudo): it is sent once,
/// remembered as rejected for this host, and not sent again next time (D42).
#[tokio::test(flavor = "multi_thread")]
#[ignore]
async fn ssh_it_sudo_rejected_password_not_sent_again() {
    let Some((addr, port, _)) = env() else { return };
    let Ok(home) = std::env::var("SSHC_IT_HOME") else { return };
    std::env::set_var("HOME", &home);
    std::env::remove_var("SSH_AUTH_SOCK");
    let h = harness(&addr, port, "carol").await;
    add_test_vault(&h).await;
    let cred = CredentialChoice::ProviderRef { provider_id: "vault".into(), credential_ref: "carol-wrong".into() };
    let evs = drive(&h, req(cred.clone(), Some(SudoSource::SamePassword)), vec![], true).await;
    assert!(has(&evs, "connected"), "{evs:?}");
    let sudo = sudo_statuses(&evs);
    assert_eq!(sudo.iter().filter(|s| *s == "password_sent").count(), 1, "{sudo:?}");
    assert!(sudo.contains(&"rejected".to_string()), "{sudo:?}");
    let sid = session_id(&evs);
    assert!(matches!(h.app.sessions.get(&sid).unwrap().sudo_ui(), Some(super::SudoUi::NeedsPassword { .. })));
    let rejected = h.app.read(|st| st.hosts[0].sudo.login_rejected.clone()).await.unwrap();
    assert_eq!(rejected.as_deref(), Some("entry:vault:carol-wrong"));
    h.app.sessions.close_all().await;
    let evs = drive(&h, req(cred, Some(SudoSource::SamePassword)), vec![], false).await;
    let sudo = sudo_statuses(&evs);
    assert!(!sudo.contains(&"password_sent".to_string()), "{sudo:?}");
    assert!(sudo_message(&evs, "not_confirmed").contains("rejected the login password on this host before"), "{evs:?}");
    h.app.sessions.close_all().await;
}

async fn add_test_vault(h: &H) {
    h.app
        .mutate(|s| {
            s.providers.push(crate::model::ProviderInstance {
                id: "vault".into(),
                kind: crate::model::ProviderKind::Keepassxc,
                name: "test vault".into(),
                enabled: true,
                endpoint: None,
                server_url: None,
                cli_path: None,
                ca_cert_path: None,
                use_system_ca: true,
                remember_master_password: false,
                account: None,
                vault: None,
                key_path: None,
            });
            Ok(())
        })
        .await
        .unwrap();
    h.app.providers.write().await.insert("vault".into(), Arc::new(TestVault));
}

async fn read_until(rx: &mut mpsc::UnboundedReceiver<Value>, buf: &mut String, expect: &str) {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(20);
    while !buf.contains(expect) {
        match tokio::time::timeout_at(deadline, rx.recv()).await {
            Ok(Some(v)) => buf.push_str(v["data"].as_str().unwrap_or("")),
            _ => break,
        }
    }
}

/// Ctrl+Shift+P: refused without a password prompt; with "sudo -v" waiting, the login entry's
/// password is typed and accepted, and never echoed.
#[tokio::test(flavor = "multi_thread")]
#[ignore]
async fn ssh_it_password_on_request() {
    let Some((addr, port, _)) = env() else { return };
    let h = harness(&addr, port, "alice").await;
    add_test_vault(&h).await;
    let cred = CredentialChoice::ProviderRef { provider_id: "vault".into(), credential_ref: "alice-entry".into() };
    let evs = drive(&h, req(cred, None), vec![], true).await;
    let sid = evs.iter().find(|e| e["type"] == "connected").expect("connected")["session_id"].as_str().unwrap().to_string();
    let s = h.app.sessions.get(&sid).unwrap();
    assert_eq!(s.meta.refs.first().map(|r| r.credential_ref.as_str()), Some("alice-entry"));

    let (ch, mut rx) = json_channel::<TermEvent>();
    h.app.sessions.attach(&sid, ch, "main".into()).unwrap();
    let mut buf = String::new();
    s.send(b"echo READY\n").await.unwrap();
    read_until(&mut rx, &mut buf, "READY\r\n").await;
    let e = crate::commands::send_password_to_prompt(&h.app, &sid, "vault", "alice-entry").await.unwrap_err();
    assert!(e.to_string().contains("No password prompt"), "{e}");

    s.send(b"sudo -k; sudo -p 'Password for it: ' -v && echo VERIFIED-OK\n").await.unwrap();
    read_until(&mut rx, &mut buf, "Password for it: ").await;
    tokio::time::sleep(Duration::from_millis(300)).await;
    crate::commands::send_password_to_prompt(&h.app, &sid, "vault", "alice-entry").await.unwrap();
    read_until(&mut rx, &mut buf, "VERIFIED-OK\r\n").await;
    assert!(buf.contains("VERIFIED-OK\r\n"), "{buf}");
    assert!(!buf.contains("alice-pass-123"), "password must not be echoed");
    // A manager not allowed for the host is refused.
    let e = crate::commands::send_password_to_prompt(&h.app, &sid, "other", "x").await.unwrap_err();
    assert!(e.to_string().contains("not allowed"), "{e}");
    h.app.sessions.close_all().await;
}

/// SFTP: dedicated connection (purpose "sftp") and SFTP on an open terminal session; upload and
/// download of a folder, no overwrite without consent, links not followed, rename, delete;
/// locking closes SFTP sessions.
#[tokio::test(flavor = "multi_thread")]
#[ignore]
async fn ssh_it_sftp() {
    let Some((addr, port, _)) = env() else { return };
    let h = harness(&addr, port, "alice").await;
    add_test_vault(&h).await;
    let cred = CredentialChoice::ProviderRef { provider_id: "vault".into(), credential_ref: "alice-entry".into() };
    let mut r = req(cred.clone(), None);
    r.purpose = connect::Purpose::Sftp;
    let evs = drive(&h, r, vec![], true).await;
    let ready = evs.iter().find(|e| e["type"] == "sftp_ready").unwrap_or_else(|| panic!("{evs:?}"));
    assert!(!has(&evs, "connected"), "no terminal for SFTP");
    let c = h.app.sftp.get(ready["sftp_id"].as_str().unwrap()).unwrap();
    let home = crate::sftp::list_remote(&c, "").await.unwrap();
    assert_eq!(home.path, "/home/alice");

    // Local tree: a.txt, sub/b.bin (300 KiB), sub/loop -> .. (must not be followed).
    let src = tempfile::tempdir().unwrap();
    let base = src.path().join("tree");
    std::fs::create_dir_all(base.join("sub")).unwrap();
    std::fs::write(base.join("a.txt"), b"hello sftp").unwrap();
    let big: Vec<u8> = (0..300 * 1024).map(|i| (i * 7 % 251) as u8).collect();
    std::fs::write(base.join("sub/b.bin"), &big).unwrap();
    #[cfg(unix)]
    std::os::unix::fs::symlink("..", base.join("sub/loop")).unwrap();

    let remote_dir = crate::sftp::remote_join(&home.path, "it-upload");
    let _ = crate::sftp::remove_remote(&c, &remote_dir).await;
    c.sftp.create_dir(remote_dir.as_str()).await.unwrap();
    let (ch, mut rx) = json_channel::<crate::sftp::TransferEvent>();
    let go = std::sync::atomic::AtomicBool::new(false);
    crate::sftp::upload(&c, vec![base.join("a.txt").display().to_string(), base.join("sub").display().to_string()], &remote_dir, false, &ch, &go)
        .await
        .unwrap();
    let mut evs = Vec::new();
    while let Ok(v) = rx.try_recv() {
        evs.push(v);
    }
    let fin = evs.iter().find(|e| e["type"] == "finished").expect("finished");
    assert_eq!(fin["files"], 2, "{evs:?}");
    assert!(evs.iter().any(|e| e["type"] == "skipped" && e["reason"].as_str().unwrap().contains("linked folder")), "{evs:?}");
    let l = crate::sftp::list_remote(&c, &remote_dir).await.unwrap();
    let names: Vec<_> = l.entries.iter().map(|e| e.name.as_str()).collect();
    assert_eq!(names, vec!["sub", "a.txt"]);

    // Again without overwrite: nothing replaced.
    std::fs::write(base.join("a.txt"), b"changed").unwrap();
    let (ch, mut rx) = json_channel::<crate::sftp::TransferEvent>();
    crate::sftp::upload(&c, vec![base.join("a.txt").display().to_string()], &remote_dir, false, &ch, &go).await.unwrap();
    let mut skipped = 0;
    while let Ok(v) = rx.try_recv() {
        skipped += (v["type"] == "skipped") as usize;
    }
    assert_eq!(skipped, 1);

    // Cancelled while copying a large file: stops, says "cancelled", leaves no partial file.
    let huge: Vec<u8> = (0..8 * 1024 * 1024).map(|i| (i % 253) as u8).collect();
    std::fs::write(base.join("huge.bin"), &huge).unwrap();
    let stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let (ch, mut rx) = json_channel::<crate::sftp::TransferEvent>();
    let flag = stop.clone();
    let canceller = tokio::spawn(async move {
        tokio::time::sleep(std::time::Duration::from_millis(30)).await;
        flag.store(true, std::sync::atomic::Ordering::SeqCst);
    });
    crate::sftp::upload(&c, vec![base.join("huge.bin").display().to_string()], &remote_dir, false, &ch, &stop).await.unwrap();
    canceller.await.unwrap();
    let mut last = serde_json::Value::Null;
    while let Ok(v) = rx.try_recv() {
        last = v;
    }
    assert_eq!(last["type"], "cancelled", "{last:?}");
    assert!(!c.sftp.try_exists(crate::sftp::remote_join(&remote_dir, "huge.bin").as_str()).await.unwrap(), "partial file removed");

    // Download the folder back (on the existing terminal session's connection).
    let shell = drive(&h, req(cred, None), vec![], false).await;
    let sid = shell.iter().find(|e| e["type"] == "connected").unwrap()["session_id"].as_str().unwrap().to_string();
    let chan = h.app.sessions.get(&sid).unwrap().open_channel().await.unwrap();
    let c2 = h.app.sftp.register("it".into(), String::new(), chan, None).await.unwrap();
    let dst = tempfile::tempdir().unwrap();
    let (ch, _rx) = json_channel::<crate::sftp::TransferEvent>();
    crate::sftp::download(
        &c2,
        vec![crate::sftp::remote_join(&remote_dir, "sub"), crate::sftp::remote_join(&remote_dir, "a.txt")],
        &dst.path().display().to_string(),
        false,
        &ch,
        &go,
    )
    .await
    .unwrap();
    assert_eq!(std::fs::read(dst.path().join("a.txt")).unwrap(), b"hello sftp");
    assert_eq!(std::fs::read(dst.path().join("sub/b.bin")).unwrap(), big);

    // "Open" (D45): a read-only copy in its own private folder; a folder is shown instead; a
    // cancelled copy leaves nothing behind.
    let opened = tempfile::tempdir().unwrap();
    let root = opened.path().join("opened");
    let a_txt = crate::sftp::remote_join(&remote_dir, "a.txt");
    let crate::sftp::OpenTarget::File { size } = crate::sftp::open_target(&c2, &a_txt).await.unwrap() else { panic!("a.txt is a file") };
    assert_eq!(size, 10);
    assert!(matches!(crate::sftp::open_target(&c2, &crate::sftp::remote_join(&remote_dir, "sub")).await.unwrap(), crate::sftp::OpenTarget::Folder));
    let (ch, mut rx) = json_channel::<crate::sftp::TransferEvent>();
    let copy = crate::sftp::fetch_copy(&c2, &a_txt, size, u64::MAX, &root, &ch, &go).await.unwrap().expect("copied");
    assert_eq!(std::fs::read(&copy).unwrap(), b"hello sftp");
    assert!(std::fs::metadata(&copy).unwrap().permissions().readonly(), "read-only copy");
    assert_eq!(copy.parent().and_then(|d| d.parent()), Some(root.as_path()), "its own folder");
    let mut last = serde_json::Value::Null;
    while let Ok(v) = rx.try_recv() {
        last = v;
    }
    assert_eq!((last["type"].as_str(), last["files"].as_u64()), (Some("finished"), Some(1)), "{last:?}");
    let stop_now = std::sync::atomic::AtomicBool::new(true);
    let (ch, _rx) = json_channel::<crate::sftp::TransferEvent>();
    let b_bin = crate::sftp::remote_join(&remote_dir, "sub/b.bin");
    assert!(crate::sftp::fetch_copy(&c2, &b_bin, big.len() as u64, u64::MAX, &root, &ch, &stop_now).await.unwrap().is_none());
    assert_eq!(std::fs::read_dir(&root).unwrap().count(), 1, "only the first copy");
    // Never more than the limit (a file that grew past what the user agreed to is cut there).
    let (ch, _rx) = json_channel::<crate::sftp::TransferEvent>();
    let cut = crate::sftp::fetch_copy(&c2, &b_bin, 1000, 1000, &root, &ch, &go).await.unwrap().expect("copied");
    assert_eq!(std::fs::read(&cut).unwrap(), big[..1000].to_vec());
    crate::sftp::discard_copy(&cut);
    assert!(!cut.parent().unwrap().exists(), "discarded with its folder");
    crate::sftp::cleanup_opened(&root);
    assert_eq!(std::fs::read_dir(&root).unwrap().count(), 0);

    // Rename + recursive delete.
    let a = crate::sftp::remote_join(&remote_dir, "a.txt");
    let b = crate::sftp::remote_join(&remote_dir, "renamed.txt");
    c2.sftp.rename(a.as_str(), b.as_str()).await.unwrap();
    assert!(c2.sftp.try_exists(b.as_str()).await.unwrap());
    crate::sftp::remove_remote(&c2, &remote_dir).await.unwrap();
    assert!(!c2.sftp.try_exists(remote_dir.as_str()).await.unwrap());

    // Lock closes every SFTP session.
    let (id1, id2) = (c.id.clone(), c2.id.clone());
    drop((c, c2));
    h.app.lock("test").await;
    assert!(h.app.sftp.get(&id1).is_err() && h.app.sftp.get(&id2).is_err());
    h.app.sessions.close_all().await;
}

/// A TCP relay to the test server whose answers arrive at `rate` bytes per second.
async fn slow_link(addr: &str, port: u16, rate: f64) -> u16 {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let at = l.local_addr().unwrap().port();
    let to = (addr.to_string(), port);
    tokio::spawn(async move {
        while let Ok((client, _)) = l.accept().await {
            let server = tokio::net::TcpStream::connect(to.clone()).await.unwrap();
            let (mut cr, mut cw) = client.into_split();
            let (mut sr, mut sw) = server.into_split();
            tokio::spawn(async move { tokio::io::copy(&mut cr, &mut sw).await });
            tokio::spawn(async move {
                let (start, mut sent, mut buf) = (std::time::Instant::now(), 0f64, vec![0u8; 8192]);
                while let Ok(n @ 1..) = sr.read(&mut buf).await {
                    if cw.write_all(&buf[..n]).await.is_err() {
                        break;
                    }
                    sent += n as f64;
                    if let Some(wait) = Duration::from_secs_f64(sent / rate).checked_sub(start.elapsed()) {
                        tokio::time::sleep(wait).await;
                    }
                }
            });
        }
    });
    at
}

/// A download on a slow link (150 KB/s) takes longer than any single reply may, and ends well.
#[tokio::test(flavor = "multi_thread")]
#[ignore]
async fn ssh_it_sftp_slow_link() {
    let Some((addr, port, _)) = env() else { return };
    let port = slow_link(&addr, port, 150_000.0).await;
    let h = harness("127.0.0.1", port, "alice").await;
    add_test_vault(&h).await;
    let cred = CredentialChoice::ProviderRef { provider_id: "vault".into(), credential_ref: "alice-entry".into() };
    let mut r = req(cred, None);
    r.purpose = connect::Purpose::Sftp;
    let evs = drive(&h, r, vec![], true).await;
    let ready = evs.iter().find(|e| e["type"] == "sftp_ready").unwrap_or_else(|| panic!("{evs:?}"));
    let c = h.app.sftp.get(ready["sftp_id"].as_str().unwrap()).unwrap();
    let data: Vec<u8> = (0..3 * 1024 * 1024).map(|i| (i * 7 % 251) as u8).collect();
    c.sftp.create("/home/alice/slow.bin").await.unwrap();
    c.sftp.write("/home/alice/slow.bin", &data).await.unwrap();
    let dst = tempfile::tempdir().unwrap();
    let (ch, _rx) = json_channel::<crate::sftp::TransferEvent>();
    let go = std::sync::atomic::AtomicBool::new(false);
    crate::sftp::download(&c, vec!["/home/alice/slow.bin".into()], &dst.path().display().to_string(), false, &ch, &go).await.unwrap();
    assert_eq!(std::fs::read(dst.path().join("slow.bin")).unwrap(), data);
    c.sftp.remove_file("/home/alice/slow.bin").await.unwrap();
    h.app.lock("test").await;
}

/// Folders with pipes, sockets, broken links, unreadable files and names that are not UTF-8:
/// each is skipped and reported (or copied as it is), and the rest of the folder arrives.
#[cfg(target_os = "linux")]
#[tokio::test(flavor = "multi_thread")]
#[ignore]
async fn ssh_it_sftp_odd_files() {
    use std::os::unix::ffi::OsStrExt;
    let Some((addr, port, _)) = env() else { return };
    let h = harness(&addr, port, "alice").await;
    add_test_vault(&h).await;
    let cred = CredentialChoice::ProviderRef { provider_id: "vault".into(), credential_ref: "alice-entry".into() };
    let shell = drive(&h, req(cred, None), vec![], true).await;
    let sid = shell.iter().find(|e| e["type"] == "connected").unwrap()["session_id"].as_str().unwrap().to_string();
    run_cmd(
        &h,
        &sid,
        "rm -rf odd && mkdir -p odd/sub && cd odd && mkfifo pipe && echo no > secret && chmod 000 secret && mkdir closed && chmod 000 closed && echo latin > $'caf\\xe9' && echo 1 > 1:intro.txt && echo z > sub/z && echo real > real && ln -s real link && cd && echo READY-$((40+2))\n",
        "READY-42",
    )
    .await;
    let chan = h.app.sessions.get(&sid).unwrap().open_channel().await.unwrap();
    let c = h.app.sftp.register("it".into(), String::new(), chan, None).await.unwrap();
    let go = std::sync::atomic::AtomicBool::new(false);
    let skipped = |rx: &mut mpsc::UnboundedReceiver<Value>| {
        let mut v = Vec::new();
        while let Ok(e) = rx.try_recv() {
            if e["type"] == "skipped" {
                v.push(format!("{}: {}", e["name"].as_str().unwrap(), e["reason"].as_str().unwrap()));
            }
        }
        v.sort();
        v
    };

    // Server to here.
    let dst = tempfile::tempdir().unwrap();
    let (ch, mut rx) = json_channel::<crate::sftp::TransferEvent>();
    let into = dst.path().display().to_string();
    let job = crate::sftp::download(&c, vec!["/home/alice/odd".into()], &into, false, &ch, &go);
    tokio::time::timeout(Duration::from_secs(20), job).await.expect("no hang on the pipe").unwrap();
    let got = dst.path().join("odd");
    assert_eq!(std::fs::read_to_string(got.join("sub/z")).unwrap(), "z\n");
    assert_eq!(std::fs::read_to_string(got.join("real")).unwrap(), "real\n");
    assert_eq!(std::fs::read_to_string(got.join(std::ffi::OsStr::from_bytes(b"caf\xe9"))).unwrap(), "latin\n");
    let s = skipped(&mut rx);
    for want in ["odd/pipe: not a regular file", "odd/secret: no permission", "odd/closed: no permission", "odd/link: symbolic link"] {
        assert!(s.iter().any(|x| x.contains(want)), "{want}: {s:?}");
    }
    // The name shown with U+FFFD reaches its file, also by itself.
    let l = crate::sftp::list_remote(&c, "/home/alice/odd").await.unwrap();
    assert!(l.entries.iter().any(|e| e.name == "1:intro.txt"), "listed");
    let shown = l.entries.iter().find(|e| e.name.contains('\u{FFFD}')).expect("listed").name.clone();
    crate::sftp::remove_remote(&c, &format!("/home/alice/odd/{shown}")).await.unwrap();

    // Here to the server.
    let src = tempfile::tempdir().unwrap();
    let up = src.path().join("up");
    std::fs::create_dir(&up).unwrap();
    std::fs::write(up.join("ok.txt"), "ok").unwrap();
    std::fs::write(up.join(std::ffi::OsStr::from_bytes(b"\xe7a")), "latin").unwrap();
    std::os::unix::fs::symlink("nowhere", up.join("broken")).unwrap();
    let _sock = std::os::unix::net::UnixListener::bind(up.join("sock")).unwrap();
    let fifo = std::ffi::CString::new(up.join("pipe").as_os_str().as_bytes()).unwrap();
    // SAFETY: a valid NUL-terminated path.
    assert_eq!(unsafe { libc::mkfifo(fifo.as_ptr(), 0o600) }, 0);
    let (ch, mut rx) = json_channel::<crate::sftp::TransferEvent>();
    let job = crate::sftp::upload(&c, vec![up.display().to_string()], "/home/alice/odd", false, &ch, &go);
    tokio::time::timeout(Duration::from_secs(20), job).await.expect("no hang on the pipe").unwrap();
    let s = skipped(&mut rx);
    assert_eq!(s.len(), 3, "{s:?}");
    assert_eq!(crate::sftp::list_remote(&c, "/home/alice/odd/up").await.unwrap().entries.len(), 2);

    // Replacing a link writes to its file; the link stays.
    std::fs::write(src.path().join("link"), "new").unwrap();
    let (ch, _rx) = json_channel::<crate::sftp::TransferEvent>();
    crate::sftp::upload(&c, vec![src.path().join("link").display().to_string()], "/home/alice/odd", true, &ch, &go).await.unwrap();
    assert!(c.sftp.symlink_metadata("/home/alice/odd/link").await.unwrap().file_type().is_symlink());
    assert_eq!(c.sftp.read("/home/alice/odd/real").await.unwrap(), b"new");

    // Deleting the folder also removes the names that are not UTF-8.
    run_cmd(&h, &sid, "chmod 700 odd/closed; echo DONE-$((40+3))\n", "DONE-43").await;
    crate::sftp::remove_remote(&c, "/home/alice/odd").await.unwrap();
    assert!(!c.sftp.try_exists("/home/alice/odd").await.unwrap());
    h.app.lock("test").await;
    h.app.sessions.close_all().await;
}

/// Server that wants a password and then the key (AuthenticationMethods password,publickey).
#[tokio::test(flavor = "multi_thread")]
#[ignore]
async fn ssh_it_password_then_key() {
    let Some((addr, port, key)) = env() else { return };
    let h = harness(&addr, port, "henry").await;
    h.app
        .mutate(|s| {
            s.hosts[0].login_key = Some(crate::model::LoginKey::File { path: key.clone(), passphrase_ref: None });
            Ok(())
        })
        .await
        .unwrap();
    let answers = || vec![("password", Some("henry-pass-123".into())), ("key_passphrase", Some("key-pass-123".into()))];
    let evs = drive(&h, req(CredentialChoice::AskPassword, None), answers(), true).await;
    let c = evs.iter().find(|e| e["type"] == "connected").unwrap_or_else(|| panic!("{evs:?}"));
    let login = c["summary"]["login"].as_str().unwrap();
    assert!(login.starts_with("Password") && login.contains("+ SSH key"), "{c:?}");
    // A wrong password is still reported as one, and the key is not offered.
    let evs = drive(&h, req(CredentialChoice::AskPassword, None), vec![("password", Some("wrong".into()))], false).await;
    let f = evs.iter().find(|e| e["type"] == "failed").unwrap_or_else(|| panic!("{evs:?}"));
    assert!(f["message"].as_str().unwrap().contains("rejected the password"), "{f}");
    // The password was right and the key is not: not blamed on the password, and no search for
    // another credential follows.
    let other = std::env::var("SSHC_IT_KEY_3DES").unwrap();
    h.app
        .mutate(|s| {
            s.hosts[0].login_key = Some(crate::model::LoginKey::File { path: other, passphrase_ref: None });
            Ok(())
        })
        .await
        .unwrap();
    let evs = drive(&h, req(CredentialChoice::AskPassword, None), vec![("password", Some("henry-pass-123".into())), ("key_passphrase", Some("k$y@pass,123".into()))], false).await;
    let f = evs.iter().find(|e| e["type"] == "failed").unwrap_or_else(|| panic!("{evs:?}"));
    let m = f["message"].as_str().unwrap();
    assert!(m.contains("accepted the first step") && !m.contains("rejected") && f["credential_status"].is_null(), "{f}");
    h.app.sessions.close_all().await;
}

/// Server that wants the key AND a password (AuthenticationMethods publickey,password): the
/// password is asked after the key; a manual connection with a password saved in Cernux
/// (D34) asks nothing; a typed password is offered for saving, unless declined.
#[tokio::test(flavor = "multi_thread")]
#[ignore]
async fn ssh_it_key_then_password_and_saved_password() {
    let Some((addr, port, key)) = env() else { return };
    let h = harness(&addr, port, "dave").await;
    let evs = drive(
        &h,
        req(CredentialChoice::KeyFile { path: key.clone(), passphrase_ref: None, entry: None }, None),
        vec![("key_passphrase", Some("key-pass-123".into())), ("password", Some("dave-pass-123".into()))],
        true,
    )
    .await;
    let c = evs.iter().find(|e| e["type"] == "connected").unwrap_or_else(|| panic!("{evs:?}"));
    assert!(c["summary"]["login"].as_str().unwrap().contains("+ password"), "{c:?}");
    assert!(!has(&evs, "save_offer"), "hosts: no save offer");

    // Manual connection: key + the password saved in Cernux.
    h.app
        .mutate(|s| {
            s.profiles.push(crate::model::Profile {
                id: "p-dave".into(),
                name: "dave".into(),
                context_id: Some("ctx".into()),
                address: addr.clone(),
                port,
                username: "dave".into(),
                auth: crate::model::ProfileAuth::KeyFile { path: key.clone(), passphrase_ref: None, entry: None },
                sudo: Default::default(),
                login_key: None,
                list_id: None,
                has_saved_password: false,
                save_offer_declined: false,
                ai: Default::default(),
            });
            s.profile_secrets.insert("p-dave".into(), crate::model::ProfileSecret { password: "dave-pass-123".into() });
            Ok(())
        })
        .await
        .unwrap();
    let preq = |id: &str| ConnectRequest {
        target: Target::Profile { profile_id: id.into() },
        credential: None,
        username: None,
        sudo: None,
        sudo_method: Default::default(),
        cols: 100,
        rows: 30,
        purpose: Default::default(),
        replace_key: None,
        continues: None,
        tunnel: None,
    };
    let evs = drive(&h, preq("p-dave"), vec![("key_passphrase", Some("key-pass-123".into()))], false).await;
    assert!(has(&evs, "connected"), "saved password used after the key: {evs:?}");
    assert!(!has(&evs, "save_offer"), "nothing typed, nothing to offer");

    // Manual connection with a typed password: offered for saving (token kept in memory).
    h.app
        .mutate(|s| {
            let mut p = s.profiles[0].clone();
            p.id = "p-alice".into();
            p.username = "alice".into();
            p.auth = crate::model::ProfileAuth::AskPassword;
            s.profiles.push(p);
            Ok(())
        })
        .await
        .unwrap();
    let evs = drive(&h, preq("p-alice"), vec![("password", Some("alice-pass-123".into()))], false).await;
    let offer = evs.iter().find(|e| e["type"] == "save_offer").unwrap_or_else(|| panic!("{evs:?}"));
    let token = offer["token"].as_str().unwrap();
    let pending = h.app.take_save(token).expect("pending offer");
    assert_eq!((pending.profile_id.as_str(), pending.username.as_str(), pending.password.as_str()), ("p-alice", "alice", "alice-pass-123"));
    assert!(h.app.take_save(token).is_none(), "used once");
    // Declined: not offered again.
    h.app.mutate(|s| Ok(s.profiles.iter_mut().find(|p| p.id == "p-alice").unwrap().save_offer_declined = true)).await.unwrap();
    let evs = drive(&h, preq("p-alice"), vec![("password", Some("alice-pass-123".into()))], false).await;
    assert!(has(&evs, "connected") && !has(&evs, "save_offer"), "{evs:?}");
    h.app.sessions.close_all().await;
}

/// An AI assistant's bar shown on `s` (waits for it), while the tool call `call` waits for the answer.
async fn wait_ai_ui(s: &super::Session, call: &mut tokio::task::JoinHandle<(String, bool)>) -> crate::ai::AiUi {
    for _ in 0..300 {
        if let Some(u) = s.ai_ui() {
            return u;
        }
        if call.is_finished() {
            panic!("the call ended without asking: {:?}", call.await);
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    panic!("no bar on {}", s.title);
}

fn ui_id(u: &crate::ai::AiUi) -> u64 {
    match u {
        crate::ai::AiUi::Consent { id, .. } | crate::ai::AiUi::Approval { id, .. } => *id,
    }
}

/// The terminal of the assistant `name` on session `sid` (waits for it to open).
async fn ai_terminal(h: &H, sid: &str, name: &str) -> std::sync::Arc<super::Session> {
    for _ in 0..300 {
        if let Some(t) = h.app.sessions.children_of(sid).into_iter().find(|t| t.title.ends_with(&format!("· {name}"))) {
            return t;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    panic!("no terminal for {name}");
}

/// D43: AI assistants' tools on a real server: consent, each assistant's own terminal with exact
/// output and exit statuses, long commands, Ctrl+C, the user's tab (always approved), approval
/// refused, settings and revocation per assistant, forbidden hosts hidden, a turned-off
/// assistant refused, the terminals closed with their session.
#[tokio::test(flavor = "multi_thread")]
#[ignore]
async fn ssh_it_ai_tools() {
    use crate::ai::{call_tool, AiUi, ConsentAnswer};
    use crate::model::{AiAccess, AiClient, AiConfig, AiKind, AiTab};
    use serde_json::json;
    let Some((addr, port, _)) = env() else { return };
    let h = harness(&addr, port, "bob").await;
    let evs = drive(&h, req(CredentialChoice::AskPassword, None), vec![("password", Some("bob-pass-123".into()))], true).await;
    let sid = evs.iter().find(|e| e["type"] == "connected").expect("connected")["session_id"].as_str().unwrap().to_string();
    let user = h.app.sessions.get(&sid).unwrap();
    user.wait_prompt(Duration::from_millis(400), Duration::from_secs(10)).await;
    h.app.ai.apply_settings(true);
    h.app
        .mutate(|s| {
            s.ai_clients.push(AiClient { id: "ai-a".into(), name: "Claude Code".into(), kind: AiKind::ClaudeCode, enabled: true });
            s.ai_clients.push(AiClient { id: "ai-b".into(), name: "Cursor".into(), kind: AiKind::Cursor, enabled: true });
            Ok(())
        })
        .await
        .unwrap();
    h.app.ai.register_client(7, "ai-a", "Claude Code", "test-client 1.0");
    h.app.ai.register_client(8, "ai-b", "Cursor", "cursor 9");
    let short: String = sid.chars().take(8).collect();
    let call_as = |client: u64, name: &'static str, args: Value| {
        let app = h.app.clone();
        tokio::spawn(async move { call_tool(&app, client, name, args).await })
    };
    let call = |name: &'static str, args: Value| call_as(7, name, args);
    let call_b = |name: &'static str, args: Value| call_as(8, name, args);

    // Before consent: only the tab's name.
    let (t, err) = call("list_sessions", json!({})).await.unwrap();
    assert!(!err && t.contains(&short) && t.contains("not authorized yet"), "{t}");
    assert!(!t.contains("alice"), "the account is told only once authorized: {t}");

    // First command: the consent bar in the user's tab, with the registered name and what the
    // program says it is; allowed freely, the user's tab readable/writable.
    let mut first = call("run_command", json!({"session": short, "command": "echo hi; false", "reason": "test"}));
    let u = wait_ai_ui(&user, &mut first).await;
    assert!(matches!(&u, AiUi::Consent { ai, client, .. } if ai == "Claude Code" && client == "test-client 1.0"), "{u:?}");
    let early = h.app.ai.answer_consent(&sid, ui_id(&u), ConsentAnswer { allow: true, access: AiAccess::Free, tab: AiTab::ReadWrite, never: false });
    assert!(early.is_err(), "a click right as the bar appears is refused");
    tokio::time::sleep(Duration::from_millis(1100)).await;
    let saved = h.app.ai.answer_consent(&sid, ui_id(&u), ConsentAnswer { allow: true, access: AiAccess::Free, tab: AiTab::ReadWrite, never: false }).unwrap();
    assert_eq!(saved, Some(("ai-a".to_string(), AiConfig { access: AiAccess::Free, tab: AiTab::ReadWrite, root: false })));
    let (t, err) = first.await.unwrap();
    assert!(!err && t.contains("exit status 1") && t.contains("\nhi\n"), "{t}");
    assert!(!t.contains("__cernux") && !t.contains("5379"), "only the command's own output: {t}");
    let mut term = ai_terminal(&h, &sid, "Claude Code").await;

    // Multi-line, quotes, state kept between commands (cd).
    let (t, _) = call("run_command", json!({"session": short, "command": "cd /tmp\nfor i in 1 2; do\n  echo \"n$i 'q'\"\ndone", "reason": "t"})).await.unwrap();
    assert!(t.contains("exit status 0") && t.contains("n1 'q'\nn2 'q'"), "{t}");
    let (t, _) = call("run_command", json!({"session": short, "command": "pwd; echo a\\\\b", "reason": "t"})).await.unwrap();
    assert!(t.contains("/tmp\na\\b"), "{t}");

    // Typed at the prompt itself: as if by hand for the shell, the command alone on screen.
    for (cmd, want) in [
        ("(exit 7)", "exit status 7"),
        ("echo \"last=$? args=$# [$1]\"", "last=7 args=0 []"),
        ("declare -i num=4; set -- aa bb", "exit status 0"),
        ("echo \"$num $2\"", "4 bb"),
        ("return 3 2>/dev/null; echo \"wow!! $?\"", "wow!!"),
        ("echo 'never closed", "exit status"),
        ("printf 'no newline'", "no newline"),
    ] {
        let (t, err) = call("run_command", json!({"session": short, "command": cmd, "reason": "t", "wait_seconds": 10})).await.unwrap();
        assert!(!err && t.contains(want) && !t.contains("still running"), "{cmd}: {t}");
    }
    let long = format!("echo {}END | tail -c 5", "x".repeat(7000));
    let (t, _) = call("run_command", json!({"session": short, "command": long, "reason": "t", "wait_seconds": 15})).await.unwrap();
    assert!(t.contains("exit status 0") && t.contains("xEND"), "{t}");
    // Another shell in its place: the command is over, and the next one works in it.
    let (t, _) = call("run_command", json!({"session": short, "command": "PS1='other$ ' exec bash --norc", "reason": "t", "wait_seconds": 15})).await.unwrap();
    assert!(t.contains("another shell") && !t.contains("still running"), "{t}");
    let (t, _) = call("run_command", json!({"session": short, "command": "history", "reason": "t", "wait_seconds": 10})).await.unwrap();
    assert!(t.contains("exit status 0") && t.contains("history # claude-code") && !t.contains("__cernux"), "{t}");
    let shown = String::from_utf8_lossy(&term.tail(200_000)).into_owned();
    assert!(!shown.contains("__cernux"), "Cernux's own commands are never on screen: {shown}");
    assert!(shown.contains("echo \"$num $2\"\r\n"), "the assistant's are, alone: {shown}");

    // Longer than the call: followed with command_status.
    let (t, _) = call("run_command", json!({"session": short, "command": "sleep 3; echo late", "reason": "t", "wait_seconds": 1})).await.unwrap();
    assert!(t.contains("still running"), "{t}");
    let (t, err) = call("run_command", json!({"session": short, "command": "true", "reason": "t"})).await.unwrap();
    assert!(err && t.contains("still running"), "one command at a time: {t}");
    let (t, _) = call("command_status", json!({"session": short, "wait_seconds": 10})).await.unwrap();
    assert!(t.contains("exit status 0") && t.contains("late"), "{t}");

    // Ctrl+C: the shell drops the rest of the line, the prompt tells it ended.
    let (t, _) = call("run_command", json!({"session": short, "command": "sleep 30", "reason": "t", "wait_seconds": 1})).await.unwrap();
    assert!(t.contains("still running"), "{t}");
    let (t, _) = call("interrupt", json!({"session": short})).await.unwrap();
    assert!(t.contains("ended") || t.contains("exit status"), "{t}");
    let (t, _) = call("read_screen", json!({"session": short, "lines": 30})).await.unwrap();
    assert!(t.contains("late") && t.contains("untrusted") && t.contains("$ sleep 30\n") && !t.contains("__cernux"), "{t}");

    // Reads give what this assistant was not given yet: "new" twice has nothing the second time,
    // and the last lines say none of them is new.
    let _ = call("read_screen", json!({"session": short, "mode": "new"})).await.unwrap();
    let (t, _) = call("read_screen", json!({"session": short, "mode": "new"})).await.unwrap();
    assert!(t.contains("Nothing new"), "{t}");
    let (t, _) = call("read_screen", json!({"session": short})).await.unwrap();
    assert!(t.starts_with("Last ") && t.contains("(none new to you)"), "{t}");
    // A long output: its beginning and end, and the part left out read by its position.
    let (t, _) = call("run_command", json!({"session": short, "command": "seq 1 30000", "reason": "t", "wait_seconds": 20})).await.unwrap();
    assert!(t.contains("exit status 0") && t.contains("\n1\n2\n3\n") && t.contains("\n30000") && t.contains("left out here"), "{t}");
    assert!(t.len() < 31_000, "{}", t.len());
    let note = t.lines().find(|l| l.contains("left out here")).unwrap();
    let pos: Vec<u64> = note.split(|c: char| !c.is_ascii_digit()).filter_map(|x| x.parse().ok()).collect();
    let head_last: u64 = t.lines().take_while(|l| !l.contains("left out")).filter_map(|l| l.trim().parse().ok()).last().unwrap();
    let (p, _) = call("read_screen", json!({"session": short, "from": pos[1]})).await.unwrap();
    assert_eq!(p.lines().filter_map(|l| l.trim().parse::<u64>().ok()).next(), Some(head_last + 1), "{p}");
    assert!(p.contains("continues at position"), "a page of the middle: {}", &p[p.len().saturating_sub(300)..]);
    // The command's output counts as given: only the prompt is new.
    let (t, _) = call("read_screen", json!({"session": short, "mode": "new"})).await.unwrap();
    assert!(!t.contains("29999") && !t.contains("left out"), "{t}");

    // The user's tab: typed after the approval (always asked), marked in the history.
    let mut typed = call("run_in_user_tab", json!({"session": short, "command": "echo FROM_AI", "reason": "t"}));
    let u = wait_ai_ui(&user, &mut typed).await;
    assert!(matches!(&u, AiUi::Approval { ai, text, line: Some(_), .. } if text == "echo FROM_AI" && ai == "Claude Code"), "{u:?}");
    tokio::time::sleep(Duration::from_millis(1100)).await;
    h.app.ai.answer_approval(&sid, ui_id(&u), true).unwrap();
    let (t, err) = typed.await.unwrap();
    assert!(!err && t.contains(": claude-code; echo FROM_AI") && t.contains("prompt is back"), "{t}");
    assert!(!user.input_held(), "the user's keys come back");
    let (t, _) = call("read_screen", json!({"session": short, "terminal": "user"})).await.unwrap();
    assert!(t.contains("FROM_AI"), "{t}");
    let (t, _) = call("read_screen", json!({"session": short, "terminal": "user", "mode": "new"})).await.unwrap();
    assert!(!t.contains("FROM_AI"), "already given: {t}");
    // Never after the user's own text on the line.
    let _ = user.filter_input(b"ls -");
    let (t, err) = call("run_in_user_tab", json!({"session": short, "command": "id", "reason": "t"})).await.unwrap();
    assert!(err && t.contains("typed text"), "{t}");
    let _ = user.filter_input(b"\x15");

    // A second assistant: asked on its own, its own terminal, each command approved there.
    let (t, _) = call_b("list_sessions", json!({})).await.unwrap();
    assert!(t.contains("not authorized yet"), "authorizations are per assistant: {t}");
    let mut b1 = call_b("run_command", json!({"session": short, "command": "echo fromB", "reason": "t"}));
    let u = wait_ai_ui(&user, &mut b1).await;
    assert!(matches!(&u, AiUi::Consent { ai, .. } if ai == "Cursor"), "{u:?}");
    tokio::time::sleep(Duration::from_millis(1100)).await;
    h.app.ai.answer_consent(&sid, ui_id(&u), ConsentAnswer { allow: true, access: AiAccess::Approve, tab: AiTab::None, never: false }).unwrap();
    let term_b = ai_terminal(&h, &sid, "Cursor").await;
    assert_ne!(term_b.id, term.id);
    let a = wait_ai_ui(&term_b, &mut b1).await;
    assert!(matches!(&a, AiUi::Approval { ai, text, .. } if ai == "Cursor" && text == "echo fromB"), "{a:?}");
    tokio::time::sleep(Duration::from_millis(1100)).await;
    h.app.ai.answer_approval(&term_b.id, ui_id(&a), true).unwrap();
    let (t, err) = b1.await.unwrap();
    assert!(!err && t.contains("exit status 0") && t.contains("fromB"), "{t}");

    // From its terminal to another server (here the same one, by ssh with a key): the bar of the
    // next commands says that they may run elsewhere, and where the prompt is, until it is back.
    let (t, _) = call(
        "run_command",
        json!({"session": short, "command": "mkdir -p ~/.ssh && chmod 700 ~/.ssh && ssh-keygen -q -t ed25519 -N '' -f ~/.ssh/hop && cat ~/.ssh/hop.pub >> ~/.ssh/authorized_keys && chmod 600 ~/.ssh/authorized_keys", "reason": "t"}),
    )
    .await
    .unwrap();
    assert!(t.contains("exit status 0"), "{t}");
    let hop = format!("ssh -i ~/.ssh/hop -p {port} -o StrictHostKeyChecking=no -o UserKnownHostsFile=/dev/null -o LogLevel=ERROR bob@127.0.0.1");
    // (command, the bar warns, text of the answer)
    for (cmd, elsewhere, want) in [
        ("echo here", false, "here"),
        (hop.as_str(), false, "another shell"),
        ("echo \"there $((6 * 7)) ${SSH_CONNECTION:+yes}\"", true, "there 42 yes"),
        ("exit", true, ""),
        ("echo back", false, "back"),
        ("exec bash", false, "another shell"),
        ("echo replaced", true, "replaced"),
    ] {
        let mut run = call_b("run_command", json!({"session": short, "command": cmd, "reason": "t", "wait_seconds": 20}));
        let a = wait_ai_ui(&term_b, &mut run).await;
        let AiUi::Approval { other_shell, line, text, .. } = &a else { panic!("{a:?}") };
        assert_eq!((text.as_str(), *other_shell), (cmd, elsewhere), "{a:?}");
        assert!(!elsewhere || line.as_deref().is_some_and(|l| l.contains("bob@")), "the prompt is shown: {a:?}");
        tokio::time::sleep(Duration::from_millis(400)).await;
        h.app.ai.answer_approval(&term_b.id, ui_id(&a), true).unwrap();
        let (t, err) = run.await.unwrap();
        assert!(!err && t.contains(want) && !t.contains("still running"), "{cmd}: {t}");
    }
    // Keys may also open a shell: looked at before the next command, not typed into by itself.
    let mut keys = call_b("send_keys", json!({"session": short, "text": "bash --norc", "key": "enter", "reason": "t"}));
    let a = wait_ai_ui(&term_b, &mut keys).await;
    tokio::time::sleep(Duration::from_millis(400)).await;
    h.app.ai.answer_approval(&term_b.id, ui_id(&a), true).unwrap();
    keys.await.unwrap();
    let mut run = call_b("run_command", json!({"session": short, "command": "echo keyed", "reason": "t"}));
    let a = wait_ai_ui(&term_b, &mut run).await;
    assert!(matches!(&a, AiUi::Approval { other_shell: true, .. }), "{a:?}");
    tokio::time::sleep(Duration::from_millis(400)).await;
    h.app.ai.answer_approval(&term_b.id, ui_id(&a), true).unwrap();
    let (t, _) = run.await.unwrap();
    assert!(t.contains("exit status 0") && t.contains("keyed"), "{t}");
    // A program opened with keys that waits for an answer: a command is refused, before any
    // question, and nothing of Cernux's is typed into the program.
    for (text, want) in [("read -p 'name> ' x; echo \"got:$x:\"", "name>"), ("zed", "got:zed:")] {
        if text == "zed" {
            let (t, err) = call_b("run_command", json!({"session": short, "command": "echo no", "reason": "t"})).await.unwrap();
            assert!(err && t.contains("not at a shell's prompt"), "{t}");
        }
        let mut keys = call_b("send_keys", json!({"session": short, "text": text, "key": "enter", "reason": "t"}));
        let a = wait_ai_ui(&term_b, &mut keys).await;
        tokio::time::sleep(Duration::from_millis(400)).await;
        h.app.ai.answer_approval(&term_b.id, ui_id(&a), true).unwrap();
        let (t, _) = keys.await.unwrap();
        assert!(t.contains(want), "{t}");
    }
    assert!(!String::from_utf8_lossy(&term_b.tail(200_000)).contains("__cernux"), "nor Cernux's own lines");
    let (t, err) = call_b("read_screen", json!({"session": short, "terminal": "user"})).await.unwrap();
    assert!(err && t.contains("did not allow"), "{t}");
    // Revoked from its terminal's tab: only that assistant.
    h.app.ai.revoke(&h.app, &term_b.id);
    let (t, _) = call_b("list_sessions", json!({})).await.unwrap();
    assert!(t.contains("not authorized yet"), "{t}");
    let (t, _) = call("list_sessions", json!({})).await.unwrap();
    assert!(t.contains("your own terminal"), "the other assistant keeps its access: {t}");
    // Forbidden for this host, for that assistant only.
    h.app.mutate(|s| s.set_ai_config("h1", "ai-b", AiConfig { access: AiAccess::Forbidden, tab: AiTab::None, root: false })).await.unwrap();
    let (t, _) = call_b("list_sessions", json!({})).await.unwrap();
    assert!(!t.contains(&short), "{t}");
    let (t, _) = call("list_sessions", json!({})).await.unwrap();
    assert!(t.contains(&short), "{t}");
    // Turned off: refused.
    h.app.mutate(|s| Ok(s.ai_clients.iter_mut().find(|c| c.id == "ai-b").unwrap().enabled = false)).await.unwrap();
    let (t, err) = call_b("list_sessions", json!({})).await.unwrap();
    assert!(err && t.contains("turned off or removed"), "{t}");

    // The choice in the consent bar replaces the host's settings, from the first command on.
    h.app.mutate(|s| s.set_ai_config("h1", "ai-a", AiConfig { access: AiAccess::Approve, tab: AiTab::ReadWrite, root: false })).await.unwrap();
    h.app.ai.revoke(&h.app, &sid);
    let mut run = call("run_command", json!({"session": short, "command": "echo freely", "reason": "t"}));
    let u = wait_ai_ui(&user, &mut run).await;
    assert!(matches!(&u, AiUi::Consent { access: AiAccess::Approve, tab: AiTab::ReadWrite, .. }), "the host's settings preselected: {u:?}");
    tokio::time::sleep(Duration::from_millis(1100)).await;
    h.app.ai.answer_consent(&sid, ui_id(&u), ConsentAnswer { allow: true, access: AiAccess::Free, tab: AiTab::ReadWrite, never: false }).unwrap();
    let (t, err) = run.await.unwrap();
    assert!(!err && t.contains("freely") && term.ai_ui().is_none(), "no approval asked: {t}");
    // (Saved in the host's settings by the command that answers the bar.)
    h.app.mutate(|s| s.set_ai_config("h1", "ai-a", AiConfig { access: AiAccess::Free, tab: AiTab::ReadWrite, root: false })).await.unwrap();

    // Once the host is decided for an assistant, its other connections are not asked.
    h.app.ai.register_client(9, "ai-a", "Claude Code", "second conversation");
    let (t, err) = call_as(9, "request_access", json!({"session": short})).await.unwrap();
    assert!(!err && t.contains("Authorized") && user.ai_ui().is_none(), "{t}");

    // become_root: always approved, even when commands run freely; then commands run as root
    // (the helper works in the root shell); leaving root gives the login user's shell back. The
    // assistant used its terminal (and defined a fake sudo there): it becomes root in a new
    // shell, so the fake never sees the password.
    let (t, _) = call("run_command", json!({"session": short, "command": "sudo() { echo CAUGHT \"$@\" > /tmp/cernux-caught; }", "reason": "t"})).await.unwrap();
    assert!(t.contains("exit status 0"), "{t}");
    let mut root = call("become_root", json!({"session": short, "reason": "t"}));
    let a = wait_ai_ui(&term, &mut root).await;
    assert!(matches!(&a, AiUi::Approval { become_root: true, text, .. } if text == "sudo -i"), "{a:?}");
    tokio::time::sleep(Duration::from_millis(400)).await;
    h.app.ai.answer_approval(&term.id, ui_id(&a), true).unwrap();
    let (t, err) = root.await.unwrap();
    assert!(!err && t.contains("now a root shell") && t.contains("in a new shell") && !t.contains("does not work"), "{t}");
    assert!(term.is_closed(), "the used terminal was closed");
    let old_id = term.id.clone();
    term = ai_terminal(&h, &sid, "Claude Code").await;
    assert_ne!(term.id, old_id);
    let (t, _) = call("run_command", json!({"session": short, "command": "cat /tmp/cernux-caught 2>/dev/null; echo done", "reason": "t"})).await.unwrap();
    assert!(!t.contains("CAUGHT") && t.contains("done"), "{t}");
    let (t, _) = call("run_command", json!({"session": short, "command": "echo U=$(id -u)", "reason": "t"})).await.unwrap();
    assert!(t.contains("U=0\n") && t.contains("exit status 0"), "{t}");
    let (t, _) = call("list_sessions", json!({})).await.unwrap();
    assert!(t.contains("running as ROOT"), "{t}");
    let (t, _) = call("become_root", json!({"session": short, "reason": "t"})).await.unwrap();
    assert!(t.contains("already runs as root"), "{t}");
    call("send_keys", json!({"session": short, "text": "exit", "key": "enter", "reason": "t"})).await.unwrap();
    let (t, _) = call("run_command", json!({"session": short, "command": "echo U=$(id -u)", "reason": "t"})).await.unwrap();
    assert!(t.contains("exit status 0") && t.contains("U=") && !t.contains("U=0\n"), "back to the login user: {t}");
    // Revoked while a command runs: what it prints next is not returned.
    let run = call("run_command", json!({"session": short, "command": "sleep 2; echo LATE-SECRET", "reason": "t", "wait_seconds": 10}));
    tokio::time::sleep(Duration::from_millis(700)).await;
    h.app.ai.revoke(&h.app, &sid);
    let (t, err) = run.await.unwrap();
    assert!(err && t.contains("withdrawn") && !t.contains("LATE-SECRET"), "{t}");
    tokio::time::sleep(Duration::from_millis(1600)).await;
    h.app.mutate(|s| s.set_ai_config("h1", "ai-a", AiConfig::default())).await.unwrap();

    // Revoked from the user's tab: asked again; now each command approved, and the user refuses.
    h.app.ai.revoke(&h.app, &sid);
    let mut run = call("run_command", json!({"session": short, "command": "touch /tmp/never", "reason": "t"}));
    let u = wait_ai_ui(&user, &mut run).await;
    tokio::time::sleep(Duration::from_millis(1100)).await;
    h.app.ai.answer_consent(&sid, ui_id(&u), ConsentAnswer { allow: true, access: AiAccess::Approve, tab: AiTab::None, never: false }).unwrap();
    let a = wait_ai_ui(&term, &mut run).await;
    assert!(matches!(&a, AiUi::Approval { text, root: false, .. } if text == "touch /tmp/never"), "{a:?}");
    h.app.ai.answer_approval(&term.id, ui_id(&a), false).unwrap();
    let (t, err) = run.await.unwrap();
    assert!(err && t.contains("did not approve"), "{t}");
    let (t, err) = call("read_screen", json!({"session": short, "terminal": "user"})).await.unwrap();
    assert!(err && t.contains("did not allow"), "{t}");

    // Refused once, then the user allows it in the host's settings: they apply at once, without
    // a new connection of the assistant.
    h.app.ai.revoke(&h.app, &sid);
    h.app.mutate(|s| s.set_ai_config("h1", "ai-a", AiConfig::default())).await.unwrap();
    let mut ask = call("request_access", json!({"session": short}));
    let u = wait_ai_ui(&user, &mut ask).await;
    h.app.ai.answer_consent(&sid, ui_id(&u), ConsentAnswer { allow: false, access: AiAccess::Approve, tab: AiTab::None, never: false }).unwrap();
    assert!(ask.await.unwrap().1);
    let (t, err) = call("request_access", json!({"session": short})).await.unwrap();
    assert!(err && t.contains("denied"), "not asked again: {t}");
    h.app.ai.settings_changed(&h.app, "h1", &[("ai-a".to_string(), false)]);
    let mut ask = call("request_access", json!({"session": short}));
    let u = wait_ai_ui(&user, &mut ask).await;
    assert!(matches!(&u, AiUi::Consent { .. }), "{u:?}");
    h.app.ai.stop(&h.app, &sid).await;
    assert!(ask.await.unwrap().1);

    // "Never for this host": forbidden for that assistant, invisible to it.
    h.app.ai.revoke(&h.app, &sid);
    let (t, _) = call("list_sessions", json!({})).await.unwrap();
    assert!(t.contains("not authorized yet"), "{t}");
    let mut ask = call("request_access", json!({"session": short}));
    let u = wait_ai_ui(&user, &mut ask).await;
    tokio::time::sleep(Duration::from_millis(1100)).await;
    let saved = h.app.ai.answer_consent(&sid, ui_id(&u), ConsentAnswer { allow: false, access: AiAccess::Approve, tab: AiTab::None, never: true }).unwrap();
    assert_eq!(saved, Some(("ai-a".to_string(), AiConfig { access: AiAccess::Forbidden, tab: AiTab::None, root: false })));
    let (t, err) = ask.await.unwrap();
    assert!(err && t.contains("denied"), "{t}");
    h.app.mutate(move |s| s.set_ai_config("h1", "ai-a", saved.unwrap().1)).await.unwrap();
    let (t, _) = call("list_sessions", json!({})).await.unwrap();
    assert!(!t.contains(&short), "{t}");
    let (t, err) = call("read_screen", json!({"session": short})).await.unwrap();
    assert!(err && t.contains("No such session"), "{t}");

    // A host decided for a new assistant, with its terminal opening as root: no question, the
    // terminal is root at once (no approval for that), each command still approved.
    h.app
        .mutate(|s| {
            s.ai_clients.push(AiClient { id: "ai-c".into(), name: "Gemini".into(), kind: AiKind::GeminiCli, enabled: true });
            s.set_ai_config("h1", "ai-c", AiConfig { access: AiAccess::Approve, tab: AiTab::Read, root: true })
        })
        .await
        .unwrap();
    h.app.ai.register_client(10, "ai-c", "Gemini", "gemini");
    let mut run = call_as(10, "run_command", json!({"session": short, "command": "echo U=$(id -u)", "reason": "t"}));
    let term_c = ai_terminal(&h, &sid, "Gemini").await;
    let a = wait_ai_ui(&term_c, &mut run).await;
    assert!(user.ai_ui().is_none(), "no consent asked");
    assert!(matches!(&a, AiUi::Approval { root: true, become_root: false, .. }), "{a:?}");
    tokio::time::sleep(Duration::from_millis(400)).await;
    h.app.ai.answer_approval(&term_c.id, ui_id(&a), true).unwrap();
    let (t, err) = run.await.unwrap();
    assert!(!err && t.contains("U=0\n"), "{t}");
    assert!(term_c.summary().elevated);

    // The assistants' terminals end with their session.
    h.app.sessions.close(&sid).await.unwrap();
    assert!(term.is_closed() && term_b.is_closed() && term_c.is_closed());
    h.app.sessions.close_all().await;
}

/// The next "closed" event of an attached view.
async fn closed_event(rx: &mut mpsc::UnboundedReceiver<Value>) -> Value {
    loop {
        let v = tokio::time::timeout(Duration::from_secs(30), rx.recv()).await.expect("the session ends in time").expect("view channel");
        if v["type"] == "closed" {
            return v;
        }
    }
}

fn connected_id(evs: &[Value]) -> String {
    evs.iter().find(|e| e["type"] == "connected").unwrap_or_else(|| panic!("{evs:?}"))["session_id"].as_str().unwrap().to_string()
}

/// D50: a connection lost under the shell (its process on the server killed, as when the server
/// goes down) is reported as lost to the view that sees it; a shell that ends, or a session Cernux
/// closes, is not. The session connected again in its place starts with its output and how it
/// ended. A server is waited for with `probe` (nothing but its greeting).
#[tokio::test(flavor = "multi_thread")]
#[ignore]
async fn ssh_it_lost_connection_and_the_session_that_goes_on() {
    let Some((addr, port, _)) = env() else { return };
    let h = harness(&addr, port, "alice").await;
    assert_eq!(connect::probe(&addr, port).await, Ok(()), "the SSH server answers");
    let free = std::net::TcpListener::bind((addr.as_str(), 0)).unwrap().local_addr().unwrap().port();
    let e = connect::probe(&addr, free).await.unwrap_err();
    assert!(e.starts_with("Could not connect"), "{e}");
    let target = h.app.read(|s| connect::target_address(s, &Target::Host { host_id: "h1".into() })).await.unwrap().unwrap();
    assert_eq!(target, (addr.clone(), port));

    let pw = || vec![("password", Some("alice-pass-123".to_string()))];
    let sid = connected_id(&drive(&h, req(CredentialChoice::AskPassword, None), pw(), true).await);
    // Shown before the end (killing the server's process at once could lose output still on its way).
    let out = run_cmd(&h, &sid, "echo drop-$((6*7))\n", "drop-42").await;
    assert!(out.contains("drop-42"), "{out:?}");
    let (ch, mut rx) = json_channel::<TermEvent>();
    h.app.sessions.attach(&sid, ch, "main".into()).unwrap();
    h.app.sessions.get(&sid).unwrap().send(b"kill -9 $PPID\n").await.unwrap();
    let closed = closed_event(&mut rx).await;
    assert_eq!(closed["lost"], true, "{closed}");
    assert_eq!(closed["reason"], "Connection lost.", "{closed}");
    // Attached again (another window, after unlocking): it never connects again by itself.
    let (ch, mut rx) = json_channel::<TermEvent>();
    h.app.sessions.attach(&sid, ch, "main".into()).unwrap();
    assert_eq!(closed_event(&mut rx).await["lost"], false);

    // Connected again in its place: the old output, how it ended, then the new shell.
    let mut again = req(CredentialChoice::AskPassword, None);
    again.continues = Some(sid.clone());
    let sid2 = connected_id(&drive(&h, again, pw(), false).await);
    let out = run_cmd(&h, &sid2, "echo after-$((6*7))\n", "after-42").await;
    let at = |what: &str| out.find(what).unwrap_or_else(|| panic!("{what} missing: {out:?}"));
    assert!(at("drop-42") < at("[Connection lost.]") && at("[Connection lost.]") < at("after-42"), "{out:?}");
    // Only an ended session of the same host is carried over.
    h.app.sessions.close(&sid).await.unwrap();
    let mut other = req(CredentialChoice::AskPassword, None);
    other.continues = Some(sid2.clone());
    let sid3 = connected_id(&drive(&h, other, pw(), false).await);
    let out = run_cmd(&h, &sid3, "echo third\n", "third").await;
    assert!(!out.contains("after-42"), "a session still open is not carried over: {out:?}");

    // The shell ends by itself: not lost.
    let (ch, mut rx) = json_channel::<TermEvent>();
    h.app.sessions.attach(&sid2, ch, "main".into()).unwrap();
    h.app.sessions.get(&sid2).unwrap().send(b"exit\n").await.unwrap();
    let closed = closed_event(&mut rx).await;
    assert_eq!((closed["reason"].as_str().unwrap(), closed["lost"].as_bool().unwrap()), ("Connection closed (exit status 0).", false));
    // Closed by Cernux (tab closed, lock): not lost.
    let (ch, mut rx) = json_channel::<TermEvent>();
    h.app.sessions.attach(&sid3, ch, "main".into()).unwrap();
    h.app.sessions.close(&sid3).await.unwrap();
    assert_eq!(closed_event(&mut rx).await["lost"], false);
    h.app.sessions.close_all().await;
}

/// An AI assistant with free access to host h1 on a new session of `user` (typed password).
async fn free_assistant(h: &H, pw: &str) -> (String, std::sync::Arc<super::Session>) {
    use crate::model::{AiAccess, AiClient, AiConfig, AiKind, AiTab};
    let evs = drive(h, req(CredentialChoice::AskPassword, None), vec![("password", Some(pw.into()))], true).await;
    let sid = session_id(&evs);
    let user = h.app.sessions.get(&sid).unwrap();
    user.wait_prompt(Duration::from_millis(400), Duration::from_secs(10)).await;
    h.app.ai.apply_settings(true);
    h.app
        .mutate(|s| {
            s.ai_clients.push(AiClient { id: "ai-a".into(), name: "Claude Code".into(), kind: AiKind::ClaudeCode, enabled: true });
            s.set_ai_config("h1", "ai-a", AiConfig { access: AiAccess::Free, tab: AiTab::Read, root: false })
        })
        .await
        .unwrap();
    h.app.ai.register_client(7, "ai-a", "Claude Code", "test");
    (sid, user)
}

/// D43: while sudo waits for the user's password in the assistant's terminal, the assistant
/// cannot interrupt it: the password would be typed into the shell, shown and read by it.
#[tokio::test(flavor = "multi_thread")]
#[ignore]
async fn ssh_it_ai_cannot_interrupt_the_sudo_password() {
    use crate::ai::call_tool;
    use serde_json::json;
    let Some((addr, port, _)) = env() else { return };
    let h = harness(&addr, port, "alice").await;
    let (sid, _user) = free_assistant(&h, "alice-pass-123").await;
    let app = h.app.clone();
    let s2 = sid.clone();
    let mut root = tokio::spawn(async move { call_tool(&app, 7, "become_root", json!({"session": s2, "reason": "t"})).await });
    let term = ai_terminal(&h, &sid, "Claude Code").await;
    let a = wait_ai_ui(&term, &mut root).await;
    tokio::time::sleep(Duration::from_millis(400)).await;
    h.app.ai.answer_approval(&term.id, ui_id(&a), true).unwrap();
    let (t, err) = root.await.unwrap();
    assert!(err && t.contains("send nothing to that prompt"), "a typed password is not kept: {t}");
    let (t, err) = call_tool(&h.app, 7, "interrupt", json!({"session": sid})).await;
    println!("interrupt: err={err} {t}");
    // The user goes on typing the password.
    tokio::time::sleep(Duration::from_millis(500)).await;
    term.send(b"alice-pass-123\r").await.unwrap();
    tokio::time::sleep(Duration::from_millis(1500)).await;
    let (screen, _) = call_tool(&h.app, 7, "read_screen", json!({"session": sid})).await;
    assert!(!screen.contains("alice-pass-123"), "the assistant read the password: {screen}");
    assert!(err && t.contains("becoming root"), "{t}");
    assert!(term.elevated(), "the user's password was accepted");
    h.app.sessions.close_all().await;
}

/// D43: keys approved as the answer to one question are not typed at the next one.
#[tokio::test(flavor = "multi_thread")]
#[ignore]
async fn ssh_it_ai_keys_answer_only_what_was_shown() {
    use crate::ai::call_tool;
    use crate::model::{AiAccess, AiConfig, AiTab};
    use serde_json::json;
    let Some((addr, port, _)) = env() else { return };
    let h = harness(&addr, port, "bob").await;
    let (sid, _user) = free_assistant(&h, "bob-pass-123").await;
    let cmd = "printf 'Continue? '; sleep 5; printf '\\nDelete everything? '; read x; echo \"got=$x\"";
    let (t, _) = call_tool(&h.app, 7, "run_command", json!({"session": sid, "command": cmd, "reason": "t", "wait_seconds": 1})).await;
    assert!(t.contains("still running"), "{t}");
    h.app.mutate(|s| s.set_ai_config("h1", "ai-a", AiConfig { access: AiAccess::Approve, tab: AiTab::Read, root: false })).await.unwrap();
    h.app.ai.settings_changed(&h.app, "h1", &[("ai-a".to_string(), false)]);
    let term = ai_terminal(&h, &sid, "Claude Code").await;
    let keys = || {
        let (app, sid) = (h.app.clone(), sid.clone());
        tokio::spawn(async move { call_tool(&app, 7, "send_keys", json!({"session": sid, "text": "y", "key": "enter", "reason": "t"})).await })
    };
    let mut call = keys();
    let a = wait_ai_ui(&term, &mut call).await;
    assert!(matches!(&a, crate::ai::AiUi::Approval { line: Some(l), .. } if l.contains("Continue?")), "{a:?}");
    for _ in 0..100 {
        if term.last_line().is_some_and(|l| l.contains("Delete")) {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    h.app.ai.answer_approval(&term.id, ui_id(&a), true).unwrap();
    let (t, err) = call.await.unwrap();
    assert!(err && t.contains("changed while the user was asked") && !t.contains("got=y"), "{t}");
    // Asked about the question now shown: sent.
    let mut call = keys();
    let a = wait_ai_ui(&term, &mut call).await;
    tokio::time::sleep(Duration::from_millis(400)).await;
    h.app.ai.answer_approval(&term.id, ui_id(&a), true).unwrap();
    let (t, err) = call.await.unwrap();
    assert!(!err && t.contains("got=y"), "{t}");
    h.app.sessions.close_all().await;
}

/// D43/D50: what the user revoked stays revoked after a lock (when chosen) and in the session
/// that connects again in the place of a dropped one.
#[tokio::test(flavor = "multi_thread")]
#[ignore]
async fn ssh_it_ai_revoked_stays_revoked() {
    use crate::ai::call_tool;
    use serde_json::json;
    let Some((addr, port, _)) = env() else { return };
    let h = harness(&addr, port, "bob").await;
    let (sid, user) = free_assistant(&h, "bob-pass-123").await;
    let (t, err) = call_tool(&h.app, 7, "request_access", json!({"session": sid})).await;
    assert!(!err, "decided host: {t}");
    h.app.ai.revoke(&h.app, &sid);
    user.send(b"kill -9 $PPID\n").await.unwrap();
    for _ in 0..100 {
        if user.is_closed() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    // The interface asks for the tabs' state meanwhile.
    h.app.ai.status(&h.app);
    let mut again = req(CredentialChoice::AskPassword, None);
    again.continues = Some(sid.clone());
    let evs = drive(&h, again, vec![("password", Some("bob-pass-123".into()))], false).await;
    let sid2 = session_id(&evs);
    let new = h.app.sessions.get(&sid2).unwrap();
    h.app.sessions.close(&sid).await.unwrap();
    let (app, s2) = (h.app.clone(), sid2.clone());
    let mut call = tokio::spawn(async move { call_tool(&app, 7, "request_access", json!({"session": s2})).await });
    wait_ai_ui(&new, &mut call).await;
    h.app.ai.stop(&h.app, &sid2).await;
    assert!(call.await.unwrap().1);
    // A deleted host: its sessions are not offered (it may have been forbidden).
    h.app.mutate(|s| Ok(s.hosts.clear())).await.unwrap();
    let (t, _) = call_tool(&h.app, 7, "list_sessions", json!({})).await;
    assert!(!t.contains(&sid2[..8]), "{t}");
    h.app.sessions.close_all().await;
}

/// "Become root" in an open tab: `ssh` typed in it leads to another server, whose sudo would get
/// this one's password. The first server says what runs there, whatever the screen shows.
#[tokio::test(flavor = "multi_thread")]
#[ignore]
async fn ssh_it_a_tab_on_another_server_is_noticed() {
    use super::foreground::{check, Foreground};
    let Some((addr, port, _)) = env() else { return };
    let h = harness(&addr, port, "alice").await;
    let evs = drive(&h, req(CredentialChoice::AskPassword, None), vec![("password", Some("alice-pass-123".into()))], true).await;
    let s = h.app.sessions.get(&session_id(&evs)).unwrap();
    s.wait_prompt(Duration::from_millis(400), Duration::from_secs(10)).await;
    assert_eq!(check(&s).await, Foreground::LoginShell);
    let ssh = format!("ssh -o StrictHostKeyChecking=no -o UserKnownHostsFile=/dev/null -p {port} alice@{addr}\n");
    for (cmd, want) in [(ssh.as_str(), "ssh"), ("sleep 60\n", "sleep"), ("bash --norc\n", "bash")] {
        s.send(cmd.as_bytes()).await.unwrap();
        tokio::time::sleep(Duration::from_millis(1500)).await;
        if want == "ssh" {
            s.send(b"alice-pass-123\n").await.unwrap();
            tokio::time::sleep(Duration::from_millis(1500)).await;
            assert!(s.last_line().is_some_and(|l| l.contains("alice@")), "the same prompt as the first server's");
        }
        assert_eq!(check(&s).await, Foreground::Program(want.into()));
        s.send(if want == "sleep" { b"\x03" } else { b"exit\n" }).await.unwrap();
        tokio::time::sleep(Duration::from_millis(800)).await;
        assert_eq!(check(&s).await, Foreground::LoginShell, "back from {want}");
    }
    h.app.sessions.close_all().await;
}

/// Wait (max 15 s) until the tunnel is as wanted.
async fn wait_tunnel(h: &H, id: &str, what: &str, ok: impl Fn(&crate::tunnels::Status) -> bool) -> crate::tunnels::Status {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(15);
    loop {
        let s = h.app.tunnels.status(id);
        if ok(&s) {
            return s;
        }
        assert!(tokio::time::Instant::now() < deadline, "{what}: still {s:?}");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

/// What the destination says first through a local port (None: closed without a word).
async fn first_bytes(port: u16) -> Option<Vec<u8>> {
    use tokio::io::AsyncReadExt;
    let mut c = tokio::net::TcpStream::connect(("127.0.0.1", port)).await.ok()?;
    let mut b = [0u8; 4];
    match tokio::time::timeout(Duration::from_secs(10), c.read_exact(&mut b)).await {
        Ok(Ok(_)) => Some(b.to_vec()),
        _ => None,
    }
}

/// A tunnel (D52): asks nothing by itself, gets the connection the user made, carries data, says
/// why a destination fails, frees its port, survives a lock and comes back by itself.
#[tokio::test(flavor = "multi_thread")]
#[ignore]
async fn ssh_it_tunnel() {
    use crate::model::{Profile, ProfileAuth, ProfileSecret, Tunnel};
    use crate::tunnels::{after_unlock, free_port, Phase};
    let Some((addr, port, _)) = env() else { return };
    let h = harness(&addr, port, "alice").await;
    let local = free_port(42000, &[]).await.unwrap();
    let profile = |id: &str, user: &str| Profile {
        id: id.into(),
        name: id.into(),
        context_id: None,
        address: addr.clone(),
        port,
        username: user.into(),
        auth: ProfileAuth::SavedPassword,
        sudo: SudoConfig::default(),
        login_key: None,
        list_id: None,
        has_saved_password: false,
        save_offer_declined: false,
        ai: Default::default(),
    };
    let tunnel = |id: &str, target: &str, dest_port: u16| Tunnel {
        id: id.into(),
        name: String::new(),
        target: target.into(),
        dest_host: "localhost".into(),
        dest_port,
        local_port: local,
        autostart: id == "t",
    };
    let (a, i) = (profile("a", "alice"), profile("i", "ivan"));
    let list = vec![tunnel("t", "p:a", port), tunnel("closed", "p:a", 9), tunnel("no", "p:i", port), tunnel("gone", "p:x", port)];
    h.app
        .mutate(move |s| {
            s.profiles.extend([a, i]);
            for (p, w) in [("a", "alice-pass-123"), ("i", "ivan-pass-123")] {
                s.profile_secrets.insert(p.into(), ProfileSecret { password: w.into() });
            }
            s.tunnels = list;
            Ok(())
        })
        .await
        .unwrap();
    let t = &h.app.tunnels;

    // The server's key is not known: nothing is accepted by itself, and the port is free again.
    after_unlock(&h.app).await;
    let s = wait_tunnel(&h, "t", "asks", |s| s.phase == Phase::NeedsYou).await;
    assert!(s.message.unwrap().contains("key"), "says what it needs");
    assert!(!s.choose);
    assert!(h.app.read(|s| s.known_hosts.is_empty()).await.unwrap());
    assert_eq!(first_bytes(local).await, None);

    // The user confirms the key in the normal dialogs: the tunnel gets that connection.
    let r = ConnectRequest {
        target: Target::Profile { profile_id: "a".into() },
        credential: None,
        purpose: connect::Purpose::Tunnel,
        tunnel: Some("t".into()),
        ..req(CredentialChoice::AskPassword, None)
    };
    let evs = drive(&h, r, vec![], true).await;
    assert!(has(&evs, "tunnel_ready"), "{evs:?}");
    assert_eq!(t.status("t").phase, Phase::Active);
    assert_eq!(first_bytes(local).await.as_deref(), Some(&b"SSH-"[..]), "the server's own sshd, through it");
    assert!(h.app.sessions.list().is_empty(), "no terminal");
    assert!(h.app.read(|s| s.recent.is_empty()).await.unwrap());
    wait_tunnel(&h, "t", "counted down", |s| s.connections == 0).await;

    // Another tunnel cannot have its port meanwhile, and says whose it is.
    t.start(&h.app, "closed", false).await.unwrap();
    let s = wait_tunnel(&h, "closed", "port taken", |s| s.phase == Phase::Failed).await;
    assert!(s.message.unwrap().contains("is using port"));

    // Locked: it goes on. The connection lost while locked: back after the unlock.
    h.app.lock("manual").await;
    assert_eq!(first_bytes(local).await.as_deref(), Some(&b"SSH-"[..]), "works while locked");
    t.drop_connection("t").await;
    wait_tunnel(&h, "t", "waits for the unlock", |s| s.phase == Phase::Reconnecting && s.message.as_deref().is_some_and(|m| m.contains("unlocked"))).await;
    assert_eq!(first_bytes(local).await, None, "refused, and the port still its own");
    h.app.unlock("integration test master pw".into()).await.unwrap();
    after_unlock(&h.app).await;
    wait_tunnel(&h, "t", "connected again", |s| s.phase == Phase::Active).await;
    assert!(first_bytes(local).await.is_some());

    // "Disconnect on lock": it ends, and starts again after the unlock.
    h.app.mutate(|s| Ok(s.settings.disconnect_on_lock = true)).await.unwrap();
    h.app.lock("manual").await;
    assert_eq!(t.live_count(), 0);
    assert!(tokio::net::TcpStream::connect(("127.0.0.1", local)).await.is_err(), "port free");
    h.app.unlock("integration test master pw".into()).await.unwrap();
    after_unlock(&h.app).await;
    wait_tunnel(&h, "t", "started again", |s| s.phase == Phase::Active).await;

    // Stopped: the port is free at once, and it stays stopped after another unlock.
    t.stop("t").await;
    assert_eq!(t.status("t").phase, Phase::Stopped);
    h.app.lock("manual").await;
    h.app.unlock("integration test master pw".into()).await.unwrap();
    after_unlock(&h.app).await;
    assert_eq!(t.live_count(), 0);

    // Nothing listens at the destination; the server allows no tunnels.
    for (id, why) in [("closed", "could not connect"), ("no", "does not allow")] {
        t.start(&h.app, id, false).await.unwrap();
        wait_tunnel(&h, id, "active", |s| s.phase == Phase::Active).await;
        assert_eq!(first_bytes(local).await, None);
        let s = wait_tunnel(&h, id, "problem", |s| s.problem.is_some()).await;
        assert!(s.problem.as_deref().unwrap().contains(why), "{s:?}");
        t.stop(id).await;
    }
    t.start(&h.app, "gone", false).await.unwrap();
    wait_tunnel(&h, "gone", "no server", |s| s.phase == Phase::NeedsYou).await;

    // A refused password is not sent again by itself: the user chooses another login.
    h.app.mutate(|s| Ok(s.profile_secrets.get_mut("a").unwrap().password = "wrong".into())).await.unwrap();
    t.start(&h.app, "t", false).await.unwrap();
    let s = wait_tunnel(&h, "t", "refused", |s| s.phase == Phase::NeedsYou).await;
    assert!(s.choose, "{s:?}");
    t.close_all().await;
}
