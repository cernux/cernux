//! SSH session manager (spec §6). The backend owns every session; windows only
//! attach to a session's output stream, so detaching a tab into another window (or
//! locking the app) never interrupts the SSH connection.

pub mod connect;
pub mod foreground;
pub mod legacy_pem;
mod modes;
pub mod passphrase;
pub mod sudo;
#[cfg(test)]
mod it_tests;

use std::collections::{HashMap, VecDeque};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use russh::client::{Handle, Msg};
use russh::{ChannelMsg, ChannelReadHalf, ChannelWriteHalf, Disconnect};
use serde::Serialize;
use tauri::ipc::Channel;
use tokio::sync::{mpsc, Mutex as AsyncMutex};
use zeroize::{Zeroize, Zeroizing};

use crate::error::{AppError, AppResult};

/// In-memory scrollback per session (never written to disk).
const SCROLLBACK_BYTES: usize = 2 * 1024 * 1024;
/// Flow control: a view with more than this many bytes it has not processed yet (acknowledged
/// with `session_ack`) gets no more output; below `ACK_LOW` it gets the end of the scrollback at
/// once. Reading from the server never waits for a view: on a shared connection that would stall
/// every channel (the assistants' terminals, SFTP).
const ACK_HIGH: usize = 1024 * 1024;
const ACK_LOW: usize = 256 * 1024;
/// Lines replayed to a view (attach, catching up): what xterm.js keeps, and a screen.
const REPLAY_LINES: usize = 5000 + 300;
/// Output read from the server and shown at once (one message to the view).
const BATCH_BYTES: usize = 64 * 1024;
/// Input to a server that stopped reading (no SSH window space) fails instead of hanging.
const SEND_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(15);
const CLOSE_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(5);

#[derive(Debug, Clone, Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum TermEvent {
    /// Live terminal output (UTF-8 decoded incrementally on the backend). `n`: bytes to
    /// acknowledge with `session_ack` once the view has processed it (flow control).
    Data { data: String, n: u32 },
    /// Scrollback replayed on attach. The view must not answer terminal queries found in it
    /// (they were answered when they happened) and does not acknowledge it. It begins with the
    /// terminal modes of that point. `redraw`: a full-screen program is shown and its start is
    /// before the replayed part: the view asks it to draw everything again.
    Replay { data: String, redraw: bool },
    /// The view fell too far behind heavy output: it is cleared and shows the end of it
    /// (written like a replay).
    Resync { data: String, redraw: bool },
    /// `lost`: the connection ended under a shell that did not end by itself (dropped, the server
    /// went down or rebooted), seen as it happened: the view may connect again by itself (D50).
    /// Always false for a session that had already ended when the view attached.
    Closed { reason: String, lost: bool },
    /// The app was locked: the view must hide the terminal and detach.
    Locked,
    /// "Become root" bar above the terminal (None: no bar).
    Sudo { ui: Option<SudoUi> },
    /// An AI assistant's consent or approval bar above the terminal (None: no bar), D43.
    Ai { ui: Option<crate::ai::AiUi> },
}

/// What the "Become root" bar shows (D42).
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum SudoUi {
    /// sudo/su waits for a password that Cernux does not send by itself: the user types it or
    /// chooses a password-manager entry (typed only on that click).
    NeedsPassword { command: String, for_user: Option<String> },
    /// The root shell opened with this entry, chosen by the user: remember it for this host?
    Remember { command: String, provider_id: String, credential_ref: String, title: String },
}

/// An entry the user typed into the pending one-time sudo prompt (reference only).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TypedEntry {
    pub provider_id: String,
    pub credential_ref: String,
    pub title: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct SessionInfo {
    pub id: String,
    pub title: String,
    pub closed: bool,
    pub window: Option<String>,
    pub summary: ConnSummary,
    pub subject: String,
    /// AI assistant's terminal (D43): the user session whose connection it uses.
    pub ai_of: Option<String>,
}

/// What was used to open the session (shown in the UI). Never contains secrets.
#[derive(Debug, Clone, Serialize, Default)]
pub struct ConnSummary {
    pub user: String,
    pub address: String,
    pub port: u16,
    /// e.g. "Password from KeePassXC entry \"web01\"" / "SSH key ~/.ssh/id_ed25519".
    pub login: String,
    /// e.g. "Key passphrase from Vaultwarden entry \"...\"".
    pub detail: Option<String>,
    /// e.g. "ssh-ed25519 SHA256:... (trusted since 2026-11-27)".
    pub host_key: String,
    pub sudo: Option<String>,
    /// Root shell started by "Become root" and not left yet (tab badge).
    pub elevated: bool,
    pub connected_at: u64,
}

/// Incremental UTF-8 decoder that never splits multi-byte characters.
#[derive(Default)]
pub struct Utf8Stream {
    pending: Vec<u8>,
}

impl Utf8Stream {
    pub fn push(&mut self, data: &[u8]) -> String {
        // Most output is whole characters: decoded straight from it, without a copy.
        if self.pending.is_empty() {
            if let Ok(s) = std::str::from_utf8(data) {
                return s.to_string();
            }
        }
        self.pending.extend_from_slice(data);
        let mut out = String::with_capacity(self.pending.len());
        // Walk with an index and drain once at the end (draining per invalid sequence was
        // quadratic on binary output).
        let mut start = 0;
        loop {
            match std::str::from_utf8(&self.pending[start..]) {
                Ok(s) => {
                    out.push_str(s);
                    start = self.pending.len();
                    break;
                }
                Err(e) => {
                    let valid = e.valid_up_to();
                    out.push_str(std::str::from_utf8(&self.pending[start..start + valid]).unwrap_or_default());
                    match e.error_len() {
                        // Incomplete character at the end: keep it for the next chunk.
                        None => {
                            start += valid;
                            break;
                        }
                        Some(len) => {
                            out.push('\u{fffd}');
                            start += valid + len;
                        }
                    }
                }
            }
        }
        self.pending.drain(..start);
        out
    }
}

/// Signals from the output reader to a running elevation flow.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SudoSignal {
    /// sudo's one-time prompt appeared.
    PromptSeen,
    /// The elevation command ended (failure, or later the user leaving the root shell).
    Ended,
}

pub struct SudoWatch {
    pub prompt_marker: Option<Vec<u8>>,
    pub start_marker: Vec<u8>,
    pub end_marker: Vec<u8>,
    /// The start marker arrived: OSC sequences reach Cernux (nothing such as tmux or screen
    /// drops them), so the end marker can be relied upon.
    pub start_seen: bool,
    tail: Vec<u8>,
    pub tx: mpsc::UnboundedSender<SudoSignal>,
}

impl SudoWatch {
    pub fn new(prompt_marker: Option<Vec<u8>>, start_marker: Vec<u8>, end_marker: Vec<u8>, tx: mpsc::UnboundedSender<SudoSignal>) -> Self {
        SudoWatch { prompt_marker, start_marker, end_marker, start_seen: false, tail: Vec::new(), tx }
    }

    /// Scan output (handles markers split across chunks). Returns whether the end marker was
    /// seen.
    pub fn feed(&mut self, data: &[u8]) -> bool {
        let tail = std::mem::take(&mut self.tail);
        // Only matches that end in the new data count: a marker entirely inside the kept tail
        // was already reported by the previous call.
        let count = |needle: &[u8]| new_matches(&tail, data, needle);
        if let Some(pm) = &self.prompt_marker {
            for _ in 0..count(pm) {
                let _ = self.tx.send(SudoSignal::PromptSeen);
            }
        }
        if count(&self.start_marker) > 0 {
            self.start_seen = true;
        }
        let ended = count(&self.end_marker) > 0;
        if ended {
            let _ = self.tx.send(SudoSignal::Ended);
        }
        // Keep enough to find a marker split across chunks.
        let pm_len = self.prompt_marker.as_ref().map_or(0, Vec::len);
        let keep = pm_len.max(self.end_marker.len()).max(self.start_marker.len()).saturating_sub(1);
        self.tail = keep_tail(tail, data, keep);
        ended
    }
}

/// Occurrences of `needle` that end in `data`, `tail` being the end of the previous chunk (one
/// entirely inside `tail` was counted then). The chunk is not copied.
pub(crate) fn new_matches(tail: &[u8], data: &[u8], needle: &[u8]) -> usize {
    if needle.is_empty() {
        return 0;
    }
    let mut n = memchr::memmem::find_iter(data, needle).count();
    if !tail.is_empty() && needle.len() > 1 {
        let mut edge = tail.to_vec();
        edge.extend_from_slice(&data[..data.len().min(needle.len() - 1)]);
        n += memchr::memmem::find_iter(&edge, needle).filter(|&i| i < tail.len() && i + needle.len() > tail.len()).count();
    }
    n
}

/// The last `keep` bytes of `tail` followed by `data`.
pub(crate) fn keep_tail(mut tail: Vec<u8>, data: &[u8], keep: usize) -> Vec<u8> {
    if data.len() >= keep {
        return data[data.len() - keep..].to_vec();
    }
    tail.extend_from_slice(data);
    let cut = tail.len().saturating_sub(keep);
    tail.drain(..cut);
    tail
}

struct Shared {
    /// While Some, output is retained instead of displayed (sudo flow).
    hold: Option<Vec<u8>>,
    /// The retained output is the echo of an AI assistant's command: shown as soon as it is
    /// whole, with the command alone in its place (D43).
    echo: Option<crate::ai::EchoSwap>,
    last_output: std::time::Instant,
    summary: ConnSummary,
    scrollback: VecDeque<u8>,
    attached: Option<(Channel<TermEvent>, String)>,
    decoder: Utf8Stream,
    closed: Option<String>,
    /// Cernux itself is ending it (tab closed, lock): not a lost connection.
    closing: bool,
    /// Elevation flow, then (after a root shell started) watching for the user leaving it.
    sudo: Option<SudoWatch>,
    /// Bytes sent to the view and not acknowledged yet (flow control).
    unacked: usize,
    /// The view fell behind: no output is sent to it until it caught up (see `Session::ack`).
    lagging: bool,
    /// The scrollback lost its beginning (a replay then starts at a line boundary).
    trimmed: bool,
    /// A sudo flow is waiting for its prompt: user input is held back (it would answer the
    /// prompt or end sudo while the password is being fetched); Ctrl+C / Ctrl+D go through and
    /// cancel the automatic answer.
    sudo_input: Option<SudoInput>,
    /// "Become root" bar shown above the terminal (D42).
    sudo_ui: Option<SudoUi>,
    /// Entry the user typed into the pending one-time sudo prompt (offered for remembering
    /// once the root shell opens).
    sudo_typed: Option<TypedEntry>,
    /// Bytes ever added to the scrollback (positions for AI assistants' reads, D43).
    total: u64,
    /// The terminal's modes now, and at the first byte of the scrollback.
    modes: modes::Modes,
    first_modes: modes::Modes,
    /// An AI assistant is typing in this terminal: the user's keys are held back (Ctrl+C goes through and
    /// ends it), D43.
    input_hold: bool,
    /// The user typed on the command line since the last Enter / Ctrl+C / Ctrl+U (an assistant never
    /// types after the user's own text), D43.
    line_dirty: bool,
    /// "Become root" in this open tab was asked for (claimed before its first wait, so two
    /// requests cannot both start).
    elevating: bool,
    /// An AI assistant's consent or approval bar (D43).
    ai_ui: Option<crate::ai::AiUi>,
    /// The terminal's height in rows (as last asked of the server; 0: not known).
    rows: u32,
}

/// Why the server did not open a channel, for the user (a refusal says why).
pub(crate) fn channel_error(e: &russh::Error) -> String {
    use russh::ChannelOpenFailure as F;
    match e {
        russh::Error::ChannelOpenFailure(F::ResourceShortage) => "the server has no room for another one (its MaxSessions limit).".into(),
        russh::Error::ChannelOpenFailure(F::AdministrativelyProhibited) => "the server does not allow it.".into(),
        russh::Error::ChannelOpenFailure(F::Other { reason, .. }) if !reason.trim().is_empty() => {
            let reason: String = reason.chars().filter(|c| !c.is_control()).take(200).collect();
            format!("the server refused it ({}).", reason.trim())
        }
        russh::Error::ChannelOpenFailure(_) => "the server refused it.".into(),
        russh::Error::Disconnect | russh::Error::SendError => "the connection was closed.".into(),
        e => e.to_string(),
    }
}

/// What a dropped session showed (`Session::history`), carried into the session that connects
/// again in its place (D50). Wiped when dropped.
pub struct History {
    bytes: Zeroizing<Vec<u8>>,
    first_modes: modes::Modes,
    trimmed: bool,
}

/// See `Session::snapshot`; `end` is also the total output so far.
pub struct Snapshot {
    pub bytes: Vec<u8>,
    pub start: u64,
    pub end: u64,
    pub quiet: std::time::Duration,
    pub last_line: Option<String>,
}

/// Overwrite a scrollback no longer needed (it may show secrets), with the part of its memory
/// that older output left.
fn wipe(q: &mut VecDeque<u8>) {
    q.clear();
    q.resize(q.capacity(), 0);
    let (a, b) = q.as_mut_slices();
    a.zeroize();
    b.zeroize();
    q.clear();
}

/// Closed: what it showed does not stay in memory.
impl Drop for Shared {
    fn drop(&mut self) {
        wipe(&mut self.scrollback);
        if let Some(h) = self.hold.as_mut() {
            h.zeroize();
        }
    }
}

/// The scrollback from byte `from` to byte `to` (excluded).
fn copy_range(q: &VecDeque<u8>, from: usize, to: usize) -> Vec<u8> {
    let (a, b) = q.as_slices();
    let to = to.min(q.len());
    let from = from.min(to);
    let mut v = Vec::with_capacity(to - from);
    if from < a.len() {
        v.extend_from_slice(&a[from..to.min(a.len())]);
    }
    if to > a.len() {
        v.extend_from_slice(&b[from.saturating_sub(a.len())..to - a.len()]);
    }
    v
}

/// The scrollback from byte `from` to its end.
fn copy_from(q: &VecDeque<u8>, from: usize) -> Vec<u8> {
    let (a, b) = q.as_slices();
    let mut v = Vec::with_capacity(q.len().saturating_sub(from));
    if from < a.len() {
        v.extend_from_slice(&a[from..]);
        v.extend_from_slice(b);
    } else {
        v.extend_from_slice(&b[(from - a.len()).min(b.len())..]);
    }
    v
}

/// The last non-blank line of `out` contains `marker`.
fn last_line_has(out: &[u8], marker: &[u8]) -> bool {
    let last_line = out.rsplit(|&b| b == b'\n' || b == b'\r').find(|l| !l.iter().all(u8::is_ascii_whitespace)).unwrap_or(&[]);
    last_line.windows(marker.len()).any(|w| w == marker)
}

/// The output shown when a hidden "Become root" exchange succeeded: everything before the line
/// where our command was echoed (late login messages stay), then `prefix`, then what follows
/// the last `tag`: the rest of its line when it is sudo's prompt (or the echo, without the start
/// marker), or the rest of the output when it is the start marker's.
fn cut_exchange(held: &[u8], tag: &[u8], prefix: &[u8]) -> Vec<u8> {
    let find_last = |what: &[u8]| held.windows(what.len()).rposition(|w| w == what);
    let first = held.windows(tag.len()).position(|w| w == tag);
    let (Some(first), Some(mut last)) = (first, find_last(tag)) else { return held.to_vec() };
    // A shell that puts each command in the window title (a DEBUG trap) repeats our sudo command,
    // tag included, after the start marker. Without a prompt of sudo, what follows that title is
    // the root shell's; with one, the prompt is what counts.
    let start = find_last(&[tag, sudo::START_MARKER_END].concat());
    let prompt = find_last(&[b"SSHC%", tag, b"%"].concat());
    let mut title_end = None;
    if let Some(start) = start.filter(|&s| s < last) {
        match prompt.filter(|&p| p > start) {
            Some(p) => last = p + b"SSHC%".len(),
            None => {
                let rest = &held[last..];
                let end = rest.iter().position(|&b| b == 0x07).map(|i| i + 1);
                let st = rest.windows(2).position(|w| w == b"\x1b\\").map(|i| i + 2);
                title_end = end.into_iter().chain(st).min().map(|i| last + i);
                last = if title_end.is_some() { last } else { start };
            }
        }
    }
    let line_start = held[..first].iter().rposition(|&b| b == b'\n').map_or(0, |i| i + 1);
    let after = last + tag.len();
    // sudo did not ask (NOPASSWD, cached credentials): the last tag is the start marker's, printed
    // without a line break right before sudo ran, and the root shell's prompt follows it on the
    // same line (cutting to the end of that line left the terminal without a prompt).
    let line_end = if let Some(end) = title_end {
        end
    } else if held[after..].starts_with(sudo::START_MARKER_END) {
        after + sudo::START_MARKER_END.len()
    } else {
        held[after..].iter().position(|&b| b == b'\n').map_or(held.len(), |i| after + i + 1)
    };
    let mut v = held[..line_start].to_vec();
    v.extend_from_slice(prefix);
    v.extend_from_slice(&held[line_end..]);
    v
}

impl Shared {
    fn new(summary: ConnSummary) -> Self {
        Shared {
            hold: None,
            echo: None,
            last_output: std::time::Instant::now(),
            summary,
            scrollback: VecDeque::new(),
            attached: None,
            decoder: Utf8Stream::default(),
            closed: None,
            closing: false,
            sudo: None,
            unacked: 0,
            lagging: false,
            trimmed: false,
            sudo_input: None,
            sudo_ui: None,
            sudo_typed: None,
            total: 0,
            modes: modes::Modes::default(),
            first_modes: modes::Modes::default(),
            input_hold: false,
            line_dirty: false,
            elevating: false,
            ai_ui: None,
            rows: 0,
        }
    }

    /// A session's state that starts with `h` (a dropped session's output, from the same point:
    /// its modes there, its trimmed start), D50.
    fn after(summary: ConnSummary, h: History) -> Self {
        let mut sh = Shared::new(summary);
        sh.first_modes = h.first_modes.clone();
        sh.modes = h.first_modes;
        sh.trimmed = h.trimmed;
        Session::display(&mut sh, &h.bytes, false);
        sh
    }

    /// See `Session::history`.
    fn history(&self) -> Option<History> {
        let reason = self.closed.as_ref()?;
        let mut bytes = Zeroizing::new(Vec::with_capacity(self.scrollback.len() + 256));
        bytes.extend(self.scrollback.iter().copied());
        // A sequence cut by the end is abandoned (CAN), whatever it left switched on is switched
        // off and the rest reset (DECSTR: colours, character set, origin...): the new shell starts
        // as in a new terminal, below the old output. Then how it ended, as the view showed it.
        bytes.push(0x18);
        bytes.extend_from_slice(self.modes.leave().as_bytes());
        bytes.extend_from_slice(format!("\x1b[!p\r\n\x1b[2m[{reason}]\x1b[0m\r\n").as_bytes());
        Some(History { bytes, first_modes: self.first_modes.clone(), trimmed: self.trimmed })
    }

    /// See `Session::output_since_concealed`.
    fn output_since(&self, from: u64, max: usize) -> (Vec<u8>, u64, u64) {
        let first = self.total - self.scrollback.len() as u64;
        let start = from.max(first).max(self.total.saturating_sub(max as u64)).min(self.total);
        (copy_from(&self.scrollback, (start - first) as usize), start, self.total)
    }

    /// See `Session::output_between`.
    fn output_between(&self, from: u64, to: u64) -> (Vec<u8>, u64, u64) {
        let first = self.total - self.scrollback.len() as u64;
        let end = to.clamp(first, self.total);
        let start = from.clamp(first, end);
        (copy_range(&self.scrollback, (start - first) as usize, (end - first) as usize), start, end)
    }

    /// Whether text was concealed where the scrollback starts, and the output kept before
    /// position `start` (with the start of a sequence that lost its beginning).
    fn before(&self, start: u64) -> (bool, Vec<u8>) {
        let first = self.total - self.scrollback.len() as u64;
        let (concealed, partial) = self.first_modes.conceal_state();
        let mut before = partial.to_vec();
        before.extend(copy_range(&self.scrollback, 0, (start - first) as usize));
        (concealed, before)
    }

    fn prompt_pending(&self, marker: &[u8]) -> bool {
        self.hold.as_ref().is_some_and(|held| last_line_has(held, marker))
    }

    fn filter_input(&mut self, data: &[u8]) -> InputGate {
        if self.input_hold {
            if !data.contains(&0x03) {
                return InputGate::AiTyping;
            }
            self.input_hold = false;
        }
        let gate = match self.sudo_input.as_mut() {
            None => InputGate::Send,
            Some(g) if data.iter().any(|&b| b == 0x03 || b == 0x04) => {
                g.aborted = true;
                InputGate::Send
            }
            Some(_) => InputGate::Dropped,
        };
        if let InputGate::Send = gate {
            self.line_dirty = crate::ai::screen::line_dirty_after(self.line_dirty, data);
        }
        gate
    }
}

#[derive(Default, Clone, Copy)]
pub struct SudoInput {
    pub aborted: bool,
}

/// What `Session::filter_input` decided.
pub enum InputGate {
    /// To send (noted as typed on the command line, see `line_dirty`).
    Send,
    /// Held back during the sudo flow.
    Dropped,
    /// Held back while an AI assistant types in the user's tab (until Ctrl+C).
    AiTyping,
}

/// What a session needs for user-requested password sending (Ctrl+Shift+P). No secrets.
#[derive(Debug, Clone, Default)]
pub struct SessionMeta {
    pub address: String,
    pub port: u16,
    /// Entries known for this host: the one used to log in first.
    pub refs: Vec<crate::model::CredentialRef>,
    /// Password managers allowed for the host's context.
    pub allowed: Vec<String>,
    /// Sidebar item this session belongs to: host id, or "p:" + manual connection id.
    pub subject: String,
    /// Where the login password came from, to fetch it again for "Become root" in an AI
    /// assistant's terminal (D43). Never the password.
    pub login_pw: LoginPassword,
    /// An opaque name of the login credential (see `login_rejected` in the host's sudo settings).
    pub login_id: String,
}

/// Where a session's login password came from (no secret).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum LoginPassword {
    /// Typed by the user (not kept), or none (key, agent).
    #[default]
    None,
    /// A password-manager entry (fetched again when needed).
    Entry(crate::model::CredentialRef),
    /// The password saved in Cernux for this manual connection.
    Saved,
}

/// Last terminal line looks like a password prompt ("Password:", "[sudo] password for x:",
/// "[sudo: ...] Password:", "Senha:"...). Used only as a safety gate for an explicit user
/// action, never to trigger sending by itself.
pub fn looks_like_password_prompt(tail: &[u8]) -> bool {
    password_prompt_line(tail).is_some()
}

/// The password prompt shown on the last terminal line, if any (control characters removed), so
/// the user sees where a password would go (e.g. "bob@other-host's password:").
pub fn password_prompt_line(tail: &[u8]) -> Option<String> {
    let clean = sudo::strip_ansi(&String::from_utf8_lossy(tail));
    let shown = clean.rsplit(['\n', '\r']).find(|l| !l.trim().is_empty()).unwrap_or("").trim();
    let line = shown.to_lowercase();
    if line.len() > 200 || !(line.ends_with(':') || line.ends_with('：')) {
        return None;
    }
    ["password", "passphrase", "senha", "palavra-passe", "contraseña", "mot de passe", "passwort", "kennwort"]
        .iter()
        .any(|k| line.contains(k))
        .then(|| shown.chars().filter(|c| !c.is_control()).collect())
}

pub struct Session {
    pub id: String,
    pub title: String,
    pub meta: SessionMeta,
    writer: AsyncMutex<ChannelWriteHalf<Msg>>,
    /// The connection (None for an AI assistant's terminal, which uses its parent's).
    handle: AsyncMutex<Option<Handle<connect::ClientHandler>>>,
    /// AI assistant's terminal (D43): the user session whose connection this channel belongs to.
    pub parent: Option<Arc<Session>>,
    shared: std::sync::Mutex<Shared>,
}

impl Session {
    fn on_output(&self, data: &[u8], unlocked: bool) {
        let mut sh = self.sh();
        Self::receive(&mut sh, data, unlocked);
    }

    fn receive(sh: &mut Shared, data: &[u8], unlocked: bool) {
        sh.last_output = std::time::Instant::now();
        if sh.sudo.as_mut().is_some_and(|w| w.feed(data)) {
            // The elevation command ended: failed, or the user left the root shell.
            sh.sudo = None;
            if sh.summary.elevated {
                sh.summary.elevated = false;
                let prev = sh.summary.sudo.take().unwrap_or_default();
                sh.summary.sudo = Some(if prev.is_empty() { "Root shell closed".into() } else { format!("{prev}; root shell closed") });
            }
        }
        if let Some(h) = sh.hold.as_mut() {
            h.extend_from_slice(data);
            if let Some(shown) = sh.echo.as_ref().and_then(|e| e.apply(h)) {
                sh.hold = None;
                sh.echo = None;
                Self::display(sh, &shown, unlocked);
                return;
            }
            if h.len() <= 256 * 1024 {
                return;
            }
            // Safety valve: never retain unbounded output.
            let all = sh.hold.take().unwrap_or_default();
            sh.echo = None;
            Self::display(sh, &all, unlocked);
            return;
        }
        Self::display(sh, data, unlocked);
    }

    /// Append to scrollback and forward to the attached view.
    fn display(sh: &mut Shared, data: &[u8], unlocked: bool) {
        sh.total += data.len() as u64;
        sh.modes.feed(data);
        // Room is made first: the scrollback never grows past its limit.
        let kept = &data[data.len().saturating_sub(SCROLLBACK_BYTES)..];
        let excess = (sh.scrollback.len() + kept.len()).saturating_sub(SCROLLBACK_BYTES);
        if excess > 0 || kept.len() < data.len() {
            let gone = excess.min(sh.scrollback.len());
            let (a, b) = sh.scrollback.as_slices();
            sh.first_modes.feed(&a[..gone.min(a.len())]);
            sh.first_modes.feed(&b[..gone.saturating_sub(a.len())]);
            sh.first_modes.feed(&data[..data.len() - kept.len()]);
            sh.scrollback.drain(..gone);
            sh.trimmed = true;
        }
        // Grown by doubling, but never past the limit (it is never shrunk).
        let need = sh.scrollback.len() + kept.len();
        if need > sh.scrollback.capacity() {
            let mut grown = VecDeque::with_capacity((sh.scrollback.capacity() * 2).min(SCROLLBACK_BYTES).max(need));
            let (a, b) = sh.scrollback.as_slices();
            grown.extend(a);
            grown.extend(b);
            wipe(&mut sh.scrollback);
            sh.scrollback = grown;
        }
        sh.scrollback.extend(kept.iter().copied());
        // A view that fell behind gets nothing until it caught up (`ack`).
        if !unlocked || sh.attached.is_none() || sh.lagging {
            return;
        }
        let text = sh.decoder.push(data);
        if !text.is_empty() {
            let n = data.len().min(u32::MAX as usize) as u32;
            let failed = sh.attached.as_ref().map(|(ch, _)| ch.send(TermEvent::Data { data: text, n }).is_err()).unwrap_or(false);
            if failed {
                sh.attached = None;
                sh.unacked = 0;
            } else {
                sh.unacked += n as usize;
                sh.lagging = sh.unacked > ACK_HIGH;
            }
        }
    }

    /// The end of the scrollback for a view (the last `REPLAY_LINES` lines, from a line start
    /// when the beginning was trimmed), decoded with a fresh decoder that keeps an incomplete
    /// last character for the next output. Before it, the terminal modes of that point; and
    /// whether a full-screen program that started before it is still shown.
    fn replay(sh: &mut Shared) -> (String, bool) {
        let buf = sh.scrollback.make_contiguous();
        let from = match memchr::memrchr_iter(b'\n', buf).nth(REPLAY_LINES) {
            Some(i) => i + 1,
            None if sh.trimmed => buf.iter().position(|&b| b == b'\n').map(|i| i + 1).unwrap_or(0),
            None => 0,
        };
        let mut modes = sh.first_modes.clone();
        modes.feed(&buf[..from]);
        sh.decoder = Utf8Stream::default();
        let text = sh.decoder.push(&buf[from..]);
        (if text.is_empty() { text } else { modes.restore() + &text }, modes.alt && sh.modes.alt)
    }

    /// The view processed `n` bytes of output. A view that fell behind and caught up gets the
    /// end of the scrollback at once, in place of what it shows (the output in between is skipped
    /// on screen; it stays in the scrollback).
    pub fn ack(&self, n: u32) {
        Self::acked(&mut self.sh(), n);
    }

    fn acked(sh: &mut Shared, n: u32) {
        sh.unacked = sh.unacked.saturating_sub(n as usize);
        if sh.lagging && sh.unacked <= ACK_LOW && sh.attached.is_some() {
            sh.lagging = false;
            let (data, redraw) = Self::replay(sh);
            if let Some((ch, _)) = &sh.attached {
                let _ = ch.send(TermEvent::Resync { data, redraw });
            }
        }
    }

    /// Start holding user input back for a sudo flow (see `Shared::sudo_input`).
    pub fn sudo_input_start(&self) {
        self.sh().sudo_input = Some(SudoInput::default());
    }

    /// End of the sudo flow; returns whether the user cancelled with Ctrl+C / Ctrl+D meanwhile.
    pub fn sudo_input_end(&self) -> bool {
        self.sh().sudo_input.take().is_some_and(|g| g.aborted)
    }

    /// The user cancelled the sudo flow (Ctrl+C / Ctrl+D) while it was waiting.
    pub fn sudo_aborted(&self) -> bool {
        self.sh().sudo_input.is_some_and(|g| g.aborted)
    }

    /// The last line of the retained (hidden) output still shows `marker`: the sudo prompt is
    /// still waiting for an answer (not cancelled, timed out or replaced by a shell prompt).
    pub fn prompt_pending(&self, marker: &[u8]) -> bool {
        self.sh().prompt_pending(marker)
    }

    /// Decide what to do with user input (sudo flow gate).
    pub fn filter_input(&self, data: &[u8]) -> InputGate {
        self.sh().filter_input(data)
    }

    /// The first reason given is kept (the output reader and a close by Cernux may both report
    /// the end). `lost`: see `TermEvent::Closed` (never when Cernux itself is ending it).
    fn mark_closed(&self, reason: String, lost: bool) {
        let mut sh = self.sh();
        if sh.closed.is_some() {
            return;
        }
        if let Some(held) = sh.hold.take() {
            Self::display(&mut sh, &held, true);
        }
        let lost = lost && !sh.closing;
        sh.closed = Some(reason.clone());
        sh.sudo = None;
        sh.sudo_ui = None;
        sh.sudo_typed = None;
        sh.input_hold = false;
        sh.ai_ui = None;
        if let Some((ch, _)) = &sh.attached {
            let _ = ch.send(TermEvent::Closed { reason, lost });
        }
    }

    /// What this ended session showed, and how it ended, for the session that connects again in
    /// its place: the same terminal goes on after it (D50). None while it is still open.
    pub fn history(&self) -> Option<History> {
        Shared::history(&self.sh())
    }

    /// Start retaining output (not displayed, not in scrollback).
    pub fn start_hold(&self) {
        let mut sh = self.sh();
        sh.hold = Some(Vec::new());
        sh.echo = None;
    }

    /// Retain the echo of an AI assistant's command until it is whole (see `Shared::echo`).
    pub(crate) fn hold_echo(&self, e: crate::ai::EchoSwap) {
        let mut sh = self.sh();
        sh.hold = Some(Vec::new());
        sh.echo = Some(e);
    }

    pub fn echo_held(&self) -> bool {
        self.sh().echo.is_some()
    }

    /// Stop waiting for the rest of the echo: what there is is shown as it is.
    pub fn end_echo(&self, unlocked: bool) {
        let mut sh = self.sh();
        if sh.echo.take().is_none() {
            return;
        }
        if let Some(held) = sh.hold.take() {
            Self::display(&mut sh, &held, unlocked);
        }
    }

    /// Stop retaining output. With `cut`, the exchange from the line where our command was
    /// echoed (first occurrence of that tag) through the line of its last occurrence is
    /// replaced by `prefix` (see `cut_exchange`); otherwise all the retained output is shown
    /// unchanged.
    pub fn release_hold(&self, cut: Option<&[u8]>, prefix: &[u8], unlocked: bool) {
        let mut sh = self.sh();
        let Some(held) = sh.hold.take() else { return };
        let shown = match cut {
            Some(tag) => cut_exchange(&held, tag, prefix),
            None => held,
        };
        Self::display(&mut sh, &shown, unlocked);
    }

    /// Stop retaining output and show `f(retained)` instead.
    pub fn release_hold_map(&self, f: impl FnOnce(Vec<u8>) -> Vec<u8>, unlocked: bool) {
        let mut sh = self.sh();
        let Some(held) = sh.hold.take() else { return };
        let shown = f(held);
        Self::display(&mut sh, &shown, unlocked);
    }

    /// The output held back contains `needle` (no copy of it).
    pub fn held_contains(&self, needle: &[u8]) -> bool {
        self.sh().hold.as_deref().is_some_and(|h| memchr::memmem::find(h, needle).is_some())
    }

    /// `f` on the output held back (None: nothing is held).
    pub(crate) fn with_held<T>(&self, f: impl FnOnce(&[u8]) -> Option<T>) -> Option<T> {
        self.sh().hold.as_deref().and_then(f)
    }

    /// A root shell started by "Become root" runs (without cloning the summary).
    pub fn elevated(&self) -> bool {
        self.sh().summary.elevated
    }

    /// What an AI assistant's command follower needs, read at once: output from `from` (at most
    /// `max` bytes, see `output_since`), the time since the last output and the last line.
    pub fn snapshot(&self, from: u64, max: usize) -> Snapshot {
        let (bytes, start, end, quiet, tail) = {
            let sh = self.sh();
            let (bytes, start, end) = sh.output_since(from, max);
            (bytes, start, end, sh.last_output.elapsed(), copy_from(&sh.scrollback, sh.scrollback.len().saturating_sub(4096)))
        };
        Snapshot { bytes, start, end, quiet, last_line: sudo::unfinished_line(&tail) }
    }

    /// Position after the last byte added to the scrollback.
    pub fn total(&self) -> u64 {
        self.sh().total
    }

    /// Output added to the scrollback from position `from` (at most the last `max` bytes), the
    /// position it starts at, and the end position. Older output may have left the scrollback:
    /// the returned start is then later than `from`. Also whether text is concealed (SGR 8)
    /// where the bytes start, from the output before them: a slice must not show hidden text.
    pub fn output_since_concealed(&self, from: u64, max: usize) -> (Vec<u8>, u64, u64, bool) {
        let (mut bytes, start, total, (concealed, before)) = {
            let sh = self.sh();
            let (bytes, start, total) = sh.output_since(from, max);
            (bytes, start, total, sh.before(start))
        };
        let concealed = crate::ai::screen::start_slice(concealed, &before, &mut bytes);
        (bytes, start, total, concealed)
    }

    /// Output between positions `from` and `to` (excluded), as far as the scrollback still holds
    /// it: the bytes, the positions they start and end at, and whether text is concealed where
    /// they start (see `output_since_concealed`).
    pub fn output_between(&self, from: u64, to: u64) -> (Vec<u8>, u64, u64, bool) {
        let (mut bytes, start, end, (concealed, before)) = {
            let sh = self.sh();
            let (bytes, start, end) = sh.output_between(from, to);
            (bytes, start, end, sh.before(start))
        };
        let concealed = crate::ai::screen::start_slice(concealed, &before, &mut bytes);
        (bytes, start, end, concealed)
    }

    /// Position of the oldest output still kept (older output left the scrollback).
    pub fn kept_from(&self) -> u64 {
        let sh = self.sh();
        sh.total - sh.scrollback.len() as u64
    }

    /// The terminal's height in rows (None: not known yet).
    pub fn rows(&self) -> Option<u32> {
        Some(self.sh().rows).filter(|&r| r > 0)
    }

    pub fn set_rows(&self, rows: u32) {
        self.sh().rows = if rows == 0 { 0 } else { rows.clamp(2, 500) };
    }

    /// Time since the last output.
    pub fn quiet_for(&self) -> std::time::Duration {
        self.sh().last_output.elapsed()
    }

    /// A full-screen program (alternate screen) is shown.
    pub fn alt_screen(&self) -> bool {
        self.sh().modes.alt
    }

    /// A "Become root" flow is running (output hidden or keys held back), or was just asked for.
    pub fn sudo_busy(&self) -> bool {
        let sh = self.sh();
        sh.hold.is_some() || sh.sudo_input.is_some() || sh.elevating
    }

    /// Claims "Become root" for this tab: false if one is already asked for or running.
    pub fn claim_elevation(&self) -> bool {
        let mut sh = self.sh();
        if sh.elevating || sh.sudo.is_some() || sh.hold.is_some() || sh.sudo_input.is_some() {
            return false;
        }
        sh.elevating = true;
        true
    }

    pub fn end_elevation(&self) {
        self.sh().elevating = false;
    }

    /// Hold the user's keys back while an AI assistant types (Ctrl+C goes through and ends it).
    pub fn set_input_hold(&self, on: bool) {
        self.sh().input_hold = on;
    }

    pub fn input_held(&self) -> bool {
        self.sh().input_hold
    }

    /// The user typed on the command line since the last Enter / Ctrl+C / Ctrl+U.
    pub fn line_dirty(&self) -> bool {
        self.sh().line_dirty
    }

    /// Show, change or remove an AI assistant's bar (sent to the attached view).
    pub fn set_ai_ui(&self, ui: Option<crate::ai::AiUi>) {
        let mut sh = self.sh();
        if sh.ai_ui == ui {
            return;
        }
        sh.ai_ui = ui.clone();
        if let Some((ch, _)) = &sh.attached {
            let _ = ch.send(TermEvent::Ai { ui });
        }
    }

    pub fn ai_ui(&self) -> Option<crate::ai::AiUi> {
        self.sh().ai_ui.clone()
    }

    /// Wait until the shell is ready: no output for `quiet` and an unfinished last line (its
    /// prompt), at most `max` (slow login scripts, a prompt that ends with a line break).
    pub async fn wait_prompt(&self, quiet: std::time::Duration, max: std::time::Duration) {
        let start = std::time::Instant::now();
        loop {
            let last = self.sh().last_output;
            if (last.elapsed() >= quiet && self.last_line().is_some()) || start.elapsed() >= max {
                return;
            }
            tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        }
    }

    pub fn set_sudo_summary(&self, text: String) {
        self.sh().summary.sudo = Some(text);
    }

    pub fn set_elevated(&self) {
        self.sh().summary.elevated = true;
    }

    /// Output is being retained (elevation exchange hidden).
    pub fn holding(&self) -> bool {
        self.sh().hold.is_some()
    }

    /// The retained output went quiet for `quiet`: what it shows (None while output flows).
    /// The command line was read once the start marker arrived (the shell runs it only after
    /// the whole line; the echo itself may be broken by line wraps); without markers (tmux,
    /// screen), once the echo shows the end of our command.
    pub fn held_settled(&self, quiet: std::time::Duration, tag: &str) -> Option<sudo::Settled> {
        let sh = self.sh();
        let held = sh.hold.as_ref()?;
        if sh.last_output.elapsed() < quiet {
            return None;
        }
        let read = sh.sudo.as_ref().is_some_and(|w| w.start_seen) || sudo::echo_done(held, tag);
        Some(if read { sudo::settled(held, tag) } else { sudo::Settled::Waiting })
    }

    /// Like `held_settled`, for displayed output that arrived after `since`.
    pub fn visible_settled(&self, quiet: std::time::Duration, since: std::time::Instant, tag: &str) -> Option<sudo::Settled> {
        let last = self.sh().last_output;
        if last <= since || last.elapsed() < quiet {
            return None;
        }
        Some(sudo::settled(&self.tail(4096), tag))
    }

    /// The user whose password sudo's one-time prompt asks for (`%p`), from the retained output.
    pub fn held_prompt_user(&self, marker: &[u8]) -> Option<String> {
        let sh = self.sh();
        sudo::prompt_user(sh.hold.as_deref()?, marker)
    }

    /// The start marker of the running elevation arrived (see `SudoWatch::start_seen`).
    pub fn sudo_start_seen(&self) -> bool {
        self.sh().sudo.as_ref().is_some_and(|w| w.start_seen)
    }

    /// The one-time sudo prompt of the running elevation is the last line shown in the terminal
    /// (the user may answer it, e.g. with Ctrl+Shift+P).
    pub fn sudo_prompt_shown(&self) -> bool {
        let sh = self.sh();
        let Some(marker) = sh.sudo.as_ref().and_then(|w| w.prompt_marker.as_deref()) else { return false };
        if sh.hold.is_some() {
            return false;
        }
        let len = sh.scrollback.len();
        let tail: Vec<u8> = sh.scrollback.iter().skip(len.saturating_sub(512)).copied().collect();
        last_line_has(&tail, marker)
    }

    /// Show, change or remove the "Become root" bar (sent to the attached view).
    pub fn set_sudo_ui(&self, ui: Option<SudoUi>) {
        let mut sh = self.sh();
        if sh.sudo_ui == ui {
            return;
        }
        sh.sudo_ui = ui.clone();
        if let Some((ch, _)) = &sh.attached {
            let _ = ch.send(TermEvent::Sudo { ui });
        }
    }

    pub fn sudo_ui(&self) -> Option<SudoUi> {
        self.sh().sudo_ui.clone()
    }

    pub fn set_sudo_typed(&self, t: Option<TypedEntry>) {
        self.sh().sudo_typed = t;
    }

    pub fn take_sudo_typed(&self) -> Option<TypedEntry> {
        self.sh().sudo_typed.take()
    }

    /// Why the elevation command ended (last line of the retained output before the marker).
    pub fn held_failure_reason(&self, start_marker: &[u8], end_marker: &[u8], tag: &str) -> Option<String> {
        let sh = self.sh();
        sudo::failure_reason(sh.hold.as_deref()?, start_marker, end_marker, tag)
    }

    /// The unfinished last line shown in the terminal (normally the user's shell prompt).
    pub fn last_line(&self) -> Option<String> {
        sudo::unfinished_line(&self.tail(4096))
    }

    /// Last bytes of the terminal output (for the password-prompt safety check).
    pub fn tail(&self, n: usize) -> Vec<u8> {
        let sh = self.sh();
        copy_from(&sh.scrollback, sh.scrollback.len().saturating_sub(n))
    }

    /// A new channel on this session's authenticated connection (e.g. for SFTP).
    pub async fn open_channel(&self) -> AppResult<russh::Channel<Msg>> {
        if let Some(p) = &self.parent {
            return Box::pin(p.open_channel()).await;
        }
        let g = self.handle.lock().await;
        let h = g.as_ref().ok_or_else(|| AppError::invalid("The session is closed."))?;
        // A server that never answers the channel request must not block the session (closing
        // it waits for this lock).
        tokio::time::timeout(std::time::Duration::from_secs(20), h.channel_open_session())
            .await
            .map_err(|_| AppError::Other("The server did not answer the channel request.".into()))?
            .map_err(|e| AppError::Other(format!("Could not open a channel on this connection: {}", channel_error(&e))))
    }

    /// The session's shared state (a panic while it was held does not make it unusable).
    fn sh(&self) -> std::sync::MutexGuard<'_, Shared> {
        self.shared.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub fn summary(&self) -> ConnSummary {
        self.sh().summary.clone()
    }

    /// "Become root" still follows this terminal (also while the user answers sudo's prompt).
    pub fn sudo_watching(&self) -> bool {
        self.sh().sudo.is_some()
    }

    pub fn set_sudo_watch(&self, w: Option<SudoWatch>) {
        self.sh().sudo = w;
    }

    pub async fn send(&self, data: &[u8]) -> AppResult<()> {
        if self.is_closed() {
            return Err(AppError::invalid("The session is closed."));
        }
        let send = async { self.writer.lock().await.data_bytes(data.to_vec()).await };
        match tokio::time::timeout(SEND_TIMEOUT, send).await {
            Ok(r) => r.map_err(|_| AppError::Other("The SSH channel is closed.".into())),
            Err(_) => Err(AppError::Other("The server is not reading input: nothing was sent.".into())),
        }
    }

    pub fn is_closed(&self) -> bool {
        self.sh().closed.is_some()
    }

    fn info(&self) -> SessionInfo {
        let sh = self.sh();
        SessionInfo {
            id: self.id.clone(),
            title: self.title.clone(),
            closed: sh.closed.is_some(),
            window: sh.attached.as_ref().map(|(_, w)| w.clone()),
            summary: sh.summary.clone(),
            subject: self.meta.subject.clone(),
            ai_of: self.parent.as_ref().map(|p| p.id.clone()),
        }
    }

    /// Close the connection. Never waits on the input writer (it may be stuck behind a server
    /// that stopped reading) and never longer than a few seconds.
    async fn disconnect(self: &Arc<Self>) {
        // Whatever the output reader reports meanwhile, this end is not a lost connection.
        self.sh().closing = true;
        if self.parent.is_some() {
            // An AI assistant's terminal closes its channel only (the connection is its parent's).
            let _ = tokio::time::timeout(CLOSE_TIMEOUT, async { self.writer.lock().await.close().await }).await;
            self.mark_closed("Closed.".into(), false);
            return;
        }
        match tokio::time::timeout(CLOSE_TIMEOUT, self.handle.lock()).await {
            Ok(mut g) => {
                if let Some(h) = g.take() {
                    let _ = tokio::time::timeout(CLOSE_TIMEOUT, h.disconnect(Disconnect::ByApplication, "", "en")).await;
                }
            }
            // Busy (a channel request the server does not answer, at most 20 s): the connection
            // still ends, as soon as that request gives up.
            Err(_) => {
                let me = self.clone();
                tokio::spawn(async move {
                    if let Some(h) = me.handle.lock().await.take() {
                        let _ = tokio::time::timeout(CLOSE_TIMEOUT, h.disconnect(Disconnect::ByApplication, "", "en")).await;
                    }
                });
            }
        }
        self.mark_closed("Disconnected.".into(), false);
    }
}

/// How a shell's channel ended: the reason shown, and whether the connection was lost under it
/// (see `TermEvent::Closed`). An exit status, or the server closing the channel without one, is
/// the shell's own end; a signal (the server shutting down kills the shell) or the connection
/// ending under the channel is not.
fn end_of_shell(exit: Option<u32>, signal: Option<String>, channel_closed: bool) -> (String, bool) {
    match (exit, signal) {
        (Some(c), _) => (format!("Connection closed (exit status {c})."), false),
        (None, Some(s)) => (format!("Connection closed (the shell was ended by signal {s})."), true),
        (None, None) if channel_closed => ("Connection closed.".to_string(), false),
        (None, None) => ("Connection lost.".to_string(), true),
    }
}

/// A signal's name for the user (`HUP`, `TERM`...).
fn signal_text(s: &russh::Sig) -> String {
    let name = match s {
        russh::Sig::Custom(c) => c.clone(),
        other => format!("{other:?}"),
    };
    name.chars().filter(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '_').take(32).collect()
}

pub struct SessionManager {
    sessions: std::sync::Mutex<HashMap<String, Arc<Session>>>,
    unlocked: Arc<AtomicBool>,
}

impl SessionManager {
    pub fn new(unlocked: Arc<AtomicBool>) -> Self {
        SessionManager { sessions: std::sync::Mutex::new(HashMap::new()), unlocked }
    }

    fn map(&self) -> std::sync::MutexGuard<'_, HashMap<String, Arc<Session>>> {
        self.sessions.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub fn get(&self, id: &str) -> AppResult<Arc<Session>> {
        self.map().get(id).cloned().ok_or_else(|| AppError::NotFound("session".into()))
    }

    /// Register a new session and start its output reader. `history`: what the dropped session it
    /// replaces showed, shown first (D50).
    #[allow(clippy::too_many_arguments)]
    pub fn register(
        &self,
        title: String,
        summary: ConnSummary,
        meta: SessionMeta,
        handle: Handle<connect::ClientHandler>,
        read: ChannelReadHalf,
        write: ChannelWriteHalf<Msg>,
        history: Option<History>,
    ) -> Arc<Session> {
        self.insert(title, summary, meta, Some(handle), None, read, write, history)
    }

    /// Register an AI assistant's terminal: a shell channel on `parent`'s connection (D43).
    pub fn register_child(&self, parent: Arc<Session>, title: String, read: ChannelReadHalf, write: ChannelWriteHalf<Msg>) -> Arc<Session> {
        let mut summary = parent.summary();
        summary.elevated = false;
        summary.sudo = None;
        summary.connected_at = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
        let meta = parent.meta.clone();
        self.insert(title, summary, meta, None, Some(parent), read, write, None)
    }

    /// AI assistants' terminals using `id`'s connection.
    pub fn children_of(&self, id: &str) -> Vec<Arc<Session>> {
        self.map().values().filter(|s| s.parent.as_ref().is_some_and(|p| p.id == id)).cloned().collect()
    }

    #[allow(clippy::too_many_arguments)]
    fn insert(
        &self,
        title: String,
        summary: ConnSummary,
        meta: SessionMeta,
        handle: Option<Handle<connect::ClientHandler>>,
        parent: Option<Arc<Session>>,
        read: ChannelReadHalf,
        write: ChannelWriteHalf<Msg>,
        history: Option<History>,
    ) -> Arc<Session> {
        let shared = match history {
            Some(h) => Shared::after(summary, h),
            None => Shared::new(summary),
        };
        let s = Arc::new(Session {
            id: uuid::Uuid::new_v4().to_string(),
            title,
            meta,
            writer: AsyncMutex::new(write),
            handle: AsyncMutex::new(handle),
            parent,
            shared: std::sync::Mutex::new(shared),
        });
        self.map().insert(s.id.clone(), s.clone());
        let unlocked = self.unlocked.clone();
        let sess = s.clone();
        tokio::spawn(async move {
            let mut read = read;
            let mut exit: Option<u32> = None;
            let mut signal: Option<String> = None;
            // The server closed the channel itself (the shell's end): no exit status from some
            // devices (network equipment), but not a lost connection either.
            let mut channel_closed = false;
            // A message read while gathering output, handled next (None inside: the channel ended).
            let mut next: Option<Option<ChannelMsg>> = None;
            loop {
                let msg = match next.take() {
                    Some(m) => m,
                    None => read.wait().await,
                };
                match msg {
                    Some(ChannelMsg::Data { data }) | Some(ChannelMsg::ExtendedData { data, .. }) => {
                        // What is already waiting is shown with it (one message to the view
                        // instead of one per SSH packet); never waits for more.
                        let mut batch: Option<Vec<u8>> = None;
                        while batch.as_ref().map_or(data.len(), Vec::len) < BATCH_BYTES {
                            match tokio::time::timeout(std::time::Duration::ZERO, read.wait()).await {
                                Ok(Some(ChannelMsg::Data { data: more })) | Ok(Some(ChannelMsg::ExtendedData { data: more, .. })) => {
                                    batch.get_or_insert_with(|| data.to_vec()).extend_from_slice(&more)
                                }
                                Ok(other) => {
                                    next = Some(other);
                                    break;
                                }
                                Err(_) => break,
                            }
                        }
                        sess.on_output(batch.as_deref().unwrap_or(&data[..]), unlocked.load(Ordering::SeqCst));
                    }
                    Some(ChannelMsg::ExitStatus { exit_status }) => exit = Some(exit_status),
                    Some(ChannelMsg::ExitSignal { signal_name, .. }) => signal = Some(signal_text(&signal_name)),
                    Some(ChannelMsg::Close) => {
                        channel_closed = true;
                        break;
                    }
                    None => break,
                    _ => {}
                }
            }
            let (reason, lost) = end_of_shell(exit, signal, channel_closed);
            sess.mark_closed(reason, lost);
        });
        s
    }

    /// Attach a window's view. Scrollback is replayed through the same channel so
    /// ordering with live output is preserved.
    pub fn attach(&self, id: &str, ch: Channel<TermEvent>, window: String) -> AppResult<()> {
        let s = self.get(id)?;
        let mut sh = s.sh();
        if let Some((old, _)) = sh.attached.take() {
            let _ = old.send(TermEvent::Closed { reason: "Moved to another window.".into(), lost: false });
        }
        // The end of the scrollback (a trimmed one starts anywhere, mid-character or escape
        // sequence: from a line start).
        let (data, redraw) = Session::replay(&mut sh);
        if !data.is_empty() {
            let _ = ch.send(TermEvent::Replay { data, redraw });
        }
        sh.unacked = 0;
        sh.lagging = false;
        // Ended before this view: it never connects again by itself.
        if let Some(reason) = &sh.closed {
            let _ = ch.send(TermEvent::Closed { reason: reason.clone(), lost: false });
        }
        if let Some(ui) = &sh.sudo_ui {
            let _ = ch.send(TermEvent::Sudo { ui: Some(ui.clone()) });
        }
        if let Some(ui) = &sh.ai_ui {
            let _ = ch.send(TermEvent::Ai { ui: Some(ui.clone()) });
        }
        sh.attached = Some((ch, window));
        Ok(())
    }

    pub fn unlocked(&self) -> bool {
        self.unlocked.load(Ordering::SeqCst)
    }

    pub fn detach_window(&self, window: &str) {
        for s in self.map().values() {
            let mut sh = s.sh();
            if sh.attached.as_ref().is_some_and(|(_, w)| w == window) {
                sh.attached = None;
                sh.unacked = 0;
                sh.lagging = false;
            }
        }
    }

    /// Every session (the AI assistants' tools pick theirs, D43).
    pub fn all(&self) -> Vec<Arc<Session>> {
        self.map().values().cloned().collect()
    }

    pub fn list(&self) -> Vec<SessionInfo> {
        self.map().values().map(|s| s.info()).collect()
    }

    pub async fn resize(&self, id: &str, cols: u32, rows: u32) -> AppResult<()> {
        let s = self.get(id)?;
        let cols = cols.clamp(2, 1000);
        let rows = rows.clamp(2, 500);
        s.set_rows(rows);
        match tokio::time::timeout(CLOSE_TIMEOUT, async { s.writer.lock().await.window_change(cols, rows, 0, 0).await }).await {
            Ok(Ok(())) => Ok(()),
            _ => Err(AppError::Other("The terminal size could not be sent to the server.".into())),
        }
    }

    /// Close a session; its AI assistants' terminals end with the connection. Returns their ids.
    pub async fn close(&self, id: &str) -> AppResult<Vec<String>> {
        let children: Vec<String> = self.children_of(id).iter().map(|c| c.id.clone()).collect();
        let s = self.map().remove(id);
        if let Some(s) = s {
            s.disconnect().await;
        }
        for c in &children {
            if let Some(c) = self.map().remove(c) {
                c.mark_closed("Connection closed.".into(), false);
            }
        }
        Ok(children)
    }

    /// On lock: detach every view (no output reaches any window while locked) and
    /// optionally disconnect everything (setting `disconnect_on_lock`).
    pub async fn on_lock(&self, disconnect: bool) {
        let all = self.detach_views();
        if disconnect {
            self.close_many(all.iter().map(|s| s.id.clone()).collect()).await;
        }
    }

    /// The first, instant part of `on_lock`: no view gets output any more.
    pub fn detach_views(&self) -> Vec<Arc<Session>> {
        let all: Vec<Arc<Session>> = self.map().values().cloned().collect();
        for s in &all {
            let mut sh = s.sh();
            if let Some((ch, _)) = sh.attached.take() {
                let _ = ch.send(TermEvent::Locked);
            }
            sh.unacked = 0;
            sh.lagging = false;
            // An elevation flow still hiding output is interrupted (it hands the terminal over);
            // watching a root shell for the user leaving it goes on.
            if sh.hold.is_some() || sh.sudo_input.is_some() {
                sh.sudo = None;
            }
            sh.sudo_input = None;
            sh.input_hold = false;
            sh.ai_ui = None;
            // An interrupted sudo flow must not keep output hidden (goes to scrollback).
            if let Some(held) = sh.hold.take() {
                Session::display(&mut sh, &held, false);
            }
        }
        all
    }

    /// Close several sessions in parallel (each is bounded by CLOSE_TIMEOUT).
    async fn close_many(&self, ids: Vec<String>) {
        let mut set = tokio::task::JoinSet::new();
        for id in ids {
            if let Some(s) = self.map().remove(&id) {
                set.spawn(async move { s.disconnect().await });
            }
        }
        while set.join_next().await.is_some() {}
    }

    pub async fn close_all(&self) {
        let ids: Vec<String> = self.map().keys().cloned().collect();
        self.close_many(ids).await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_shared() -> Shared {
        Shared::new(ConnSummary::default())
    }

    #[test]
    fn how_a_shell_ended() {
        assert_eq!(end_of_shell(Some(0), None, true), ("Connection closed (exit status 0).".into(), false));
        // An exit status wins, also when the connection then drops.
        assert_eq!(end_of_shell(Some(130), Some("HUP".into()), false).1, false);
        // Network equipment closes the channel without an exit status: its own end.
        assert_eq!(end_of_shell(None, None, true), ("Connection closed.".into(), false));
        // The server shutting down kills the shell, or the connection ends under it.
        assert_eq!(end_of_shell(None, Some("HUP".into()), true), ("Connection closed (the shell was ended by signal HUP).".into(), true));
        assert_eq!(end_of_shell(None, None, false), ("Connection lost.".into(), true));
        assert_eq!(signal_text(&russh::Sig::TERM), "TERM");
        assert_eq!(signal_text(&russh::Sig::Custom("X\x1b[2J".into())), "X2J");
    }

    #[test]
    fn a_session_connected_again_goes_on_below_the_old_output() {
        let mut old = test_shared();
        assert!(old.history().is_none(), "only an ended session");
        // Dropped in the middle of a full-screen program that uses the mouse, the line-drawing
        // character set and colours, and in the middle of an escape sequence.
        Session::display(&mut old, b"user@h:~$ ls\r\nfile-one\r\nuser@h:~$ htop\r\n\x1b[?1049h\x1b[?1000h\x1b[?1006h\x1b(0\x1b[31mqqq\x1b[1", true);
        old.closed = Some("Connection lost.".into());
        let h = old.history().unwrap();
        let mut new = Shared::after(ConnSummary::default(), h);
        assert_eq!(new.modes, modes::Modes::default(), "the new shell starts as in a new terminal");
        let all = String::from_utf8(new.scrollback.iter().copied().collect()).unwrap();
        assert!(all.starts_with("user@h:~$ ls\r\nfile-one\r\n"), "{all:?}");
        assert!(all.ends_with("\x18\x1b[?1049l\x1b[?1006l\x1b[?1000l\x1b[!p\r\n\x1b[2m[Connection lost.]\x1b[0m\r\n"), "{all:?}");
        assert_eq!(new.total, all.len() as u64);
        // The new session's output follows; a view gets both, the old output first.
        Session::display(&mut new, b"Last login: today\r\nuser@h:~$ ", true);
        let (replay, redraw) = Session::replay(&mut new);
        assert!(!redraw);
        let (a, b, c) = (replay.find("file-one").unwrap(), replay.find("[Connection lost.]").unwrap(), replay.find("Last login").unwrap());
        assert!(a < b && b < c, "{replay:?}");
        // A trimmed old output stays trimmed (a replay starts at a line).
        let mut old = test_shared();
        old.trimmed = true;
        old.first_modes.feed(b"\x1b[?2004h");
        old.modes.feed(b"\x1b[?2004h");
        Session::display(&mut old, b"tail of a long line\r\nnext\r\n", true);
        old.closed = Some("Connection lost.".into());
        let mut new = Shared::after(ConnSummary::default(), old.history().unwrap());
        assert!(new.trimmed);
        let (replay, _) = Session::replay(&mut new);
        assert!(replay.starts_with("\x1b[?2004hnext"), "{replay:?}");
    }

    #[test]
    fn hold_release_drops_exchange_on_success_only() {
        let mut sh = test_shared();
        // User prompt shown, then the held exchange, then release on success.
        Session::display(&mut sh, b"user@h:~$ ", true);
        let held = b" printf '\\033]5379;%s\\007' ab-s; sudo -p '%p password (SSHC%%ab%%): ' -i; printf '\\033]5379;%s\\007' ab\r\n\x1b]5379;ab-s\x07[sudo: user password (SSHC%ab%): ] Password: \r\nroot@h:~# ";
        let shown = cut_exchange(held, b"ab", b"\r\x1b[2K");
        Session::display(&mut sh, &shown, true);
        let all: Vec<u8> = sh.scrollback.iter().copied().collect();
        let text = String::from_utf8_lossy(&all);
        assert!(!text.contains("SSHC") && !text.contains("printf"), "{text}");
        assert!(text.ends_with("\r\x1b[2Kroot@h:~# "), "{text:?}");
    }

    #[test]
    fn late_login_messages_stay_visible() {
        // The shell was not ready yet when output started being retained: the end of the login
        // messages and the user's prompt arrive before the echo of our command.
        let held = b"*** System restart required ***\r\nuser@h:~$  printf '\\033]5379;%s\\007' ab-s; sudo -p '%p password (SSHC%%ab%%): ' -i; printf '\\033]5379;%s\\007' ab\r\nroot@h:~# ";
        let shown = cut_exchange(held, b"ab", b"\r\x1b[2K");
        assert_eq!(shown, b"*** System restart required ***\r\n\r\x1b[2Kroot@h:~# ".to_vec());
        // Nothing to cut without the tag.
        assert_eq!(cut_exchange(b"plain", b"ab", b"x"), b"plain".to_vec());
    }

    #[test]
    fn root_prompt_stays_when_sudo_did_not_ask() {
        // NOPASSWD (owner's report, 0.3.3): no sudo prompt, so the last tag is the start marker's,
        // and the root shell's prompt follows it on the same line.
        let plan = sudo::plan(crate::model::SudoMethod::SudoS);
        let echo = format!("{}\n", plan.command);
        let mut held = echo.into_bytes();
        held.extend_from_slice(&plan.start_marker);
        held.extend_from_slice(b"\x1b[?2004hroot@h:/home/u# ");
        let shown = cut_exchange(&held, plan.tag.as_bytes(), b"\r\x1b[2K");
        assert_eq!(shown, b"\r\x1b[2K\x1b[?2004hroot@h:/home/u# ".to_vec());
        // Output of the root shell before its prompt (sudo -i: a login shell) stays too.
        let mut held = format!("{}\n", plan.command).into_bytes();
        held.extend_from_slice(&plan.start_marker);
        held.extend_from_slice(b"mesg: ttyname failed\r\nroot@h:~# ");
        let shown = cut_exchange(&held, plan.tag.as_bytes(), b"\r\x1b[2K");
        assert_eq!(shown, b"\r\x1b[2Kmesg: ttyname failed\r\nroot@h:~# ".to_vec());
    }

    #[test]
    fn root_prompt_stays_when_the_shell_titles_each_command() {
        // A bash DEBUG trap that shows $BASH_COMMAND in the window title.
        let plan = sudo::plan(crate::model::SudoMethod::SudoS);
        let title = |cmd: &str, end: &str| format!("\x1b]0;{cmd}{end}").into_bytes();
        let sudo_cmd = format!("sudo -p '%p password (SSHC%%{}%%): ' -s", plan.tag);
        for end in ["\x07", "\x1b\\"] {
            let mut held = format!("{}\n", plan.command).into_bytes();
            held.extend(title(&format!("printf '...' {}-s", plan.tag), end));
            held.extend_from_slice(&plan.start_marker);
            held.extend(title(&sudo_cmd, end));
            let asked = [&held[..], format!("u password (SSHC%{}%): \r\nroot@h:/# ", plan.tag).as_bytes()].concat();
            held.extend_from_slice(b"root@h:/# ");
            assert_eq!(cut_exchange(&held, plan.tag.as_bytes(), b"P"), b"Proot@h:/# ".to_vec());
            assert_eq!(cut_exchange(&asked, plan.tag.as_bytes(), b"P"), b"Proot@h:/# ".to_vec());
        }
    }

    #[test]
    fn password_prompt_detection() {
        for yes in [
            "user@h:~$ sudo -i\r\n[sudo] password for user: ",
            "Password: ",
            "\x1b[1m[sudo: authenticate] Password:\x1b[0m ",
            "Palavra-passe: ",
            "Senha:",
        ] {
            assert!(looks_like_password_prompt(yes.as_bytes()), "{yes:?}");
        }
        for no in ["user@h:~$ ", "echo password\r\npassword\r\nuser@h:~$ ", "Password changed.", "Enter your name:"] {
            assert!(!looks_like_password_prompt(no.as_bytes()), "{no:?}");
        }
    }

    #[test]
    fn utf8_stream_handles_split_sequences() {
        let mut d = Utf8Stream::default();
        let bytes = "olá ☕".as_bytes();
        let (a, b) = bytes.split_at(bytes.len() - 2);
        let mut s = d.push(a);
        s.push_str(&d.push(b));
        assert_eq!(s, "olá ☕");
        assert_eq!(d.push(b"\xffok"), "\u{fffd}ok");
    }

    #[test]
    fn sudo_watch_split_markers_and_echo_safety() {
        let (tx, mut rx) = mpsc::unbounded_channel();
        let mut w = SudoWatch::new(Some(b"SSHC%abc%".to_vec()), b"\x1b]5379;abc-s\x07".to_vec(), b"\x1b]5379;abc\x07".to_vec(), tx);
        // Echo of the typed command must not trigger anything.
        assert!(!w.feed(b" printf '\\033]5379;%s\\007' abc-s; sudo -p '%p password (SSHC%%abc%%): ' -i; printf '\\033]5379;%s\\007' abc\r\n"));
        assert!(rx.try_recv().is_err());
        assert!(!w.start_seen);
        // Start marker split across chunks: OSC sequences get through.
        assert!(!w.feed(b"\x1b]5379;ab"));
        assert!(!w.feed(b"c-s\x07"));
        assert!(w.start_seen);
        assert!(rx.try_recv().is_err(), "the start marker is not the end marker");
        // Marker split across two chunks.
        w.feed(b"SSHC%a");
        w.feed(b"bc%: ");
        assert_eq!(rx.try_recv().unwrap(), SudoSignal::PromptSeen);
        assert!(rx.try_recv().is_err());
        // A fake generic prompt does nothing.
        w.feed(b"Password: ");
        assert!(rx.try_recv().is_err());
        // End marker split across chunks.
        assert!(!w.feed(b"\r\nSorry.\r\n\x1b]53"));
        assert!(w.feed(b"79;abc\x07user@h:~$ "));
        assert_eq!(rx.try_recv().unwrap(), SudoSignal::Ended);
    }

    #[test]
    fn leaving_the_root_shell_clears_the_badge() {
        let (tx, _rx) = mpsc::unbounded_channel();
        let mut sh = test_shared();
        sh.sudo = Some(SudoWatch::new(None, b"\x1b]5379;t-s\x07".to_vec(), b"\x1b]5379;t\x07".to_vec(), tx));
        sh.summary.elevated = true;
        sh.summary.sudo = Some("Elevated with su - (password typed by you)".into());
        Session::receive(&mut sh, b"root@h:~# exit\r\nlogout\r\n\x1b]5379;t\x07user@h:~$ ", true);
        assert!(!sh.summary.elevated);
        assert_eq!(sh.summary.sudo.as_deref(), Some("Elevated with su - (password typed by you); root shell closed"));
        assert!(sh.sudo.is_none());
    }

    #[test]
    fn utf8_stream_is_linear_on_binary_output() {
        let mut d = Utf8Stream::default();
        // 1 MiB of invalid bytes: one replacement character each, quickly.
        let junk = vec![0xffu8; 1024 * 1024];
        let t = std::time::Instant::now();
        let out = d.push(&junk);
        assert_eq!(out.chars().count(), junk.len());
        assert!(t.elapsed() < std::time::Duration::from_secs(2), "decoder is not linear");
        // Incomplete trailing character is kept for the next chunk.
        assert_eq!(d.push(b"a\xe2\x98"), "a");
        assert_eq!(d.push(b"\x95"), "☕");
    }

    #[test]
    fn sudo_watch_never_reports_a_marker_twice() {
        // Real marker shapes.
        let plan = super::sudo::plan(crate::model::SudoMethod::SudoI);
        let (tx, mut rx) = mpsc::unbounded_channel();
        let pm = plan.prompt_marker.clone().unwrap();
        let mut w = SudoWatch::new(Some(pm.clone()), plan.start_marker.clone(), plan.end_marker.clone(), tx);
        // Chunk ends exactly at the end of the prompt marker (before the space).
        w.feed(&pm);
        w.feed(b" ");
        w.feed(b"x");
        assert_eq!(rx.try_recv().unwrap(), SudoSignal::PromptSeen);
        assert!(rx.try_recv().is_err(), "prompt reported twice");
    }

    #[test]
    fn sudo_prompt_pending_and_input_gate() {
        let mut sh = Shared::new(ConnSummary::default());
        sh.hold = Some(b" sudo -p '%p password (SSHC%%t%%): ' -i\r\n[sudo: u password (SSHC%t%): ] Password: ".to_vec());
        sh.sudo_input = Some(SudoInput::default());
        assert!(sh.prompt_pending(b"SSHC%t%"));
        assert!(matches!(sh.filter_input(b"typed"), InputGate::Dropped));
        assert!(!sh.sudo_input.unwrap().aborted);
        assert!(matches!(sh.filter_input(b"\x03"), InputGate::Send));
        assert!(sh.sudo_input.unwrap().aborted);
        // Ctrl+C: sudo prints ^C and the shell prompt comes back: no longer pending.
        sh.hold.as_mut().unwrap().extend_from_slice(b"^C\r\nuser@host:~$ ");
        assert!(!sh.prompt_pending(b"SSHC%t%"));
        sh.sudo_input = None;
        assert!(matches!(sh.filter_input(b"ls"), InputGate::Send));
    }

    #[test]
    fn ai_input_hold_lets_ctrl_c_through() {
        let mut sh = test_shared();
        sh.input_hold = true;
        assert!(matches!(sh.filter_input(b"typed"), InputGate::AiTyping));
        assert!(sh.input_hold && !sh.line_dirty, "dropped keys are not on the command line");
        assert!(matches!(sh.filter_input(b"\x03"), InputGate::Send));
        assert!(!sh.input_hold, "Ctrl+C ends the hold");
        assert!(matches!(sh.filter_input(b"ls"), InputGate::Send));
        assert!(sh.line_dirty, "keys sent are");
    }

    #[test]
    fn output_positions_survive_trimming() {
        let mut sh = test_shared();
        Session::display(&mut sh, b"abc", true);
        assert_eq!(sh.total, 3);
        Session::display(&mut sh, b"\x1b[?1049hvim", true);
        assert!(sh.modes.alt);
        Session::display(&mut sh, b"\x1b[?10", true);
        Session::display(&mut sh, b"49l$ ", true);
        assert!(!sh.modes.alt, "sequence split across chunks");
        // Past the limit: trimmed before appending, positions still count every byte.
        let line = [b'x'; 99].iter().chain(b"\n").copied().collect::<Vec<u8>>();
        let before = sh.total;
        for _ in 0..30_000 {
            Session::display(&mut sh, &line, true);
        }
        let total = sh.total;
        assert_eq!(total, before + 30_000 * 100);
        assert!(sh.trimmed && sh.scrollback.len() <= SCROLLBACK_BYTES);
        assert!(sh.scrollback.capacity() <= SCROLLBACK_BYTES, "capacity {}", sh.scrollback.capacity());
        // Asked from a position that left the scrollback: from its first byte.
        let (bytes, start, end) = sh.output_since(0, usize::MAX);
        assert_eq!((start, end), (total - sh.scrollback.len() as u64, total));
        assert_eq!(bytes.len(), sh.scrollback.len());
        let (bytes, start, _) = sh.output_since(total - 150, 1000);
        assert_eq!((bytes.len(), start), (150, total - 150));
        assert_eq!(&bytes[bytes.len() - 100..], &line[..]);
        // A range (assistants' excerpts): exact, clamped to what is kept.
        let first = total - sh.scrollback.len() as u64;
        let all = copy_from(&sh.scrollback, 0);
        let (b, s, e) = sh.output_between(0, first + 250);
        assert_eq!((s, e, b.len()), (first, first + 250, 250));
        for (a, z) in [(first, total), (first + 1, first + 2), (total - 1000, total - 10), (first + 12_345, first + 999_999)] {
            let (b, s, e) = sh.output_between(a, z);
            assert_eq!((s, e), (a, z));
            assert_eq!(b, all[(a - first) as usize..(z - first) as usize]);
        }
        assert!(sh.output_between(total + 5, total + 10).0.is_empty());
        assert!(sh.output_between(total - 5, total - 10).0.is_empty());
        // The replay is the last lines, from a line start.
        let (r, redraw) = Session::replay(&mut sh);
        assert!(r.starts_with('x') && r.lines().count() == REPLAY_LINES && !redraw, "{}", r.lines().count());
    }

    #[test]
    fn copy_range_reads_both_halves() {
        let mut q: VecDeque<u8> = VecDeque::with_capacity(8);
        q.extend(0..8u8);
        q.drain(..5);
        q.extend(8..13u8);
        let v: Vec<u8> = q.iter().copied().collect();
        for from in 0..=v.len() {
            for to in from..=v.len() + 2 {
                assert_eq!(copy_range(&q, from, to), v[from..to.min(v.len())], "{from}..{to}");
            }
        }
        assert!(copy_range(&q, 5, 2).is_empty());
    }

    #[test]
    fn a_scrollback_grows_whole_and_is_wiped() {
        let mut q: VecDeque<u8> = VecDeque::with_capacity(64);
        q.extend(b"old secret ".iter());
        q.drain(..8);
        q.extend([b'x'; 50]);
        let memory = q.capacity();
        wipe(&mut q);
        assert!(q.is_empty() && q.capacity() == memory, "wiped in place, not copied");
        let mut sh = test_shared();
        for _ in 0..1000 {
            Session::display(&mut sh, &[b'y'; 1000], true);
        }
        assert_eq!(sh.scrollback.len(), 1_000_000, "nothing lost when it grows");
        assert!(sh.scrollback.iter().all(|&b| b == b'y'));
    }

    #[test]
    fn a_replay_begins_with_the_modes_of_its_first_line() {
        let line = [b'x'; 99].iter().chain(b"\n").copied().collect::<Vec<u8>>();
        // Everything still there: nothing added, and what came before vim stays on the main screen.
        let mut sh = test_shared();
        Session::display(&mut sh, b"$ vim\r\n\x1b[?1049h\x1b[?1h~", true);
        assert_eq!(Session::replay(&mut sh), ("$ vim\r\n\x1b[?1049h\x1b[?1h~".into(), false));
        // Its start is before the replayed lines, and later before the scrollback.
        for n in [6_000, 30_000] {
            for _ in 0..n {
                Session::display(&mut sh, &line, true);
            }
            let (r, redraw) = Session::replay(&mut sh);
            assert!(r.starts_with("\x1b[?1049h\x1b[?1hx") && redraw, "{:?}", &r[..40]);
        }
        // It ended meanwhile: drawn on its screen, then left.
        Session::display(&mut sh, b"\x1b[?1l\x1b[?1049l$ ", true);
        let (r, redraw) = Session::replay(&mut sh);
        assert!(r.starts_with("\x1b[?1049h") && r.ends_with("\x1b[?1049l$ ") && !redraw);
        // One piece of output larger than the whole scrollback.
        let mut sh = test_shared();
        let big = [b"\x1b[?2004h".to_vec(), line.repeat(SCROLLBACK_BYTES / 100 + 10)].concat();
        Session::display(&mut sh, &big, true);
        assert!(Session::replay(&mut sh).0.starts_with("\x1b[?2004hx"));
    }

    #[test]
    fn a_view_that_falls_behind_catches_up_with_the_end() {
        let events = Arc::new(std::sync::Mutex::new(Vec::<String>::new()));
        let seen = events.clone();
        let ch: Channel<TermEvent> = Channel::new(move |body| {
            if let tauri::ipc::InvokeResponseBody::Json(j) = body {
                seen.lock().unwrap().push(j);
            }
            Ok(())
        });
        let mut sh = test_shared();
        sh.attached = Some((ch, "main".into()));
        let chunk = vec![b'y'; 64 * 1024];
        for _ in 0..40 {
            Session::display(&mut sh, &chunk, true);
        }
        let sent = events.lock().unwrap().len();
        assert!(sh.lagging && sent == ACK_HIGH / chunk.len() + 1, "{sent} sent");
        // Nothing more while it lags; reading from the server goes on into the scrollback.
        Session::display(&mut sh, b"\nlast line\n", true);
        assert_eq!(events.lock().unwrap().len(), sent);
        // Caught up: one message with the end of the scrollback.
        let n = (sh.unacked - ACK_LOW) as u32;
        Session::acked(&mut sh, n);
        let ev = events.lock().unwrap();
        assert_eq!(ev.len(), sent + 1);
        assert!(ev[sent].contains("\"resync\"") && ev[sent].contains("last line"));
        assert!(!sh.lagging && sh.unacked == ACK_LOW);
    }

    #[test]
    fn marker_matches_count_once_across_chunks() {
        let m = b"\x1b]5379;tag\x07";
        assert_eq!(new_matches(b"", b"a\x1b]5379;tag\x07b\x1b]5379;tag\x07", m), 2);
        // Split: counted in the chunk where it ends, not again.
        let t = keep_tail(Vec::new(), b"xx\x1b]53", m.len() - 1);
        assert_eq!(new_matches(b"", b"xx\x1b]53", m), 0);
        assert_eq!(new_matches(&t, b"79;tag\x07yy", m), 1);
        let t2 = keep_tail(t, b"79;tag\x07yy", m.len() - 1);
        assert_eq!(new_matches(&t2, b"zz", m), 0);
    }

}
