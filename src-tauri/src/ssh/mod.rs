//! SSH session manager (spec §6). The backend owns every session; windows only
//! attach to a session's output stream, so detaching a tab into another window (or
//! locking the app) never interrupts the SSH connection.

pub mod connect;
pub mod legacy_pem;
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

use crate::error::{AppError, AppResult};

/// In-memory scrollback per session (never written to disk).
const SCROLLBACK_BYTES: usize = 2 * 1024 * 1024;

#[derive(Debug, Clone, Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum TermEvent {
    /// Terminal output (UTF-8 decoded incrementally on the backend).
    Data { data: String },
    Closed { reason: String },
    /// The app was locked: the view must hide the terminal and detach.
    Locked,
}

#[derive(Debug, Clone, Serialize)]
pub struct SessionInfo {
    pub id: String,
    pub title: String,
    pub closed: bool,
    pub window: Option<String>,
    pub summary: ConnSummary,
    pub subject: String,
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
    /// `sudo -i` confirmed: the terminal is a root shell (tab badge).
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
        self.pending.extend_from_slice(data);
        let mut out = String::new();
        loop {
            match std::str::from_utf8(&self.pending) {
                Ok(s) => {
                    out.push_str(s);
                    self.pending.clear();
                    break;
                }
                Err(e) => {
                    let valid = e.valid_up_to();
                    out.push_str(std::str::from_utf8(&self.pending[..valid]).unwrap_or_default());
                    match e.error_len() {
                        None => {
                            self.pending.drain(..valid);
                            break;
                        }
                        Some(len) => {
                            out.push('\u{fffd}');
                            self.pending.drain(..valid + len);
                        }
                    }
                }
            }
        }
        out
    }
}

/// Signals from the output reader to a running sudo flow.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SudoSignal {
    PromptSeen,
    Confirmed,
}

pub struct SudoWatch {
    pub prompt_marker: Vec<u8>,
    pub ok_marker: Vec<u8>,
    tail: Vec<u8>,
    pub tx: mpsc::UnboundedSender<SudoSignal>,
}

impl SudoWatch {
    pub fn new(prompt_marker: Vec<u8>, ok_marker: Vec<u8>, tx: mpsc::UnboundedSender<SudoSignal>) -> Self {
        SudoWatch { prompt_marker, ok_marker, tail: Vec::new(), tx }
    }

    /// Scan output (handles markers split across chunks).
    pub fn feed(&mut self, data: &[u8]) {
        let mut window = std::mem::take(&mut self.tail);
        window.extend_from_slice(data);
        let count = |hay: &[u8], needle: &[u8]| hay.windows(needle.len()).filter(|w| *w == needle).count();
        for _ in 0..count(&window, &self.prompt_marker) {
            let _ = self.tx.send(SudoSignal::PromptSeen);
        }
        if count(&window, &self.ok_marker) > 0 {
            let _ = self.tx.send(SudoSignal::Confirmed);
        }
        // Keep a tail shorter than the markers so a match is never reported twice.
        let keep = self.prompt_marker.len().max(self.ok_marker.len()).saturating_sub(1);
        self.tail = window[window.len().saturating_sub(keep)..].to_vec();
    }
}

struct Shared {
    /// While Some, output is retained instead of displayed (sudo flow).
    hold: Option<Vec<u8>>,
    last_output: std::time::Instant,
    summary: ConnSummary,
    scrollback: VecDeque<u8>,
    attached: Option<(Channel<TermEvent>, String)>,
    decoder: Utf8Stream,
    closed: Option<String>,
    sudo: Option<SudoWatch>,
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
    let text = String::from_utf8_lossy(tail);
    // Strip ANSI CSI/OSC sequences.
    let mut clean = String::with_capacity(text.len());
    let mut it = text.chars().peekable();
    while let Some(c) = it.next() {
        if c == '\u{1b}' {
            match it.peek() {
                Some('[') => {
                    it.next();
                    while let Some(x) = it.next() {
                        if ('@'..='~').contains(&x) {
                            break;
                        }
                    }
                }
                Some(']') => {
                    while let Some(x) = it.next() {
                        if x == '\u{7}' {
                            break;
                        }
                    }
                }
                _ => {}
            }
            continue;
        }
        clean.push(c);
    }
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
    handle: AsyncMutex<Option<Handle<connect::ClientHandler>>>,
    shared: std::sync::Mutex<Shared>,
}

impl Session {
    fn on_output(&self, data: &[u8], unlocked: bool) {
        let mut sh = self.shared.lock().unwrap_or_else(|e| e.into_inner());
        sh.last_output = std::time::Instant::now();
        if let Some(w) = sh.sudo.as_mut() {
            w.feed(data);
        }
        if let Some(h) = sh.hold.as_mut() {
            h.extend_from_slice(data);
            if h.len() <= 256 * 1024 {
                return;
            }
            // Safety valve: never retain unbounded output.
            let all = sh.hold.take().unwrap_or_default();
            Self::display(&mut sh, &all, unlocked);
            return;
        }
        Self::display(&mut sh, data, unlocked);
    }

    /// Append to scrollback and forward to the attached view.
    fn display(sh: &mut Shared, data: &[u8], unlocked: bool) {
        sh.scrollback.extend(data.iter().copied());
        let excess = sh.scrollback.len().saturating_sub(SCROLLBACK_BYTES);
        if excess > 0 {
            sh.scrollback.drain(..excess);
        }
        if unlocked && sh.attached.is_some() {
            let text = sh.decoder.push(data);
            if !text.is_empty() {
                let failed = sh.attached.as_ref().map(|(ch, _)| ch.send(TermEvent::Data { data: text }).is_err()).unwrap_or(false);
                if failed {
                    sh.attached = None;
                }
            }
        }
    }

    fn mark_closed(&self, reason: String) {
        let mut sh = self.shared.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(held) = sh.hold.take() {
            Self::display(&mut sh, &held, true);
        }
        sh.closed = Some(reason.clone());
        sh.sudo = None;
        if let Some((ch, _)) = &sh.attached {
            let _ = ch.send(TermEvent::Closed { reason });
        }
    }

    /// Start retaining output (not displayed, not in scrollback).
    pub fn start_hold(&self) {
        self.shared.lock().unwrap_or_else(|e| e.into_inner()).hold = Some(Vec::new());
    }

    /// Stop retaining output. With `drop_through`, everything up to and including the line
    /// containing that marker is discarded and `prefix` is shown instead; otherwise all the
    /// retained output is shown unchanged.
    pub fn release_hold(&self, drop_through: Option<&[u8]>, prefix: &[u8], unlocked: bool) {
        let mut sh = self.shared.lock().unwrap_or_else(|e| e.into_inner());
        let Some(held) = sh.hold.take() else { return };
        let shown: Vec<u8> = match drop_through.and_then(|m| held.windows(m.len()).position(|w| w == m).map(|p| (p, m.len()))) {
            Some((pos, len)) => {
                let after = pos + len;
                let line_end = held[after..].iter().position(|&b| b == b'\n').map(|i| after + i + 1).unwrap_or(held.len());
                let mut v = prefix.to_vec();
                v.extend_from_slice(&held[line_end..]);
                v
            }
            None => held,
        };
        Self::display(&mut sh, &shown, unlocked);
    }

    /// Wait until no output arrived for `quiet` (max `max`): the shell is ready.
    pub async fn wait_quiet(&self, quiet: std::time::Duration, max: std::time::Duration) {
        let start = std::time::Instant::now();
        loop {
            let last = self.shared.lock().unwrap_or_else(|e| e.into_inner()).last_output;
            if last.elapsed() >= quiet || start.elapsed() >= max {
                return;
            }
            tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        }
    }

    pub fn set_sudo_summary(&self, text: String) {
        self.shared.lock().unwrap_or_else(|e| e.into_inner()).summary.sudo = Some(text);
    }

    pub fn set_elevated(&self) {
        self.shared.lock().unwrap_or_else(|e| e.into_inner()).summary.elevated = true;
    }

    /// Last bytes of the terminal output (for the password-prompt safety check).
    pub fn tail(&self, n: usize) -> Vec<u8> {
        let sh = self.shared.lock().unwrap_or_else(|e| e.into_inner());
        let len = sh.scrollback.len();
        sh.scrollback.iter().skip(len.saturating_sub(n)).copied().collect()
    }

    /// A new channel on this session's authenticated connection (e.g. for SFTP).
    pub async fn open_channel(&self) -> AppResult<russh::Channel<Msg>> {
        let g = self.handle.lock().await;
        let h = g.as_ref().ok_or_else(|| AppError::invalid("The session is closed."))?;
        h.channel_open_session().await.map_err(|_| AppError::Other("Could not open a channel on this connection.".into()))
    }

    pub fn summary(&self) -> ConnSummary {
        self.shared.lock().unwrap_or_else(|e| e.into_inner()).summary.clone()
    }

    pub fn set_sudo_watch(&self, w: Option<SudoWatch>) {
        self.shared.lock().unwrap_or_else(|e| e.into_inner()).sudo = w;
    }

    pub async fn send(&self, data: &[u8]) -> AppResult<()> {
        if self.is_closed() {
            return Err(AppError::invalid("The session is closed."));
        }
        self.writer
            .lock()
            .await
            .data_bytes(data.to_vec())
            .await
            .map_err(|_| AppError::Other("The SSH channel is closed.".into()))
    }

    pub fn is_closed(&self) -> bool {
        self.shared.lock().unwrap_or_else(|e| e.into_inner()).closed.is_some()
    }

    fn info(&self) -> SessionInfo {
        let sh = self.shared.lock().unwrap_or_else(|e| e.into_inner());
        SessionInfo {
            id: self.id.clone(),
            title: self.title.clone(),
            closed: sh.closed.is_some(),
            window: sh.attached.as_ref().map(|(_, w)| w.clone()),
            summary: sh.summary.clone(),
            subject: self.meta.subject.clone(),
        }
    }

    async fn disconnect(&self) {
        let _ = self.writer.lock().await.eof().await;
        if let Some(h) = self.handle.lock().await.take() {
            let _ = h.disconnect(Disconnect::ByApplication, "", "en").await;
        }
        self.mark_closed("Disconnected.".into());
    }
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

    /// Register a new session and start its output reader.
    pub fn register(
        &self,
        title: String,
        summary: ConnSummary,
        meta: SessionMeta,
        handle: Handle<connect::ClientHandler>,
        read: ChannelReadHalf,
        write: ChannelWriteHalf<Msg>,
    ) -> Arc<Session> {
        let s = Arc::new(Session {
            id: uuid::Uuid::new_v4().to_string(),
            title,
            meta,
            writer: AsyncMutex::new(write),
            handle: AsyncMutex::new(Some(handle)),
            shared: std::sync::Mutex::new(Shared {
                hold: None,
                last_output: std::time::Instant::now(),
                summary,
                scrollback: VecDeque::new(),
                attached: None,
                decoder: Utf8Stream::default(),
                closed: None,
                sudo: None,
            }),
        });
        self.map().insert(s.id.clone(), s.clone());
        let unlocked = self.unlocked.clone();
        let sess = s.clone();
        tokio::spawn(async move {
            let mut read = read;
            let mut exit: Option<u32> = None;
            loop {
                match read.wait().await {
                    Some(ChannelMsg::Data { data }) => sess.on_output(&data, unlocked.load(Ordering::SeqCst)),
                    Some(ChannelMsg::ExtendedData { data, .. }) => sess.on_output(&data, unlocked.load(Ordering::SeqCst)),
                    Some(ChannelMsg::ExitStatus { exit_status }) => exit = Some(exit_status),
                    Some(ChannelMsg::Close) | None => break,
                    _ => {}
                }
            }
            let reason = match exit {
                Some(c) => format!("Connection closed (exit status {c})."),
                None => "Connection closed.".to_string(),
            };
            sess.mark_closed(reason);
        });
        s
    }

    /// Attach a window's view. Scrollback is replayed through the same channel so
    /// ordering with live output is preserved.
    pub fn attach(&self, id: &str, ch: Channel<TermEvent>, window: String) -> AppResult<()> {
        let s = self.get(id)?;
        let mut sh = s.shared.lock().unwrap_or_else(|e| e.into_inner());
        if let Some((old, _)) = sh.attached.take() {
            let _ = old.send(TermEvent::Closed { reason: "Moved to another window.".into() });
        }
        let (a, b) = sh.scrollback.as_slices();
        let mut replay = Vec::with_capacity(a.len() + b.len());
        replay.extend_from_slice(a);
        replay.extend_from_slice(b);
        sh.decoder = Utf8Stream::default();
        let text = String::from_utf8_lossy(&replay).to_string();
        if !text.is_empty() {
            let _ = ch.send(TermEvent::Data { data: text });
        }
        if let Some(reason) = &sh.closed {
            let _ = ch.send(TermEvent::Closed { reason: reason.clone() });
        }
        sh.attached = Some((ch, window));
        Ok(())
    }

    pub fn unlocked(&self) -> bool {
        self.unlocked.load(Ordering::SeqCst)
    }

    pub fn detach_window(&self, window: &str) {
        for s in self.map().values() {
            let mut sh = s.shared.lock().unwrap_or_else(|e| e.into_inner());
            if sh.attached.as_ref().is_some_and(|(_, w)| w == window) {
                sh.attached = None;
            }
        }
    }

    pub fn list(&self) -> Vec<SessionInfo> {
        self.map().values().map(|s| s.info()).collect()
    }

    pub async fn resize(&self, id: &str, cols: u32, rows: u32) -> AppResult<()> {
        let s = self.get(id)?;
        let cols = cols.clamp(2, 1000);
        let rows = rows.clamp(2, 500);
        let _ = s.writer.lock().await.window_change(cols, rows, 0, 0).await;
        Ok(())
    }

    pub async fn close(&self, id: &str) -> AppResult<()> {
        let s = self.map().remove(id);
        if let Some(s) = s {
            s.disconnect().await;
        }
        Ok(())
    }

    /// On lock: detach every view (no output reaches any window while locked) and
    /// optionally disconnect everything (setting `disconnect_on_lock`).
    pub async fn on_lock(&self, disconnect: bool) {
        let all: Vec<Arc<Session>> = self.map().values().cloned().collect();
        for s in &all {
            let mut sh = s.shared.lock().unwrap_or_else(|e| e.into_inner());
            if let Some((ch, _)) = sh.attached.take() {
                let _ = ch.send(TermEvent::Locked);
            }
            sh.sudo = None;
            // An interrupted sudo flow must not keep output hidden (goes to scrollback).
            if let Some(held) = sh.hold.take() {
                Session::display(&mut sh, &held, false);
            }
        }
        if disconnect {
            for s in all {
                self.close(&s.id).await.ok();
            }
        }
    }

    pub async fn close_all(&self) {
        let ids: Vec<String> = self.map().keys().cloned().collect();
        for id in ids {
            let _ = self.close(&id).await;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hold_release_drops_exchange_on_success_only() {
        let mut sh = Shared {
            hold: None,
            last_output: std::time::Instant::now(),
            summary: ConnSummary::default(),
            scrollback: VecDeque::new(),
            attached: None,
            decoder: Utf8Stream::default(),
            closed: None,
            sudo: None,
        };
        // emulate: user prompt shown, then held exchange, then release on success
        Session::display(&mut sh, b"user@h:~$ ", true);
        let held = b" sudo -p 'SSHC%%ab%%: ' true && printf 'SSHC_%s_OK\\n' ab && sudo -i\r\n[sudo: SSHC%ab%: ] Password: \r\nSSHC_ab_OK\r\nroot@h:~# ".to_vec();
        let pos = held.windows(7).position(|w| w == b"SSHC_ab").unwrap();
        let end = pos + held[pos..].iter().position(|&b| b == b'\n').unwrap() + 1;
        let mut shown = b"\r\x1b[2K".to_vec();
        shown.extend_from_slice(&held[end..]);
        Session::display(&mut sh, &shown, true);
        let all: Vec<u8> = sh.scrollback.iter().copied().collect();
        let text = String::from_utf8_lossy(&all);
        assert!(!text.contains("SSHC"), "{text}");
        assert!(text.ends_with("root@h:~# "));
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
        let mut w = SudoWatch::new(b"SSHC%abc%:".to_vec(), b"SSHC_abc_OK".to_vec(), tx);
        // Echo of the typed command must not trigger anything.
        w.feed(b" sudo -p 'SSHC%%abc%%: ' true && printf 'SSHC_%s_OK\\n' abc\r\n");
        assert!(rx.try_recv().is_err());
        // Marker split across two chunks.
        w.feed(b"SSHC%a");
        w.feed(b"bc%: ");
        assert_eq!(rx.try_recv().unwrap(), SudoSignal::PromptSeen);
        assert!(rx.try_recv().is_err());
        // A fake generic prompt does nothing.
        w.feed(b"Password: ");
        assert!(rx.try_recv().is_err());
        w.feed(b"\r\nSSHC_abc_OK\r\n");
        assert_eq!(rx.try_recv().unwrap(), SudoSignal::Confirmed);
    }
}
