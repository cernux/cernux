//! An AI assistant's terminal (D43): a shell on its own channel of the user's SSH connection (like
//! SFTP), with a small shell function that marks where each of the assistant's commands starts
//! and ends and with which exit status, so the assistant gets exactly that command's output.
//!
//! * The function is defined by one hidden line at the start (leading space: kept out of the
//!   history where `HISTCONTROL` ignores such lines). Its markers are OSC 5379 sequences, as for
//!   "Become root" (D41): `printf` renders them from `\033`, so the echoed command never contains
//!   them.
//! * Each command is typed as `__cernux <nonce> '<command>' # <assistant>` (visible, and in the
//!   shell history with the assistant's mark; zsh gets `interactivecomments` first, so `#` starts
//!   a comment there too); multi-line commands go through `printf '%b'` so the interactive shell
//!   reads one line. History expansion (`!`) is turned off first (bash `set +H`, zsh
//!   `nobanghist`): inside the double quotes of the multi-line form it would change the command.
//! * POSIX shells only (bash, zsh, sh, dash, ksh). With fish or csh, or when something between the
//!   shell and Cernux drops the markers (tmux, screen started by login scripts), commands are
//!   refused and the assistant can still type keys and read the screen.

use std::sync::Arc;
use std::time::{Duration, Instant};

use crate::ssh::Session;
use crate::state::AppState;

use super::screen;

/// Output returned to the assistant per call.
pub const MAX_TEXT: usize = 30_000;
/// Output read from the terminal's memory to build that text.
pub const MAX_READ: usize = 512 * 1024;
/// Output looked through per poll for a command's markers.
const POLL_READ: usize = 8 << 20;

pub(crate) struct Job {
    pub nonce: String,
    /// Output position when the command was sent.
    pub sent: u64,
    /// Output position after the start marker (the command's output begins there).
    pub out_start: Option<u64>,
    scan: u64,
    pub done: Option<Done>,
    /// Output given to the assistant up to this position.
    pub reported: u64,
    /// Ctrl+C was sent (Stop, or the assistant's `interrupt`).
    pub interrupted: bool,
    /// The terminal's last line (its prompt) before the command.
    pub prompt: Option<String>,
    pub started: Instant,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Done {
    pub status: Option<i32>,
    pub uid: Option<u32>,
    /// Output position of the end marker.
    pub end: u64,
}

fn find(hay: &[u8], needle: &[u8]) -> Option<usize> {
    if needle.is_empty() {
        return None;
    }
    memchr::memmem::find(hay, needle)
}

fn start_marker(nonce: &str) -> Vec<u8> {
    format!("\x1b]5379;{nonce}-s\x07").into_bytes()
}

fn end_prefix(nonce: &str) -> Vec<u8> {
    format!("\x1b]5379;{nonce}-e;").into_bytes()
}

fn ready_marker(tag: &str) -> Vec<u8> {
    format!("\x1b]5379;{tag}-r\x07").into_bytes()
}

/// The hidden line that defines the helper (`tag` also starts it, so the cut finds the echo).
pub fn setup_line(tag: &str) -> String {
    concat!(
        " : TAG; [ -n \"${BASH_VERSION-}\" ] && set +H; [ -n \"${ZSH_VERSION-}\" ] && setopt interactivecomments nobanghist; ",
        "__cernux() { printf '\\033]5379;%s\\007' \"$1-s\"; eval \"$2\"; set -- \"$1\" \"$?\"; ",
        "printf '\\033]5379;%s;%s;%s\\007' \"$1-e\" \"$2\" \"$(id -u)\"; return \"$2\"; }; ",
        "printf '\\033]5379;%s\\007' TAG-r\r"
    )
    .replace("TAG", tag)
}

/// The line typed for a command (see the module documentation); `mark` is
/// [`super::history_mark`] (only [a-z0-9-]).
pub fn command_line(nonce: &str, cmd: &str, mark: &str) -> Vec<u8> {
    let q = |s: &str| s.replace('\'', "'\\''");
    if cmd.contains('\n') {
        let esc = cmd.replace('\\', "\\\\").replace('\n', "\\n");
        format!("__cernux {nonce} \"$(printf '%b' '{}')\" # {mark}\r", q(&esc)).into_bytes()
    } else {
        format!("__cernux {nonce} '{}' # {mark}\r", q(cmd)).into_bytes()
    }
}

/// The retained output once the helper is defined: what came before our line, a line erase, and
/// what follows the ready marker (the new prompt).
pub fn cut_setup(held: &[u8], tag: &str, ready: &[u8]) -> Vec<u8> {
    let (Some(first), Some(m)) = (find(held, tag.as_bytes()), find(held, ready)) else { return held.to_vec() };
    let line_start = held[..first].iter().rposition(|&b| b == b'\n').map_or(0, |i| i + 1);
    let mut v = held[..line_start].to_vec();
    v.extend_from_slice(b"\r\x1b[2K");
    v.extend_from_slice(&held[m + ready.len()..]);
    v
}

/// Open the terminal of the assistant `name` on `parent`'s connection (its shell is ready).
pub(crate) async fn open(st: &AppState, parent: &Arc<Session>, name: &str) -> Result<Arc<Session>, String> {
    let ch = parent.open_channel().await.map_err(|e| e.to_string())?;
    ch.request_pty(false, "xterm-256color", 120, 32, 0, 0, &[]).await.map_err(|_| "The server refused a terminal for you.".to_string())?;
    ch.request_shell(false).await.map_err(|_| "The server refused a shell for you.".to_string())?;
    let (read, write) = ch.split();
    let title = format!("{} · {}", parent.title, screen::clean_display(name, 40));
    let s = st.sessions.register_child(parent.clone(), title, read, write);
    st.ai.changed();
    s.wait_prompt(Duration::from_millis(400), Duration::from_secs(15)).await;
    Ok(s)
}

/// Define the helper in the terminal's current shell (again after it became root, or left
/// root): whether it works there.
pub(crate) async fn define_helper(st: &AppState, s: &Arc<Session>) -> bool {
    let tag = hex::encode(crate::vault::rand_bytes::<6>());
    let ready = ready_marker(&tag);
    s.start_hold();
    let ok = if s.send(setup_line(&tag).as_bytes()).await.is_ok() {
        let t0 = Instant::now();
        loop {
            if s.held_contains(&ready) {
                break true;
            }
            if t0.elapsed() > Duration::from_secs(8) || s.is_closed() {
                break false;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    } else {
        false
    };
    let unlocked = st.is_unlocked();
    if ok {
        s.release_hold_map(|h| cut_setup(&h, &tag, &ready), unlocked);
    } else {
        s.release_hold(None, b"", unlocked);
    }
    ok
}

impl Job {
    pub fn new(t: &Session) -> Self {
        let sent = t.total();
        Job {
            nonce: hex::encode(crate::vault::rand_bytes::<6>()),
            sent,
            out_start: None,
            scan: sent,
            done: None,
            reported: sent,
            interrupted: false,
            prompt: t.last_line(),
            started: Instant::now(),
        }
    }

    pub fn finished(&self) -> bool {
        self.done.is_some()
    }

    /// Look for the markers in new output; without an end marker, an interrupted command (the
    /// shell drops the rest of the line on Ctrl+C) has ended once its prompt is back.
    pub fn poll(&mut self, t: &Session) {
        if self.done.is_none() {
            self.apply(&t.snapshot(self.scan, POLL_READ));
        }
    }

    /// Where the next poll reads from (None: finished).
    pub fn poll_from(&self) -> Option<u64> {
        self.done.is_none().then_some(self.scan)
    }

    /// `poll` with what was read from the terminal (read without holding the assistants' lock).
    pub fn apply(&mut self, snap: &crate::ssh::Snapshot) {
        if self.done.is_some() {
            return;
        }
        let (bytes, start, end) = (&snap.bytes, snap.start, snap.end);
        let sm = start_marker(&self.nonce);
        let em = end_prefix(&self.nonce);
        if self.out_start.is_none() {
            if let Some(p) = find(&bytes, &sm) {
                self.out_start = Some(start + (p + sm.len()) as u64);
            }
        }
        if let Some(p) = find(&bytes, &em) {
            let rest = &bytes[p + em.len()..];
            match rest.iter().take(40).position(|&b| b == 0x07) {
                Some(q) => {
                    let fields = String::from_utf8_lossy(&rest[..q]);
                    let mut it = fields.split(';');
                    let status = it.next().and_then(|v| v.trim().parse().ok());
                    let uid = it.next().and_then(|v| v.trim().parse().ok());
                    self.done = Some(Done { status, uid, end: start + p as u64 });
                    return;
                }
                // The rest of the marker has not arrived yet.
                None if rest.len() < 40 => {
                    self.scan = start + p as u64;
                    return;
                }
                None => {}
            }
        }
        let keep = (em.len().max(sm.len()) + 40) as u64;
        self.scan = self.scan.max(end.saturating_sub(keep));
        let quiet = snap.quiet;
        let back = snap.last_line.is_some() && snap.last_line == self.prompt;
        if end > self.sent && ((back && quiet >= Duration::from_millis(1500)) || (self.interrupted && quiet >= Duration::from_secs(3) && snap.last_line.is_some())) {
            self.done = Some(Done { status: None, uid: None, end });
        }
    }

    /// The command's output not given to the assistant yet, as text.
    pub fn take_output(&mut self, t: &Session) -> String {
        let Some(from) = self.out_start.or(self.done.map(|_| self.sent)) else { return String::new() };
        let from = from.max(self.reported);
        let to = self.done.map_or_else(|| t.total(), |d| d.end);
        if to <= from {
            return String::new();
        }
        let (bytes, start, _, concealed) = t.output_since_concealed(from, MAX_READ);
        let n = (to.saturating_sub(start) as usize).min(bytes.len());
        self.reported = to;
        let mut text = screen::to_text_from(&bytes[..n], concealed);
        if start > from {
            text = format!("[{} bytes of output no longer available]\n{text}", start - from);
        }
        screen::keep_end(&text, MAX_TEXT)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn command_lines_quote_exactly() {
        assert_eq!(command_line("n1", "echo 'hi' there", "cursor"), b"__cernux n1 'echo '\\''hi'\\'' there' # cursor\r".to_vec());
        let ml = String::from_utf8(command_line("n1", "for i in 1 2\ndo echo \"$i\\n\"\ndone", "claude-code")).unwrap();
        assert_eq!(ml, "__cernux n1 \"$(printf '%b' 'for i in 1 2\\ndo echo \"$i\\\\n\"\\ndone')\" # claude-code\r");
        assert!(!ml[..ml.len() - 1].contains('\r') && !ml.contains('\n'), "one line for the interactive shell");
        let s = setup_line("abc");
        assert!(s.starts_with(" : abc;") && s.ends_with("abc-r\r") && !s.contains('\x1b'));
        assert!(s.contains("set +H") && s.contains("nobanghist") && !s.contains('!'), "history expansion off, and the line has no '!'");
    }

    #[test]
    fn setup_echo_is_cut() {
        let tag = "t1";
        let ready = ready_marker(tag);
        let mut held = b"late motd\r\n : t1; [ -n ... long line wrapped\r\n...; printf '\\033]5379;%s\\007' t1-r\r\n".to_vec();
        held.extend_from_slice(&ready);
        held.extend_from_slice(b"user@h:~$ ");
        assert_eq!(cut_setup(&held, tag, &ready), b"late motd\r\n\r\x1b[2Kuser@h:~$ ".to_vec());
    }

    #[test]
    fn end_marker_parsing() {
        // Marker shapes the helper prints.
        let n = "ab12";
        let mut out = b"__cernux ab12 'ls' # cursor\r\n".to_vec();
        out.extend_from_slice(&start_marker(n));
        out.extend_from_slice(b"file1\r\nfile2\r\n");
        let end_at = out.len();
        out.extend_from_slice(b"\x1b]5379;ab12-e;2;0\x07user@h:~$ ");
        let p = find(&out, &end_prefix(n)).unwrap();
        assert_eq!(p, end_at);
        let s = find(&out, &start_marker(n)).unwrap() + start_marker(n).len();
        assert_eq!(&out[s..p], b"file1\r\nfile2\r\n");
    }
}
