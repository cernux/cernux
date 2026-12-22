//! AI assistants in the terminals (D43): an MCP server inside Cernux.
//!
//! * `cernux mcp` (this same executable, started by an AI assistant such as Claude Code, Cursor
//!   or Codex) speaks MCP on stdio and forwards tool calls to the running app over a local
//!   endpoint only this user can open (endpoint.rs): a Unix socket in the private data folder, or
//!   a named pipe restricted to this Windows user. Nothing listens until an assistant is
//!   registered (and while one is On).
//! * Each assistant is registered in Cernux (Settings): it gets a name and a random key, given to
//!   it in its setup (environment variable `CERNUX_AI_KEY`). A connection without the key of an
//!   enabled registration is refused; the bars and tabs show the registered name, never the name
//!   a program says it has.
//! * Each host (or manual connection) has settings per assistant. While they are "Ask me", the
//!   first use of a session by a connection of that assistant asks the user (a bar above that
//!   tab), and the answer becomes the host's settings; once decided, they apply to its sessions at
//!   once. An authorization lasts until the session or that connection ends or the user revokes it
//!   (then asked again in that session), or the app locks if the user chose so. Hosts forbidden
//!   to an assistant are invisible to it; before the authorization it only sees the tab's name.
//! * An assistant may list the hosts not forbidden to it and open a connection (a new tab, as if
//!   the user had clicked the host, with the credentials Cernux uses for it).
//! * Root: its terminal opens as root when the host's settings for it say so ("Become root" with
//!   the host's method and entry); otherwise it asks with `become_root`, always approved.
//! * Each assistant runs commands in its own terminal ("web01 · Cursor": another shell channel on
//!   the same SSH connection, like SFTP), each one approved in Cernux or, if the host allows it,
//!   freely. Reading the user's own tab (only what it showed since the authorization) and typing
//!   in it are separate options; typing there is always approved, command by command.
//! * Approvals: one pending request per terminal, above it, never taking the keyboard focus,
//!   showing the exact text, host and user; the window flashes when it is not focused. Terminal
//!   output given to an assistant is plain text, framed as untrusted data.

pub mod bridge;
pub mod bundle;
pub mod defs;
pub mod endpoint;
pub mod screen;
mod server;
mod term;
pub(crate) use term::EchoSwap;
mod tools;

use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, Weak};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use tauri::Emitter;
use tokio::sync::watch;

use crate::error::{AppError, AppResult};
use crate::model::{AiAccess, AiConfig, AiTab};
use crate::ssh::Session;
use crate::state::AppState;

/// How long a tool call waits for the user's answer (MCP clients give up after about a minute).
pub(crate) const ANSWER_WAIT: Duration = Duration::from_secs(45);
/// A click on a bar right as it appears is refused (a double click meant for something else;
/// the interface ignores clicks a little longer).
const MIN_ANSWER_DELAY: Duration = Duration::from_millis(250);

/// Which terminal a request concerns.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Place {
    AiTerminal,
    UserTab,
}

/// An assistant's bar above a terminal (sent to the view showing that session).
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum AiUi {
    /// First access of an assistant's connection to this session.
    Consent {
        id: u64,
        /// The registered name.
        ai: String,
        /// What the program says it is ("claude-code 2.1"; not verified, may be empty).
        client: String,
        title: String,
        account: String,
        access: AiAccess,
        tab: AiTab,
    },
    /// A command (or keys) to approve.
    Approval {
        id: u64,
        ai: String,
        place: Place,
        account: String,
        /// The shell runs as root (information only).
        root: bool,
        /// Keys for a running program rather than a command line.
        keys: bool,
        /// "Become root" in the assistant's terminal (`text` is the command Cernux types).
        become_root: bool,
        text: String,
        reason: String,
        /// The line the text goes after (the user's tab: its prompt; keys: the program's line;
        /// another shell: its prompt).
        line: Option<String>,
        /// The assistant's terminal is in a shell that an earlier command started: it may be on
        /// another server.
        other_shell: bool,
    },
}

/// What an assistant's connection may do in a session (from the user's answer).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Grant {
    pub access: AiAccess,
    pub tab: AiTab,
    /// The user's tab: output from this position on may be read.
    pub since: u64,
}

impl Grant {
    /// The stricter of this grant and the host's current settings for that assistant (changed
    /// meanwhile; "ask" means no settings yet).
    pub fn with_host(mut self, c: AiConfig) -> Self {
        if c.access != AiAccess::Ask {
            if c.access == AiAccess::Approve {
                self.access = AiAccess::Approve;
            }
            self.tab = match (self.tab, c.tab) {
                (AiTab::None, _) | (_, AiTab::None) => AiTab::None,
                (AiTab::Read, _) | (_, AiTab::Read) => AiTab::Read,
                _ => AiTab::ReadWrite,
            };
        }
        self
    }
}

#[derive(Debug, Clone, Copy)]
enum Consent {
    Allow(Grant),
    Deny,
    /// Cernux was locked, or the request stopped or revoked, while it was asked.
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
    /// The connection asking, and its assistant.
    client: u64,
    ai: String,
    created: Instant,
    /// The session whose view shows the bar.
    on: Arc<Session>,
    tx: watch::Sender<Option<T>>,
}

impl<T> Ask<T> {
    fn clear(&self) {
        if self.on.ai_ui().is_some_and(|u| ui_id(&u) == self.id) {
            self.on.set_ai_ui(None);
        }
    }
}

fn ui_id(u: &AiUi) -> u64 {
    match u {
        AiUi::Consent { id, .. } | AiUi::Approval { id, .. } => *id,
    }
}

/// A connected assistant.
#[derive(Clone)]
struct ClientInfo {
    /// Registration id and name.
    ai: String,
    name: String,
    /// What the program says it is (shown in the consent bar, not trusted).
    declared: String,
}

/// An assistant's terminal on one session.
struct AiTerm {
    term: Arc<Session>,
    name: String,
    /// Its shell runs the helper that marks where each command starts and ends.
    markers: bool,
    /// That shell reads short lines only: long commands go in pieces.
    short_lines: bool,
    /// "Become root" runs in it now.
    elevating: bool,
    /// Whether that shell was root when the helper was defined (None: not defined yet). When
    /// the terminal becomes root or leaves root, the helper is defined in the new shell.
    helper_root: Option<bool>,
    job: Option<term::Job>,
    /// User id the shell runs as (from the last command).
    uid: Option<u32>,
    /// Told to the assistant with its next result (opening as root failed).
    note: Option<String>,
    /// The assistant sent a command or keys to it (its shell may no longer be as it opened).
    typed: bool,
    /// Secret of this terminal, known to the shells Cernux opened in it (see `term::setup_lines`).
    key: String,
    /// Its shell may be another one now (keys were sent, or a command ended without a status):
    /// looked at before the next command.
    recheck: bool,
    /// Its shell is not one Cernux opened.
    other_shell: bool,
    /// The prompt of the last shell where the helper was defined.
    prompt: Option<String>,
    /// Output before this position is not given to the assistant (shown while its access was
    /// revoked).
    base: u64,
}

impl AiTerm {
    fn new(term: Arc<Session>, name: &str, elevating: bool) -> Self {
        AiTerm {
            term,
            name: name.into(),
            markers: false,
            short_lines: false,
            elevating,
            helper_root: None,
            job: None,
            uid: None,
            note: None,
            typed: false,
            key: hex::encode(crate::vault::rand_bytes::<8>()),
            recheck: false,
            other_shell: false,
            prompt: None,
            base: 0,
        }
    }

    /// Cernux is becoming root in it, or waits there for sudo's password (its own or the user's):
    /// nothing an assistant sends may reach it, not even Ctrl+C. The password would be typed into
    /// the shell that comes back, shown and saved in its history.
    fn becoming_root(&self) -> bool {
        self.elevating || self.term.sudo_busy() || (self.term.sudo_watching() && !self.term.elevated())
    }

    /// `line`, the terminal's last one, is the prompt of a shell, not a program's question.
    fn at_prompt(&self, line: &str) -> bool {
        let known = self.prompt.iter().chain(self.job.as_ref().and_then(|j| j.prompt.as_ref()));
        term::shell_prompt(line) || known.into_iter().any(|p| !p.trim().is_empty() && term::same_prompt(line, p))
    }

    /// A command that ended without a status may have left another shell.
    fn note_blind_end(&mut self) {
        self.recheck |= self.job.as_mut().is_some_and(|j| j.blind_end());
    }
}

/// The assistants' state for one user session.
#[derive(Default)]
struct SessState {
    grants: HashMap<u64, Grant>,
    denied: HashSet<u64>,
    consent: Option<Ask<Consent>>,
    /// At most one per terminal (the bar's place).
    approvals: Vec<Ask<bool>>,
    /// Registration id -> its terminal on this session's connection.
    terms: HashMap<String, AiTerm>,
    /// The assistant typing in the user's tab (the user's keys are held back meanwhile).
    writing: Option<String>,
    /// Assistants revoked here: the user is asked again, whatever the host's settings.
    ask_again: HashSet<String>,
    /// Assistants that had access here.
    used: HashSet<String>,
    /// (connection, terminal's session id) -> output position up to which that connection was
    /// given the terminal's output (its own terminal, or the user's tab), by any tool.
    seen: HashMap<(u64, String), u64>,
}

impl SessState {
    fn grant(&mut self, client: u64, ai: &str, g: Grant) {
        self.grants.insert(client, g);
        self.used.insert(ai.to_string());
    }

    /// Every assistant that had access or a terminal here is asked about again.
    fn ask_all_again(&mut self) {
        self.ask_again.extend(self.used.iter().chain(self.terms.keys()).cloned());
    }

    /// End pending requests (of one assistant, or all).
    fn cancel_asks(&mut self, ai: Option<&str>, consent: Consent) {
        let mine = |a: &str| ai.map_or(true, |x| x == a);
        if self.consent.as_ref().is_some_and(|a| mine(&a.ai)) {
            if let Some(a) = self.consent.take() {
                a.clear();
                let _ = a.tx.send(Some(consent));
            }
        }
        let (gone, keep): (Vec<_>, Vec<_>) = std::mem::take(&mut self.approvals).into_iter().partition(|a| mine(&a.ai));
        self.approvals = keep;
        for a in gone {
            a.clear();
            let _ = a.tx.send(Some(false));
        }
    }

    fn job_running(&self, ai: &str) -> bool {
        self.terms.get(ai).and_then(|t| t.job.as_ref()).is_some_and(|j| !j.finished())
    }
}

#[derive(Default)]
struct Hub {
    clients: HashMap<u64, ClientInfo>,
    /// User session id -> the assistants' state there.
    sessions: HashMap<String, SessState>,
}

impl Hub {
    fn conns_of(&self, ai: &str) -> HashSet<u64> {
        self.clients.iter().filter(|(_, c)| c.ai == ai).map(|(id, _)| *id).collect()
    }
}

/// An assistant's access to a tab, for the interface.
#[derive(Debug, Clone, Serialize)]
pub struct TabAi {
    pub name: String,
    pub access: AiAccess,
    pub tab: AiTab,
}

/// One tab's state for the interface.
#[derive(Debug, Clone, Serialize)]
pub struct TabStatus {
    pub session_id: String,
    /// "approval" | "asking" | "running" | "active"
    pub state: &'static str,
    /// Assistants authorized in this session.
    pub ais: Vec<TabAi>,
    /// This is the terminal of that assistant (on `user_session`'s connection).
    pub terminal_of: Option<String>,
    pub user_session: String,
}

/// The user's answer to a consent bar.
#[derive(Debug, Clone, Copy, Deserialize)]
pub struct ConsentAnswer {
    pub allow: bool,
    pub access: AiAccess,
    pub tab: AiTab,
    /// "Never for this host": saved as Forbidden for this assistant.
    #[serde(default)]
    pub never: bool,
}

pub struct AiHub {
    me: OnceLock<Weak<AppState>>,
    hub: Mutex<Hub>,
    enabled: AtomicBool,
    listener: Mutex<Option<tokio::task::AbortHandle>>,
    listen_error: Mutex<Option<String>>,
    /// Connection tasks (aborted when assistants are turned off, or one is removed).
    conns: Mutex<HashMap<u64, tokio::task::AbortHandle>>,
    next: AtomicU64,
    /// One terminal opened (or made root) at a time.
    open_lock: tokio::sync::Mutex<()>,
    /// One connection opened for an assistant at a time.
    open_conn: tokio::sync::Mutex<()>,
    /// The connection an assistant asked for (one at a time), and whether its flow ended in the
    /// main window (connected or not).
    open_req: Mutex<Option<(u64, bool)>>,
    /// An "ai-state" event is scheduled (see `changed`).
    emit_pending: AtomicBool,
}

impl Default for AiHub {
    fn default() -> Self {
        AiHub {
            me: OnceLock::new(),
            hub: Mutex::new(Hub::default()),
            enabled: AtomicBool::new(false),
            listener: Mutex::new(None),
            listen_error: Mutex::new(None),
            conns: Mutex::new(HashMap::new()),
            next: AtomicU64::new(1),
            open_lock: tokio::sync::Mutex::new(()),
            open_conn: tokio::sync::Mutex::new(()),
            open_req: Mutex::new(None),
            emit_pending: AtomicBool::new(false),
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

/// The session's name without its account ("alice@web01" -> "web01"): all an assistant is told
/// before the user authorizes it there.
pub(crate) fn tab_name(s: &Session) -> String {
    let user = s.summary().user;
    let name = s.title.strip_prefix(user.as_str()).and_then(|t| t.strip_prefix('@')).unwrap_or(&s.title);
    screen::clean_display(name, 120)
}

/// The assistant's mark in shell history ("Claude Code" -> "claude-code"): only [a-z0-9-], so it
/// is safe after `:` and `#` in any shell.
pub(crate) fn history_mark(name: &str) -> String {
    let mut out = String::new();
    for c in name.chars().flat_map(char::to_lowercase) {
        if c.is_ascii_alphanumeric() {
            out.push(c);
        } else if !out.is_empty() && !out.ends_with('-') {
            out.push('-');
        }
        if out.len() >= 24 {
            break;
        }
    }
    let out = out.trim_matches('-').to_string();
    if out.is_empty() {
        "ai".into()
    } else {
        out
    }
}

/// A registration key compared in constant time (for keys of the same length).
pub(crate) fn same_key(a: &str, b: &str) -> bool {
    a.len() == b.len() && a.len() >= 32 && a.bytes().zip(b.bytes()).fold(0u8, |d, (x, y)| d | (x ^ y)) == 0
}

impl AiHub {
    /// Called once at start with the app state (the listener and connection tasks need it).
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

    /// Tell the windows that the assistants' state changed (no data in the event: any window may
    /// listen; they ask with `ai_status`). Changes within 50 ms make one event (a tool call
    /// changes it several times, and each event makes every window ask again).
    fn changed(&self) {
        if self.emit_pending.swap(true, Ordering::SeqCst) {
            return;
        }
        let Some(st) = self.app() else {
            self.emit_pending.store(false, Ordering::SeqCst);
            return;
        };
        let Ok(rt) = tokio::runtime::Handle::try_current() else {
            self.emit_pending.store(false, Ordering::SeqCst);
            if let Some(app) = st.app.get() {
                let _ = app.emit("ai-state", ());
            }
            return;
        };
        rt.spawn(async move {
            tokio::time::sleep(Duration::from_millis(50)).await;
            st.ai.emit_pending.store(false, Ordering::SeqCst);
            if let Some(app) = st.app.get() {
                let _ = app.emit("ai-state", ());
            }
        });
    }

    /// A bar above `on` waits for the user: its window flashes if it is not focused.
    fn attention(&self, on: &Session) {
        if let Some(st) = self.app() {
            st.attention(Some(&on.id));
        }
    }

    pub fn enabled(&self) -> bool {
        self.enabled.load(Ordering::SeqCst)
    }

    /// Start or stop listening (while an assistant is registered and On, `State::ai_wanted`).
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
                ss.cancel_asks(None, Consent::Withdrawn);
                ss.grants.clear();
                ss.denied.clear();
            }
            drop(hub);
            self.changed();
        }
    }

    /// An assistant's request for a connection starts; it ends when the guard is dropped.
    pub(crate) fn open_request(&self) -> OpenRequest<'_> {
        let id = self.new_id();
        *lock(&self.open_req) = Some((id, false));
        OpenRequest { hub: self, id }
    }

    /// The main window's flow for a connection an assistant asked for ended.
    pub fn open_done(&self, id: u64) {
        if let Some((_, done)) = lock(&self.open_req).as_mut().filter(|(x, _)| *x == id) {
            *done = true;
        }
    }

    fn set_listen_error(&self, e: Option<String>) {
        *lock(&self.listen_error) = e;
    }

    /// Whether assistants can connect now, and why not.
    pub fn listening(&self) -> (bool, Option<String>) {
        let running = lock(&self.listener).as_ref().is_some_and(|h| !h.is_finished());
        (self.enabled() && running, lock(&self.listen_error).clone())
    }

    fn add_conn(&self, id: u64, h: tokio::task::AbortHandle) {
        lock(&self.conns).insert(id, h);
    }

    /// A connection proved it belongs to the registered assistant `ai`.
    pub(crate) fn register_client(&self, conn: u64, ai: &str, name: &str, declared: &str) {
        self.hub().clients.insert(conn, ClientInfo { ai: ai.into(), name: name.into(), declared: declared.into() });
        self.changed();
    }

    /// A registered assistant was renamed: the next bars use the new name (open terminals keep
    /// their tab title).
    pub fn rename_ai(&self, ai: &str, name: &str) {
        for c in self.hub().clients.values_mut().filter(|c| c.ai == ai) {
            c.name = name.into();
        }
        self.changed();
    }

    /// The registration a connection belongs to: (id, name).
    fn client(&self, conn: u64) -> Option<(String, String)> {
        self.hub().clients.get(&conn).map(|c| (c.ai.clone(), c.name.clone()))
    }

    /// A connection ended: its authorizations and pending requests end.
    fn client_gone(&self, conn: u64) {
        lock(&self.conns).remove(&conn);
        let mut hub = self.hub();
        hub.clients.remove(&conn);
        for ss in hub.sessions.values_mut() {
            ss.grants.remove(&conn);
            ss.denied.remove(&conn);
            ss.seen.retain(|(c, _), _| *c != conn);
            if ss.consent.as_ref().is_some_and(|a| a.client == conn) {
                if let Some(a) = ss.consent.take() {
                    a.clear();
                }
            }
            ss.approvals.retain(|a| {
                if a.client == conn {
                    a.clear();
                }
                a.client != conn
            });
        }
        drop(hub);
        self.changed();
    }

    /// A backup was restored (assistants and their keys replaced): every connection ends now,
    /// and each assistant authenticates again with the key it has now.
    pub fn disconnect_all(&self) {
        let conns: Vec<u64> = self.hub().clients.keys().copied().collect();
        for c in conns {
            if let Some(h) = lock(&self.conns).remove(&c) {
                h.abort();
            }
            self.client_gone(c);
        }
    }

    /// An assistant was turned off, removed or given a new key: its connections end now.
    pub fn disconnect_ai(&self, ai: &str) {
        let conns = self.hub().conns_of(ai);
        for c in conns {
            if let Some(h) = lock(&self.conns).remove(&c) {
                h.abort();
            }
            self.client_gone(c);
        }
    }

    /// The connection's authorization for `sess`, asking the user if there is none yet (for at
    /// most `limit`).
    pub(crate) async fn consent(&self, client: u64, sess: &Arc<Session>, cfg: AiConfig, limit: Duration) -> Result<Grant, String> {
        let title = screen::clean_display(&sess.title, 120);
        let rx = {
            let mut hub = self.hub();
            let Some(info) = hub.clients.get(&client).cloned() else { return Err("This connection is no longer known to Cernux: call again.".into()) };
            let ss = hub.sessions.entry(sess.id.clone()).or_default();
            if let Some(g) = ss.grants.get(&client) {
                return Ok(g.with_host(cfg));
            }
            if ss.denied.contains(&client) {
                return Err(DENIED.into());
            }
            // The host's settings for this assistant are decided: no question.
            if matches!(cfg.access, AiAccess::Approve | AiAccess::Free) && !ss.ask_again.contains(&info.ai) {
                let g = Grant { access: cfg.access, tab: cfg.tab, since: sess.total() };
                ss.grant(client, &info.ai, g);
                drop(hub);
                self.changed();
                return Ok(g);
            }
            match &ss.consent {
                Some(a) if a.client == client => a.tx.subscribe(),
                Some(_) => return Err("Another AI assistant is waiting for the user's authorization on this tab: try again later.".into()),
                None => {
                    if sess.ai_ui().is_some() {
                        return Err("Cernux is already asking the user something on this tab: try again shortly.".into());
                    }
                    let id = self.new_id();
                    let access = if cfg.access == AiAccess::Free { AiAccess::Free } else { AiAccess::Approve };
                    let (tx, rx) = watch::channel(None);
                    sess.set_ai_ui(Some(AiUi::Consent {
                        id,
                        ai: info.name.clone(),
                        client: info.declared.clone(),
                        title: title.clone(),
                        account: account(sess),
                        access,
                        tab: cfg.tab,
                    }));
                    ss.consent = Some(Ask { id, client, ai: info.ai, created: Instant::now(), on: sess.clone(), tx });
                    rx
                }
            }
        };
        self.changed();
        self.attention(sess);
        match wait(rx, limit).await {
            // The user's answer replaces the host's settings (saved by the command): the settings
            // read before asking are stale.
            Waited::Answer(Consent::Allow(g)) => Ok(g),
            Waited::Answer(Consent::Deny) => Err(DENIED.into()),
            Waited::Answer(Consent::Withdrawn) | Waited::Gone => Err("The request was withdrawn in Cernux (stopped, revoked or locked).".into()),
            Waited::Timeout => Err(format!(
                "Waiting for the user's authorization in Cernux (the bar above the \"{title}\" tab). Tell the user, then call again to keep waiting."
            )),
        }
    }

    /// Ask the user to approve something above the terminal `on`; `make` builds the bar from its
    /// id and the assistant's name. Removed from the screen when the call gives up waiting, after
    /// `limit`.
    pub(crate) async fn approve(&self, client: u64, user_sid: &str, on: &Arc<Session>, limit: Duration, make: impl FnOnce(u64, String) -> AiUi) -> Result<(), String> {
        let (rx, id) = {
            let mut hub = self.hub();
            let Some(info) = hub.clients.get(&client).cloned() else { return Err("This connection is no longer known to Cernux: call again.".into()) };
            let ss = hub.sessions.entry(user_sid.to_string()).or_default();
            if ss.approvals.iter().any(|a| a.on.id == on.id) || on.ai_ui().is_some() {
                return Err("Another request is waiting for the user's answer in Cernux: wait for it, then try again.".into());
            }
            let id = self.new_id();
            let (tx, rx) = watch::channel(None);
            on.set_ai_ui(Some(make(id, info.name)));
            ss.approvals.push(Ask { id, client, ai: info.ai, created: Instant::now(), on: on.clone(), tx });
            (rx, id)
        };
        self.changed();
        self.attention(on);
        let _guard = PendingApproval { hub: self, user_sid, id };
        match wait(rx, limit).await {
            Waited::Answer(true) => Ok(()),
            Waited::Answer(false) => Err("The user did not approve it in Cernux: nothing was sent.".into()),
            Waited::Gone => Err("The request was withdrawn in Cernux: nothing was sent.".into()),
            Waited::Timeout => Err("No answer in Cernux in time: nothing was sent. Ask the user to watch for the approval bar, then try again.".into()),
        }
    }

    /// The user's answer to a consent bar. Returns what to save in the host's settings for that
    /// assistant: (assistant id, settings).
    pub fn answer_consent(&self, bar_session: &str, id: u64, ans: ConsentAnswer) -> AppResult<Option<(String, AiConfig)>> {
        if ans.allow && !matches!(ans.access, AiAccess::Approve | AiAccess::Free) {
            return Err(AppError::invalid("Choose how the assistant's commands run."));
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
            ss.grant(a.client, &a.ai, g);
            ss.denied.remove(&a.client);
            if ss.ask_again.remove(&a.ai) {
                if let Some(t) = ss.terms.get_mut(&a.ai) {
                    t.base = t.term.total();
                }
            }
            let _ = a.tx.send(Some(Consent::Allow(g)));
            Some((a.ai.clone(), AiConfig { access: ans.access, tab: ans.tab, root: false }))
        } else {
            ss.denied.insert(a.client);
            let _ = a.tx.send(Some(Consent::Deny));
            ans.never.then(|| (a.ai.clone(), AiConfig { access: AiAccess::Forbidden, tab: AiTab::None, root: false }))
        };
        if let Some((ai, _)) = save.as_ref().filter(|(_, c)| c.access == AiAccess::Forbidden) {
            let mine = hub.conns_of(ai);
            if let Some(ss) = hub.sessions.get_mut(bar_session) {
                ss.grants.retain(|c, _| !mine.contains(c));
                ss.cancel_asks(Some(ai), Consent::Deny);
            }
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
            .find(|s| s.approvals.iter().any(|a| a.id == id && a.on.id == bar_session))
            .ok_or_else(|| AppError::NotFound("request".into()))?;
        let i = ss.approvals.iter().position(|a| a.id == id).ok_or_else(|| AppError::NotFound("request".into()))?;
        if run && ss.approvals[i].created.elapsed() < MIN_ANSWER_DELAY {
            return Err(AppError::invalid("Read the request first."));
        }
        let a = ss.approvals.remove(i);
        a.clear();
        let _ = a.tx.send(Some(run));
        drop(hub);
        self.changed();
        Ok(())
    }

    /// The user session a tab belongs to (an assistant's terminal's is its parent), and the
    /// assistant whose terminal it is.
    fn tab_of(&self, st: &AppState, sid: &str) -> (String, Option<String>) {
        let user = match st.sessions.get(sid) {
            Ok(s) => s.parent.as_ref().map(|p| p.id.clone()).unwrap_or_else(|| sid.to_string()),
            Err(_) => sid.to_string(),
        };
        if user == sid {
            return (user, None);
        }
        let ai = self.hub().sessions.get(&user).and_then(|ss| ss.terms.iter().find(|(_, t)| t.term.id == sid).map(|(k, _)| k.clone()));
        (user, ai)
    }

    /// "Stop": refuse what is asked now and interrupt what runs (Ctrl+C): in an assistant's
    /// terminal, that assistant's; in the user's tab, every assistant's in this session.
    pub async fn stop(&self, st: &AppState, sid: &str) {
        let (user_sid, only) = self.tab_of(st, sid);
        let (terms, user) = {
            let mut hub = self.hub();
            let Some(ss) = hub.sessions.get_mut(&user_sid) else { return };
            ss.cancel_asks(only.as_deref(), Consent::Withdrawn);
            let mut terms = Vec::new();
            for (ai, t) in ss.terms.iter_mut() {
                if only.as_ref().is_some_and(|o| o != ai) {
                    continue;
                }
                if let Some(j) = t.job.as_mut().filter(|j| !j.finished()) {
                    j.interrupted = true;
                    terms.push(t.term.clone());
                }
            }
            let user = match (&ss.writing, &only) {
                (Some(w), Some(o)) if w != o => false,
                (Some(_), _) => {
                    ss.writing = None;
                    true
                }
                (None, _) => false,
            };
            (terms, user)
        };
        for t in terms {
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

    /// "Revoke": the assistant of this terminal (or, from the user's tab, every assistant) loses
    /// this session (the user is asked again next time, whatever the host's settings).
    pub fn revoke(&self, st: &AppState, sid: &str) {
        let (user_sid, only) = self.tab_of(st, sid);
        {
            let mut hub = self.hub();
            let mine = only.as_ref().map(|ai| hub.conns_of(ai));
            let Some(ss) = hub.sessions.get_mut(&user_sid) else { return };
            match &only {
                Some(ai) => {
                    ss.ask_again.insert(ai.clone());
                }
                None => ss.ask_all_again(),
            }
            ss.cancel_asks(only.as_deref(), Consent::Withdrawn);
            match mine {
                Some(m) => {
                    ss.grants.retain(|c, _| !m.contains(c));
                    ss.denied.retain(|c| !m.contains(c));
                }
                None => {
                    ss.grants.clear();
                    ss.denied.clear();
                }
            }
        }
        self.changed();
    }

    /// The app locks: pending requests end; authorizations too when `revoke` (as "Revoke" does:
    /// the user is asked again, also on hosts already decided).
    pub fn on_lock(&self, revoke: bool) {
        let mut hub = self.hub();
        for ss in hub.sessions.values_mut() {
            ss.cancel_asks(None, Consent::Withdrawn);
            ss.writing = None;
            if revoke {
                ss.ask_all_again();
                ss.grants.clear();
                ss.denied.clear();
            }
        }
        drop(hub);
        self.changed();
    }

    /// The session `new` goes on in the place of `old`, whose connection dropped (D50): what the
    /// user revoked or refused there stays so.
    pub fn session_continues(&self, old: &str, new: &str) {
        let mut hub = self.hub();
        let Some((ask, denied)) = hub.sessions.get(old).map(|ss| (ss.ask_again.clone(), ss.denied.clone())) else { return };
        if ask.is_empty() && denied.is_empty() {
            return;
        }
        let ss = hub.sessions.entry(new.to_string()).or_default();
        ss.ask_again.extend(ask);
        ss.denied.extend(denied);
    }

    /// A tab was closed.
    pub fn session_closed(&self, sid: &str) {
        let mut hub = self.hub();
        if let Some(mut ss) = hub.sessions.remove(sid) {
            ss.cancel_asks(None, Consent::Withdrawn);
        }
        for ss in hub.sessions.values_mut() {
            ss.terms.retain(|_, t| t.term.id != sid);
            ss.approvals.retain(|a| {
                if a.on.id == sid {
                    let _ = a.tx.send(Some(false));
                }
                a.on.id != sid
            });
        }
        drop(hub);
        self.changed();
    }

    /// The state of every tab (of a session that ended, only what was revoked or refused is kept,
    /// for the one that may go on in its place).
    pub fn status(&self, st: &AppState) -> Vec<TabStatus> {
        let mut hub = self.hub();
        hub.sessions.retain(|id, ss| {
            let s = st.sessions.get(id);
            if s.as_ref().is_ok_and(|s| !s.is_closed()) {
                return true;
            }
            ss.cancel_asks(None, Consent::Withdrawn);
            ss.grants.clear();
            ss.terms.clear();
            ss.writing = None;
            s.is_ok() && !(ss.ask_again.is_empty() && ss.denied.is_empty())
        });
        let clients = hub.clients.clone();
        let mut out = Vec::new();
        for (id, ss) in &hub.sessions {
            // Per assistant: its access (from its first connection's grant).
            let mut ais: Vec<(String, TabAi)> = Vec::new();
            for (conn, g) in &ss.grants {
                let Some(c) = clients.get(conn) else { continue };
                if !ais.iter().any(|(a, _)| *a == c.ai) {
                    ais.push((c.ai.clone(), TabAi { name: c.name.clone(), access: g.access, tab: g.tab }));
                }
            }
            ais.sort_by(|a, b| a.1.name.cmp(&b.1.name));
            let running = ss.writing.is_some() || ss.terms.keys().any(|ai| ss.job_running(ai));
            let state = if !ss.approvals.is_empty() {
                "approval"
            } else if ss.consent.is_some() {
                "asking"
            } else if running {
                "running"
            } else if !ais.is_empty() {
                "active"
            } else {
                continue;
            };
            out.push(TabStatus {
                session_id: id.clone(),
                state,
                ais: ais.iter().map(|(_, t)| t.clone()).collect(),
                terminal_of: None,
                user_session: id.clone(),
            });
            for (ai, t) in &ss.terms {
                if t.term.is_closed() {
                    continue;
                }
                let mine: Vec<TabAi> = ais.iter().filter(|(a, _)| a == ai).map(|(_, t)| t.clone()).collect();
                let state = if ss.approvals.iter().any(|a| a.on.id == t.term.id) {
                    "approval"
                } else if ss.job_running(ai) {
                    "running"
                } else if !mine.is_empty() {
                    "active"
                } else {
                    continue;
                };
                out.push(TabStatus { session_id: t.term.id.clone(), state, ais: mine, terminal_of: Some(t.name.clone()), user_session: id.clone() });
            }
        }
        out
    }

    // ---- state used by the tools

    fn with_sess<R>(&self, user_sid: &str, f: impl FnOnce(&mut SessState) -> R) -> R {
        let mut hub = self.hub();
        f(hub.sessions.entry(user_sid.to_string()).or_default())
    }

    /// A host's settings were saved (`subject`: its id, or "p:" and a manual connection's):
    /// assistants whose settings there changed (`(ai, now forbidden)`) lose what they were
    /// allowed in its open sessions, so the new settings apply at once: Forbidden hides the
    /// sessions; "Ask me" asks again; decided settings authorize again, as they now are, at the
    /// next call. Calls in progress stop at their next check (`tools::Call::still_allowed`).
    pub fn settings_changed(&self, st: &AppState, subject: &str, changes: &[(String, bool)]) {
        if changes.is_empty() || subject.is_empty() {
            return;
        }
        for s in st.sessions.all().into_iter().filter(|s| s.parent.is_none() && s.meta.subject == subject) {
            for (ai, forbidden) in changes {
                if *forbidden {
                    self.forbid(&s.id, ai);
                } else {
                    self.withdraw(&s.id, ai);
                }
            }
        }
        self.changed();
    }

    /// The host's settings for this assistant changed: its connections lose the authorization
    /// they hold on the session, or the refusal (and a question still open is withdrawn).
    fn withdraw(&self, user_sid: &str, ai: &str) {
        let mut hub = self.hub();
        let mine = hub.conns_of(ai);
        if let Some(ss) = hub.sessions.get_mut(user_sid) {
            ss.grants.retain(|c, _| !mine.contains(c));
            ss.denied.retain(|c| !mine.contains(c));
            ss.cancel_asks(Some(ai), Consent::Withdrawn);
        }
    }

    /// The host was made Forbidden for this assistant: its connections lose the session.
    fn forbid(&self, user_sid: &str, ai: &str) {
        let mut hub = self.hub();
        let mine = hub.conns_of(ai);
        if let Some(ss) = hub.sessions.get_mut(user_sid) {
            ss.grants.retain(|c, _| !mine.contains(c));
            ss.cancel_asks(Some(ai), Consent::Deny);
        }
    }
}

/// A tool call as the MCP server runs it (integration tests).
#[cfg(test)]
pub(crate) async fn call_tool(st: &Arc<AppState>, client: u64, name: &str, args: serde_json::Value) -> (String, bool) {
    let o = tools::call(st, client, name, &args).await;
    (o.text, o.is_error)
}

/// A connection an assistant asked for, until its tool call ends (see `AiHub::open_request`).
pub(crate) struct OpenRequest<'a> {
    hub: &'a AiHub,
    pub id: u64,
}

impl OpenRequest<'_> {
    pub fn flow_ended(&self) -> bool {
        matches!(*lock(&self.hub.open_req), Some((id, true)) if id == self.id)
    }
}

impl Drop for OpenRequest<'_> {
    fn drop(&mut self) {
        lock(&self.hub.open_req).take_if(|(id, _)| *id == self.id);
    }
}

/// Removes an approval request nobody waits for any more (the tool call ended or was cancelled).
struct PendingApproval<'a> {
    hub: &'a AiHub,
    user_sid: &'a str,
    id: u64,
}

impl Drop for PendingApproval<'_> {
    fn drop(&mut self) {
        let removed = {
            let mut hub = self.hub.hub();
            match hub.sessions.get_mut(self.user_sid) {
                Some(ss) => match ss.approvals.iter().position(|a| a.id == self.id) {
                    Some(i) => {
                        ss.approvals.remove(i).clear();
                        true
                    }
                    None => false,
                },
                None => false,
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
        let g = Grant { access: AiAccess::Free, tab: AiTab::ReadWrite, since: 0 };
        assert_eq!(g.with_host(AiConfig::default()), g, "a host still undecided");
        let h = g.with_host(AiConfig { access: AiAccess::Approve, tab: AiTab::Read, root: false });
        assert_eq!((h.access, h.tab), (AiAccess::Approve, AiTab::Read));
        // A host changed to more permissive settings does not widen an existing grant.
        let g = Grant { access: AiAccess::Approve, tab: AiTab::None, since: 0 };
        let h = g.with_host(AiConfig { access: AiAccess::Free, tab: AiTab::ReadWrite, root: false });
        assert_eq!((h.access, h.tab), (AiAccess::Approve, AiTab::None));
    }

    #[test]
    fn revoked_access_is_asked_again_after_a_lock_and_in_the_session_that_goes_on() {
        let hub = AiHub::default();
        let g = Grant { access: AiAccess::Free, tab: AiTab::None, since: 0 };
        hub.with_sess("s1", |ss| {
            ss.grant(1, "ai-a", g);
            // Its program disconnected before the lock: still asked about.
            ss.grant(2, "ai-b", g);
            ss.grants.remove(&2);
            ss.denied.insert(3);
        });
        hub.on_lock(false);
        assert!(hub.with_sess("s1", |ss| ss.ask_again.is_empty() && ss.grants.len() == 1), "the setting is off");
        hub.session_continues("s1", "s2");
        assert!(hub.with_sess("s2", |ss| ss.ask_again.is_empty() && ss.grants.is_empty() && ss.denied.contains(&3)));
        hub.on_lock(true);
        assert!(hub.with_sess("s1", |ss| ss.grants.is_empty() && ss.ask_again.contains("ai-a") && ss.ask_again.contains("ai-b")));
        hub.session_continues("s1", "s3");
        assert!(hub.with_sess("s3", |ss| ss.ask_again.len() == 2 && ss.grants.is_empty()));
        hub.session_continues("unknown", "s4");
        assert!(!hub.hub().sessions.contains_key("s4"));
    }

    #[test]
    fn only_the_current_connection_request_is_tracked() {
        let hub = AiHub::default();
        let first = hub.open_request();
        let id = first.id;
        hub.open_done(id + 100);
        assert!(!first.flow_ended());
        hub.open_done(id);
        assert!(first.flow_ended());
        drop(first);
        // Told again after the call ended: nothing is kept, and the next request is not affected.
        hub.open_done(id);
        assert!(lock(&hub.open_req).is_none());
        assert!(!hub.open_request().flow_ended());
    }

    #[test]
    fn history_marks_and_keys() {
        assert_eq!(history_mark("Claude Code"), "claude-code");
        assert_eq!(history_mark("  Cursor (work) "), "cursor-work");
        assert_eq!(history_mark("$(rm -rf /); `x`"), "rm-rf-x");
        assert_eq!(history_mark("Ação"), "a-o");
        assert_eq!(history_mark("!!!"), "ai");
        assert!(history_mark(&"x".repeat(100)).len() <= 24);
        let k = "a".repeat(64);
        assert!(same_key(&k, &k.clone()));
        assert!(!same_key(&k, &"b".repeat(64)));
        assert!(!same_key(&k, &k[..63]));
        assert!(!same_key("", ""), "an empty key never matches");
    }
}
