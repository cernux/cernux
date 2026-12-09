//! Claude integration (D43): an MCP server inside Cernux.
//!
//! * `cernux mcp` (this same executable, started by Claude Code or Claude Desktop) speaks MCP on
//!   stdio and forwards tool calls to the running app over a local endpoint only this user can
//!   open (endpoint.rs): a Unix socket in the private data folder, or a named pipe restricted to
//!   this Windows user. Nothing listens until "Allow Claude to connect" is turned on.
//! * Each SSH session is authorized by the user in Cernux the first time a Claude client uses it
//!   (a bar above that tab, with the host's settings pre-selected). The authorization lasts until
//!   the session or that client connection ends, the user revokes it, or (by default) the app
//!   locks. Hosts set to "Forbidden" are invisible to Claude; before the authorization Claude
//!   only sees the tab's name.
//! * Claude runs commands in its own terminal ("web01 · Claude": another shell channel on the same
//!   SSH connection, like SFTP), each one approved in Cernux or, if the host allows it, freely.
//!   Reading the user's own tab (only what it showed since the authorization) and typing in it
//!   are separate options; typing there is always approved, command by command.
//! * Approvals: one pending request per session, above the terminal it concerns, never taking the
//!   keyboard focus, showing the exact text, host and user; a click in its first second is
//!   refused. Terminal output given to Claude is plain text, framed as untrusted data.

pub mod bridge;
pub mod bundle;
pub mod defs;
pub mod endpoint;
pub mod screen;
mod server;
mod term;
mod tools;

use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, Weak};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use tauri::Emitter;
use tokio::sync::watch;

use crate::error::{AppError, AppResult};
use crate::model::{ClaudeAccess, ClaudeConfig, ClaudeTab};
use crate::ssh::Session;
use crate::state::AppState;

/// How long a tool call waits for the user's answer (MCP clients give up after about a minute).
const ANSWER_WAIT: Duration = Duration::from_secs(45);
/// A click on a bar during its first second is refused (it was meant for something else).
const MIN_ANSWER_DELAY: Duration = Duration::from_millis(1000);

/// Which terminal a request concerns.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Place {
    ClaudeTerminal,
    UserTab,
}

/// Claude's bar above a terminal (sent to the view showing that session).
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ClaudeUi {
    /// First access of a Claude client to this session.
    Consent { id: u64, client: String, title: String, account: String, access: ClaudeAccess, tab: ClaudeTab },
    /// A command (or keys) to approve.
    Approval {
        id: u64,
        client: String,
        place: Place,
        account: String,
        /// The shell runs as root (information only).
        root: bool,
        /// Keys for a running program rather than a command line.
        keys: bool,
        text: String,
        reason: String,
        /// The user's tab: its current last line (where the text goes).
        line: Option<String>,
    },
}

/// What a Claude client may do in a session (from the user's answer).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Grant {
    pub access: ClaudeAccess,
    pub tab: ClaudeTab,
    /// The user's tab: output from this position on may be read.
    pub since: u64,
}

impl Grant {
    /// The stricter of this grant and the host's current settings (changed meanwhile; a host
    /// still "Ask" has no settings).
    pub fn with_host(mut self, cfg: Option<ClaudeConfig>) -> Self {
        if let Some(c) = cfg.filter(|c| c.access != ClaudeAccess::Ask) {
            if c.access == ClaudeAccess::Approve {
                self.access = ClaudeAccess::Approve;
            }
            self.tab = match (self.tab, c.tab) {
                (ClaudeTab::None, _) | (_, ClaudeTab::None) => ClaudeTab::None,
                (ClaudeTab::Read, _) | (_, ClaudeTab::Read) => ClaudeTab::Read,
                _ => ClaudeTab::ReadWrite,
            };
        }
        self
    }
}

#[derive(Debug, Clone, Copy)]
enum Consent {
    Allow(Grant),
    Deny,
    /// Cernux was locked or access revoked while it was asked.
    Withdrawn,
}

enum Waited<T> {
    Answer(T),
    Timeout,
    Gone,
}

async fn wait<T: Clone>(mut rx: watch::Receiver<Option<T>>, d: Duration) -> Waited<T> {
    match tokio::time::timeout(d, rx.wait_for(|v| v.is_some())).await {
        Ok(Ok(v)) => v.clone().map_or(Waited::Gone, Waited::Answer),
        Ok(Err(_)) => Waited::Gone,
        Err(_) => Waited::Timeout,
    }
}

struct Ask<T> {
    id: u64,
    client: u64,
    created: Instant,
    /// The session whose view shows the bar.
    on: Arc<Session>,
    tx: watch::Sender<Option<T>>,
}

impl<T> Ask<T> {
    fn clear(&self) {
        if self.on.claude_ui().is_some_and(|u| ui_id(&u) == self.id) {
            self.on.set_claude_ui(None);
        }
    }
}

fn ui_id(u: &ClaudeUi) -> u64 {
    match u {
        ClaudeUi::Consent { id, .. } | ClaudeUi::Approval { id, .. } => *id,
    }
}

/// Claude's state for one user session.
#[derive(Default)]
struct SessState {
    grants: HashMap<u64, Grant>,
    denied: HashSet<u64>,
    consent: Option<Ask<Consent>>,
    approval: Option<Ask<bool>>,
    /// The Claude terminal (its own shell channel on this session's connection).
    term: Option<Arc<Session>>,
    /// The Claude terminal's shell runs the helper that marks where each command starts and ends.
    markers: bool,
    job: Option<term::Job>,
    /// Claude is typing / running a command in the user's tab (the user's keys are held back).
    writing: bool,
    /// User id the Claude terminal's shell runs as (from the last command).
    uid: Option<u32>,
}

impl SessState {
    fn cancel_asks(&mut self, consent: Consent) {
        if let Some(a) = self.consent.take() {
            a.clear();
            let _ = a.tx.send(Some(consent));
        }
        if let Some(a) = self.approval.take() {
            a.clear();
            let _ = a.tx.send(Some(false));
        }
    }

    fn running(&self) -> bool {
        self.writing || self.job.as_ref().is_some_and(|j| !j.finished())
    }
}

#[derive(Default)]
struct Hub {
    /// Connected Claude clients (id -> display name).
    clients: HashMap<u64, String>,
    /// User session id -> Claude's state there.
    sessions: HashMap<String, SessState>,
}

/// One tab's Claude state for the interface.
#[derive(Debug, Clone, Serialize)]
pub struct TabStatus {
    pub session_id: String,
    /// "approval" | "asking" | "running" | "active"
    pub state: &'static str,
    pub access: Option<ClaudeAccess>,
    pub tab: Option<ClaudeTab>,
    pub clients: Vec<String>,
    /// This is the Claude terminal of `user_session`.
    pub terminal: bool,
    pub user_session: String,
}

/// The user's answer to a consent bar.
#[derive(Debug, Clone, Copy, Deserialize)]
pub struct ConsentAnswer {
    pub allow: bool,
    pub access: ClaudeAccess,
    pub tab: ClaudeTab,
    /// "Never for this host": saved as Forbidden.
    #[serde(default)]
    pub never: bool,
}

pub struct ClaudeHub {
    me: OnceLock<Weak<AppState>>,
    hub: Mutex<Hub>,
    enabled: AtomicBool,
    listener: Mutex<Option<tokio::task::AbortHandle>>,
    listen_error: Mutex<Option<String>>,
    /// Client connection tasks (aborted when Claude access is turned off).
    conns: Mutex<HashMap<u64, tokio::task::AbortHandle>>,
    next: AtomicU64,
    /// One Claude terminal opened at a time.
    open_lock: tokio::sync::Mutex<()>,
}

impl Default for ClaudeHub {
    fn default() -> Self {
        ClaudeHub {
            me: OnceLock::new(),
            hub: Mutex::new(Hub::default()),
            enabled: AtomicBool::new(false),
            listener: Mutex::new(None),
            listen_error: Mutex::new(None),
            conns: Mutex::new(HashMap::new()),
            next: AtomicU64::new(1),
            open_lock: tokio::sync::Mutex::new(()),
        }
    }
}

const DENIED: &str = "The user denied access to this session in Cernux. Do not try again unless the user asks you to.";

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// "bob@10.0.0.5" (":2222" when not port 22).
pub(crate) fn account(s: &Session) -> String {
    let sum = s.summary();
    let port = if sum.port != 22 && sum.port != 0 { format!(":{}", sum.port) } else { String::new() };
    screen::clean_display(&format!("{}@{}{}", sum.user, sum.address, port), 200)
}

impl ClaudeHub {
    /// Called once at start with the app state (the listener and client tasks need it).
    pub fn init(&self, me: Weak<AppState>) {
        let _ = self.me.set(me);
    }

    fn app(&self) -> Option<Arc<AppState>> {
        self.me.get().and_then(Weak::upgrade)
    }

    fn hub(&self) -> MutexGuard<'_, Hub> {
        lock(&self.hub)
    }

    fn new_id(&self) -> u64 {
        self.next.fetch_add(1, Ordering::SeqCst)
    }

    /// Tell the windows that Claude's state changed (no data in the event: any window may
    /// listen; they ask with `claude_status`).
    fn changed(&self) {
        if let Some(app) = self.app().and_then(|st| st.app.get().cloned()) {
            let _ = app.emit("claude-state", ());
        }
    }

    pub fn enabled(&self) -> bool {
        self.enabled.load(Ordering::SeqCst)
    }

    /// Start or stop listening for Claude (setting "Allow Claude to connect").
    pub fn apply_settings(&self, enabled: bool) {
        let was = self.enabled.swap(enabled, Ordering::SeqCst);
        if enabled && !was {
            let Some(st) = self.app() else { return };
            *lock(&self.listen_error) = None;
            let h = tokio::spawn(server::listen(st));
            *lock(&self.listener) = Some(h.abort_handle());
        } else if !enabled && was {
            if let Some(h) = lock(&self.listener).take() {
                h.abort();
            }
            for (_, h) in lock(&self.conns).drain() {
                h.abort();
            }
            let mut hub = self.hub();
            hub.clients.clear();
            for ss in hub.sessions.values_mut() {
                ss.cancel_asks(Consent::Withdrawn);
                ss.grants.clear();
                ss.denied.clear();
            }
            drop(hub);
            self.changed();
        }
    }

    fn set_listen_error(&self, e: Option<String>) {
        *lock(&self.listen_error) = e;
    }

    /// Whether Claude can connect now, and why not.
    pub fn listening(&self) -> (bool, Option<String>) {
        let running = lock(&self.listener).as_ref().is_some_and(|h| !h.is_finished());
        (self.enabled() && running, lock(&self.listen_error).clone())
    }

    fn add_conn(&self, id: u64, h: tokio::task::AbortHandle) {
        lock(&self.conns).insert(id, h);
    }

    pub(crate) fn register_client(&self, id: u64, name: String) {
        self.hub().clients.insert(id, name);
        self.changed();
    }

    /// A client disconnected: its authorizations and pending requests end.
    fn client_gone(&self, client: u64) {
        lock(&self.conns).remove(&client);
        let mut hub = self.hub();
        hub.clients.remove(&client);
        for ss in hub.sessions.values_mut() {
            ss.grants.remove(&client);
            ss.denied.remove(&client);
            if ss.consent.as_ref().is_some_and(|a| a.client == client) {
                if let Some(a) = ss.consent.take() {
                    a.clear();
                }
            }
            if ss.approval.as_ref().is_some_and(|a| a.client == client) {
                if let Some(a) = ss.approval.take() {
                    a.clear();
                }
            }
        }
        drop(hub);
        self.changed();
    }

    /// The client's authorization for `sess`, asking the user if there is none yet.
    pub(crate) async fn consent(&self, client: u64, sess: &Arc<Session>, cfg: Option<ClaudeConfig>) -> Result<Grant, String> {
        let title = screen::clean_display(&sess.title, 120);
        let rx = {
            let mut hub = self.hub();
            let name = hub.clients.get(&client).cloned().unwrap_or_else(|| "Claude".into());
            let ss = hub.sessions.entry(sess.id.clone()).or_default();
            if let Some(g) = ss.grants.get(&client) {
                return Ok(g.with_host(cfg));
            }
            if ss.denied.contains(&client) {
                return Err(DENIED.into());
            }
            match &ss.consent {
                Some(a) if a.client == client => a.tx.subscribe(),
                Some(_) => return Err("Another Claude client is waiting for the user's authorization on this tab: try again later.".into()),
                None => {
                    if sess.claude_ui().is_some() {
                        return Err("Cernux is already asking the user something on this tab: try again shortly.".into());
                    }
                    let id = self.new_id();
                    let c = cfg.unwrap_or_default();
                    let access = if c.access == ClaudeAccess::Free { ClaudeAccess::Free } else { ClaudeAccess::Approve };
                    let (tx, rx) = watch::channel(None);
                    sess.set_claude_ui(Some(ClaudeUi::Consent { id, client: name, title: title.clone(), account: account(sess), access, tab: c.tab }));
                    ss.consent = Some(Ask { id, client, created: Instant::now(), on: sess.clone(), tx });
                    rx
                }
            }
        };
        self.changed();
        match wait(rx, ANSWER_WAIT).await {
            Waited::Answer(Consent::Allow(g)) => Ok(g.with_host(cfg)),
            Waited::Answer(Consent::Deny) => Err(DENIED.into()),
            Waited::Answer(Consent::Withdrawn) | Waited::Gone => Err("The request was withdrawn in Cernux (locked, or access revoked).".into()),
            Waited::Timeout => Err(format!(
                "Waiting for the user's authorization in Cernux (the bar above the \"{title}\" tab). Tell the user, then call again to keep waiting."
            )),
        }
    }

    /// Ask the user to approve something; `make` builds the bar from its id and the client's
    /// name. Removed from the screen when the call gives up waiting.
    pub(crate) async fn approve(&self, client: u64, user_sid: &str, on: &Arc<Session>, make: impl FnOnce(u64, String) -> ClaudeUi) -> Result<(), String> {
        let (rx, id) = {
            let mut hub = self.hub();
            let name = hub.clients.get(&client).cloned().unwrap_or_else(|| "Claude".into());
            let ss = hub.sessions.entry(user_sid.to_string()).or_default();
            if ss.approval.is_some() || on.claude_ui().is_some() {
                return Err("Another request is waiting for the user's answer in Cernux: wait for it, then try again.".into());
            }
            let id = self.new_id();
            let (tx, rx) = watch::channel(None);
            on.set_claude_ui(Some(make(id, name)));
            ss.approval = Some(Ask { id, client, created: Instant::now(), on: on.clone(), tx });
            (rx, id)
        };
        self.changed();
        let _guard = PendingApproval { hub: self, user_sid, id };
        match wait(rx, ANSWER_WAIT).await {
            Waited::Answer(true) => Ok(()),
            Waited::Answer(false) => Err("The user did not approve it in Cernux: nothing was sent.".into()),
            Waited::Gone => Err("The request was withdrawn in Cernux: nothing was sent.".into()),
            Waited::Timeout => Err("No answer in Cernux within 45 seconds: nothing was sent. Ask the user to watch for the approval bar, then try again.".into()),
        }
    }

    pub fn answer_consent(&self, bar_session: &str, id: u64, ans: ConsentAnswer) -> AppResult<Option<ClaudeConfig>> {
        if ans.allow && !matches!(ans.access, ClaudeAccess::Approve | ClaudeAccess::Free) {
            return Err(AppError::invalid("Choose how Claude's commands run."));
        }
        let mut hub = self.hub();
        let ss = hub.sessions.get_mut(bar_session).filter(|s| s.consent.as_ref().is_some_and(|a| a.id == id)).ok_or_else(|| AppError::NotFound("request".into()))?;
        let created = ss.consent.as_ref().map(|a| a.created).unwrap_or_else(Instant::now);
        if ans.allow && created.elapsed() < MIN_ANSWER_DELAY {
            return Err(AppError::invalid("Read the request first."));
        }
        let Some(a) = ss.consent.take() else { return Err(AppError::NotFound("request".into())) };
        a.clear();
        let save = if ans.allow {
            let g = Grant { access: ans.access, tab: ans.tab, since: a.on.total() };
            ss.grants.insert(a.client, g);
            ss.denied.remove(&a.client);
            let _ = a.tx.send(Some(Consent::Allow(g)));
            Some(ClaudeConfig { access: ans.access, tab: ans.tab })
        } else {
            ss.denied.insert(a.client);
            let _ = a.tx.send(Some(Consent::Deny));
            ans.never.then_some(ClaudeConfig { access: ClaudeAccess::Forbidden, tab: ClaudeTab::None })
        };
        if save.is_some_and(|c| c.access == ClaudeAccess::Forbidden) {
            ss.grants.clear();
            ss.cancel_asks(Consent::Deny);
        }
        drop(hub);
        self.changed();
        Ok(save)
    }

    pub fn answer_approval(&self, bar_session: &str, id: u64, run: bool) -> AppResult<()> {
        let mut hub = self.hub();
        let ss = hub
            .sessions
            .values_mut()
            .find(|s| s.approval.as_ref().is_some_and(|a| a.id == id && a.on.id == bar_session))
            .ok_or_else(|| AppError::NotFound("request".into()))?;
        if run && ss.approval.as_ref().is_some_and(|a| a.created.elapsed() < MIN_ANSWER_DELAY) {
            return Err(AppError::invalid("Read the request first."));
        }
        if let Some(a) = ss.approval.take() {
            a.clear();
            let _ = a.tx.send(Some(run));
        }
        drop(hub);
        self.changed();
        Ok(())
    }

    /// The user session a tab belongs to (a Claude terminal's is its parent).
    fn user_session_of(&self, st: &AppState, sid: &str) -> String {
        match st.sessions.get(sid) {
            Ok(s) => s.parent.as_ref().map(|p| p.id.clone()).unwrap_or_else(|| sid.to_string()),
            Err(_) => sid.to_string(),
        }
    }

    /// "Stop": refuse the pending request and interrupt what Claude is running (Ctrl+C).
    pub async fn stop(&self, st: &AppState, sid: &str) {
        let user_sid = self.user_session_of(st, sid);
        let (term, user) = {
            let mut hub = self.hub();
            let Some(ss) = hub.sessions.get_mut(&user_sid) else { return };
            if let Some(a) = ss.approval.take() {
                a.clear();
                let _ = a.tx.send(Some(false));
            }
            let term = match ss.job.as_mut() {
                Some(j) if !j.finished() => {
                    j.interrupted = true;
                    ss.term.clone()
                }
                _ => None,
            };
            let writing = std::mem::take(&mut ss.writing);
            (term, writing)
        };
        if let Some(t) = term {
            let _ = t.send(b"\x03").await;
        }
        if user {
            if let Ok(s) = st.sessions.get(&user_sid) {
                s.set_input_hold(false);
                let _ = s.send(b"\x03").await;
            }
        }
        self.changed();
    }

    /// "Revoke": every Claude client loses this session (asked again next time).
    pub fn revoke(&self, st: &AppState, sid: &str) {
        let user_sid = self.user_session_of(st, sid);
        {
            let mut hub = self.hub();
            let Some(ss) = hub.sessions.get_mut(&user_sid) else { return };
            ss.cancel_asks(Consent::Withdrawn);
            ss.grants.clear();
            ss.denied.clear();
        }
        self.changed();
    }

    /// The app locks: pending requests end; authorizations too when `revoke`.
    pub fn on_lock(&self, revoke: bool) {
        let mut hub = self.hub();
        for ss in hub.sessions.values_mut() {
            ss.cancel_asks(Consent::Withdrawn);
            ss.writing = false;
            if revoke {
                ss.grants.clear();
                ss.denied.clear();
            }
        }
        drop(hub);
        self.changed();
    }

    /// A tab was closed.
    pub fn session_closed(&self, sid: &str) {
        let mut hub = self.hub();
        if let Some(mut ss) = hub.sessions.remove(sid) {
            ss.cancel_asks(Consent::Withdrawn);
        }
        for ss in hub.sessions.values_mut() {
            if ss.term.as_ref().is_some_and(|t| t.id == sid) {
                ss.term = None;
                ss.job = None;
                if ss.approval.as_ref().is_some_and(|a| a.on.id == sid) {
                    if let Some(a) = ss.approval.take() {
                        let _ = a.tx.send(Some(false));
                    }
                }
            }
        }
        drop(hub);
        self.changed();
    }

    /// Claude's state of every tab (sessions that ended are forgotten).
    pub fn status(&self, st: &AppState) -> Vec<TabStatus> {
        let mut hub = self.hub();
        let alive = |id: &str| st.sessions.get(id).is_ok_and(|s| !s.is_closed());
        hub.sessions.retain(|id, ss| {
            let keep = alive(id);
            if !keep {
                ss.cancel_asks(Consent::Withdrawn);
            }
            keep
        });
        let names = hub.clients.clone();
        let mut out = Vec::new();
        for (id, ss) in &hub.sessions {
            let state = if ss.approval.is_some() {
                "approval"
            } else if ss.consent.is_some() {
                "asking"
            } else if ss.running() {
                "running"
            } else if !ss.grants.is_empty() {
                "active"
            } else {
                continue;
            };
            let first = ss.grants.values().next();
            let mut clients: Vec<String> = ss.grants.keys().filter_map(|c| names.get(c).cloned()).collect();
            clients.sort();
            let base = TabStatus {
                session_id: id.clone(),
                state,
                access: first.map(|g| g.access),
                tab: first.map(|g| g.tab),
                clients,
                terminal: false,
                user_session: id.clone(),
            };
            if let Some(t) = ss.term.as_ref().filter(|t| !t.is_closed()) {
                out.push(TabStatus { session_id: t.id.clone(), terminal: true, ..base.clone() });
            }
            out.push(base);
        }
        out
    }

    // ---- state used by the tools

    fn with_sess<R>(&self, user_sid: &str, f: impl FnOnce(&mut SessState) -> R) -> R {
        let mut hub = self.hub();
        f(hub.sessions.entry(user_sid.to_string()).or_default())
    }

    /// The host was set to Forbidden: its session is no longer Claude's.
    fn forbid(&self, user_sid: &str) {
        let mut hub = self.hub();
        if let Some(ss) = hub.sessions.get_mut(user_sid) {
            ss.grants.clear();
            ss.cancel_asks(Consent::Deny);
        }
    }
}

/// A tool call as the MCP server runs it (integration tests).
#[cfg(test)]
pub(crate) async fn call_tool(st: &Arc<AppState>, client: u64, name: &str, args: serde_json::Value) -> (String, bool) {
    let o = tools::call(st, client, name, &args).await;
    (o.text, o.is_error)
}

/// Removes an approval request nobody waits for any more (the tool call ended or was cancelled).
struct PendingApproval<'a> {
    hub: &'a ClaudeHub,
    user_sid: &'a str,
    id: u64,
}

impl Drop for PendingApproval<'_> {
    fn drop(&mut self) {
        let removed = {
            let mut hub = self.hub.hub();
            match hub.sessions.get_mut(self.user_sid) {
                Some(ss) if ss.approval.as_ref().is_some_and(|a| a.id == self.id) => {
                    if let Some(a) = ss.approval.take() {
                        a.clear();
                    }
                    true
                }
                _ => false,
            }
        };
        if removed {
            self.hub.changed();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn grant_follows_stricter_host_settings() {
        let g = Grant { access: ClaudeAccess::Free, tab: ClaudeTab::ReadWrite, since: 0 };
        assert_eq!(g.with_host(None), g);
        assert_eq!(g.with_host(Some(ClaudeConfig::default())), g, "a host still undecided");
        let h = g.with_host(Some(ClaudeConfig { access: ClaudeAccess::Approve, tab: ClaudeTab::Read }));
        assert_eq!((h.access, h.tab), (ClaudeAccess::Approve, ClaudeTab::Read));
        // A host changed to more permissive settings does not widen an existing grant.
        let g = Grant { access: ClaudeAccess::Approve, tab: ClaudeTab::None, since: 0 };
        let h = g.with_host(Some(ClaudeConfig { access: ClaudeAccess::Free, tab: ClaudeTab::ReadWrite }));
        assert_eq!((h.access, h.tab), (ClaudeAccess::Approve, ClaudeTab::None));
    }
}
