//! Password managers that did not answer (D49): their server could not be reached, or their app
//! hangs. Later calls skip them at once instead of waiting again, until they answer: a light
//! check in the background every [`CHECK_EVERY`] while Cernux is unlocked, Retry, signing in,
//! "Check status" in Settings, or any call that gets an answer. Kept in memory only, in the
//! manager's runtime: locking, unlocking or changing the manager's settings starts afresh.
//!
//! A manager that waits for the person (a question on screen, an approval) is never marked:
//! only failures to reach it are.

use std::sync::{Mutex, MutexGuard};
use std::time::{Duration, Instant};

/// How often a manager that did not answer is checked again in the background.
pub const CHECK_EVERY: Duration = Duration::from_secs(5 * 60);

struct Mark {
    since: Instant,
    checked: Instant,
    checking: bool,
}

#[derive(Default)]
pub struct Unanswered(Mutex<Option<Mark>>);

impl Unanswered {
    fn get(&self) -> MutexGuard<'_, Option<Mark>> {
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// It did not answer (again).
    pub fn mark(&self) {
        let now = Instant::now();
        let mut g = self.get();
        match g.as_mut() {
            Some(m) => m.checked = now,
            None => *g = Some(Mark { since: now, checked: now, checking: false }),
        }
    }

    /// It answered, or the user asked to try it again.
    pub fn clear(&self) {
        *self.get() = None;
    }

    pub fn is_marked(&self) -> bool {
        self.get().is_some()
    }

    /// When it first did not answer.
    pub fn since(&self) -> Option<Instant> {
        self.get().as_ref().map(|m| m.since)
    }

    /// Is a background check due? Claims it: one check at a time.
    pub fn claim_check(&self) -> bool {
        match self.get().as_mut() {
            Some(m) if !m.checking && m.checked.elapsed() >= CHECK_EVERY => {
                m.checking = true;
                true
            }
            _ => false,
        }
    }

    /// The answer of a background check. A mark cleared meanwhile (Retry) stays cleared.
    pub fn end_check(&self, answered: bool) {
        let mut g = self.get();
        if answered {
            *g = None;
        } else if let Some(m) = g.as_mut() {
            m.checking = false;
            m.checked = Instant::now();
        }
    }

    /// "`what` did not answer (3 minutes ago): skipped until it answers again…"
    pub fn note(&self, what: &str) -> String {
        let when = self.since().map_or("just now".into(), ago);
        format!("{what} did not answer ({when}): skipped until it answers again. Cernux checks every 5 minutes.")
    }

    #[cfg(test)]
    fn backdate(&self, by: Duration) {
        if let Some(m) = self.get().as_mut() {
            m.since -= by;
            m.checked -= by;
        }
    }
}

/// "just now", "1 minute ago", "12 minutes ago", "3 hours ago".
pub fn ago(t: Instant) -> String {
    match t.elapsed().as_secs() / 60 {
        0 => "just now".into(),
        1 => "1 minute ago".into(),
        m @ 2..=119 => format!("{m} minutes ago"),
        m => format!("{} hours ago", m / 60),
    }
}

/// Does the server at `base` answer HTTP at all (any status below 500)? Sends nothing secret:
/// it only tells when to try the manager again. With a proxy in the environment (used by the
/// managers' tools, not by Cernux) it cannot tell, and says yes: the next use tries it.
pub async fn server_answers(base: &str, path: &str, ca_file: Option<&str>) -> bool {
    let proxied = ["HTTPS_PROXY", "https_proxy", "HTTP_PROXY", "http_proxy", "ALL_PROXY", "all_proxy"]
        .iter()
        .any(|k| std::env::var_os(k).is_some_and(|v| !v.is_empty()));
    if proxied {
        return true;
    }
    let extra_roots = ca_file.and_then(|p| crate::net::load_ca_file(p).ok()).unwrap_or_default();
    let client = crate::net::Client::new(crate::net::Trust { extra_roots, pin_sha256: None });
    let url = format!("{}{path}", base.trim_end_matches('/'));
    match client.request("GET", &url, &[], None).await {
        Ok(r) => r.status < 500,
        // It answered: the manager's own tool reports what is wrong.
        Err(crate::net::NetError::Untrusted { .. } | crate::net::NetError::BadUrl(_)) => true,
        Err(_) => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn marks_are_checked_every_five_minutes_and_cleared_by_an_answer() {
        let u = Unanswered::default();
        assert!(!u.is_marked() && !u.claim_check());
        u.mark();
        assert!(u.is_marked());
        assert!(u.note("The server").starts_with("The server did not answer (just now): skipped"));
        assert!(!u.claim_check(), "not due before 5 minutes");
        u.backdate(CHECK_EVERY + Duration::from_secs(1));
        assert!(u.note("X").contains("(5 minutes ago)"));
        assert!(u.claim_check());
        assert!(!u.claim_check(), "one check at a time");
        u.end_check(false);
        assert!(u.is_marked() && !u.claim_check(), "checked again 5 minutes later");
        assert!(u.note("X").contains("(5 minutes ago)"), "since the first failure");
        u.backdate(CHECK_EVERY);
        assert!(u.claim_check());
        u.end_check(true);
        assert!(!u.is_marked());
        // Retry while a check runs: its late "no" does not mark it again.
        u.mark();
        u.backdate(CHECK_EVERY);
        assert!(u.claim_check());
        u.clear();
        u.end_check(false);
        assert!(!u.is_marked());
    }

    #[test]
    fn ages_read_well() {
        let at = |s: u64| Instant::now() - Duration::from_secs(s);
        assert_eq!(ago(at(5)), "just now");
        assert_eq!(ago(at(61)), "1 minute ago");
        assert_eq!(ago(at(12 * 60 + 5)), "12 minutes ago");
        assert_eq!(ago(at(3 * 3600 + 5)), "3 hours ago");
    }

    #[tokio::test]
    async fn a_server_that_answers_and_one_that_does_not() {
        let p = crate::net::testing::pki();
        let d = tempfile::tempdir().unwrap();
        let ca = d.path().join("ca.pem");
        std::fs::write(&ca, &p.ca_pem).unwrap();
        let ca = ca.to_str();
        let port = crate::net::testing::serve(&p, "404 Not Found", b"no".to_vec()).await;
        assert!(server_answers(&format!("https://localhost:{port}/"), "/alive", ca).await);
        // Without the CA the certificate is not trusted: it answered all the same.
        assert!(server_answers(&format!("https://localhost:{port}"), "/alive", None).await);
        let port = crate::net::testing::serve(&p, "502 Bad Gateway", b"down".to_vec()).await;
        assert!(!server_answers(&format!("https://localhost:{port}"), "/alive", ca).await);
        let closed = std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
        assert!(!server_answers(&format!("http://127.0.0.1:{closed}"), "/alive", None).await);
    }
}
