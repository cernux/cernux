//! An AI assistant's terminal (D43): a shell on its own channel of the user's SSH connection (like
//! SFTP), with a small shell function that marks where each of the assistant's commands starts
//! and ends and with which exit status, so the assistant gets exactly that command's output.
//!
//! * The functions are defined by hidden lines at the start. Their markers are OSC 5379 sequences,
//!   as for "Become root" (D41): `printf` renders them from `\033`, so the echoed command never
//!   contains them.
//! * Each command is typed as ` __cernux <nonce> '<command>' ' # <assistant>'; eval "$__cernux_c";
//!   __cernux_e`: `eval` at the prompt itself, so that the command behaves as if typed there (`$?`,
//!   `declare`, `set --`). A multi-line one goes through `printf '%b'`, so the interactive shell
//!   reads one line. History expansion (`!`) is turned off first (bash `set +H`, zsh
//!   `nobanghist`).
//! * What the terminal shows instead of that line is the command alone ([`clean_echo`]), and what
//!   the history keeps is `<command> # <assistant>` (bash and zsh; other shells keep the line).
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
    /// `blind_end` was told.
    blind_told: bool,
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

fn ready_prefix(tag: &str) -> Vec<u8> {
    format!("\x1b]5379;{tag}-r;").into_bytes()
}

/// Longest line typed in a shell other than bash and zsh: their line editors stop at about 1000
/// characters (busybox), or the terminal itself at 4096 (dash). Longer commands go in pieces.
const SHORT_LINE: usize = 900;
/// Longest wait for a command line to be read by the shell (then what it echoed is shown as it is).
const ECHO_WAIT: Duration = Duration::from_secs(5);

/// The hidden lines that define the helper (`tag` starts them, so the cut finds the echo). The
/// last one prints the ready marker, with "l" when the shell reads long lines (bash, zsh), the
/// user id and the shell's key. `key`: given to a shell Cernux opened, in a variable that is not
/// exported, so that a shell started from it (maybe on another server) does not have it.
pub fn setup_lines(tag: &str, key: Option<&str>) -> String {
    concat!(
        " : TAG; [ -n \"${BASH_VERSION-}\" ] && set +H; [ -n \"${ZSH_VERSION-}\" ] && eval 'setopt interactivecomments nobanghist; ",
        "__cernux_z() { [[ $1 != *__cernux* ]] }; typeset -ga zshaddhistory_functions; zshaddhistory_functions=(${zshaddhistory_functions:#__cernux_z} __cernux_z)'\r",
        " __cernux_o() { printf '\\033]5379;%s\\007' \"$1\"; }; __cernux_h() { :; }; ",
        "__cernux() { set -- \"$?\" \"$@\"; __cernux_n=$2; __cernux_c=$3; __cernux_h \"$3$4\"; __cernux_o \"$2-s\"; return \"$1\"; }; ",
        "__cernux_e() { set -- \"$?\"; __cernux_o \"$__cernux_n-e;$1;$(id -u)\"; return \"$1\"; }; ",
        "__cernux_a() { __cernux_b=$__cernux_b$(printf '%b.' \"$2\"); __cernux_b=${__cernux_b%.}; __cernux_o \"$1\"; }\r",
        // The history: the command with its mark, not these lines (bash: the line being run is
        // replaced by `history -s`; the ones above are taken out here).
        " __cernux_l=s; [ -n \"${ZSH_VERSION-}\" ] && __cernux_l=l && __cernux_h() { print -rs -- \"$1\"; }; ",
        "[ -n \"${BASH_VERSION-}\" ] && __cernux_l=l && __cernux_h() { history -s -- \"$1\"; } && ",
        "while __cernux_c=$(HISTTIMEFORMAT= history 1) && case $__cernux_c in *__cernux_*|*' : TAG;'*) ;; *) false;; esac; do ",
        "__cernux_c=${__cernux_c#\"${__cernux_c%%[0-9]*}\"}; history -d \"${__cernux_c%%[!0-9]*}\" || break; done 2>/dev/null; ",
        "KEY__cernux_o \"TAG-r;$__cernux_l;$(id -u);${__cernux_k-}\"\r"
    )
    .replace("TAG", tag)
    .replace("KEY", &key.map(|k| format!("__cernux_k={k}; ")).unwrap_or_default())
}

/// `s` in single quotes.
fn quoted(s: &str) -> String {
    format!("'{}'", s.replace('\'', "'\\''"))
}

/// `s` for `printf '%b'`, in single quotes and on one line.
fn escaped(s: &str) -> String {
    quoted(&s.replace('\\', "\\\\").replace('\n', "\\n"))
}

/// The line typed for a command (see the module documentation); `mark` is
/// [`super::history_mark`] (only [a-z0-9-]).
pub fn command_line(nonce: &str, cmd: &str, mark: &str) -> String {
    let arg = if cmd.contains('\n') { format!("\"$(printf '%b' {})\"", escaped(cmd)) } else { quoted(cmd) };
    typed_line(nonce, &arg, cmd, mark)
}

fn typed_line(nonce: &str, arg: &str, cmd: &str, mark: &str) -> String {
    // On a line of its own after several lines: the last one may end a here-document.
    let mark = if cmd.contains('\n') { format!("\"$(printf '\\n# {mark}')\"") } else { format!("' # {mark}'") };
    format!(" __cernux {nonce} {arg} {mark}; eval \"$__cernux_c\"; __cernux_e\r")
}

/// The same for a shell that reads short lines only: the lines that hand the command over in
/// pieces, each with the marker that confirms it, and the line that runs it.
fn command_in_pieces(nonce: &str, cmd: &str, mark: &str) -> (Vec<(String, Vec<u8>)>, String) {
    let mut pieces = Vec::new();
    let mut rest = cmd;
    while !rest.is_empty() {
        let mut n = rest.len().min(SHORT_LINE / 2);
        while !rest.is_char_boundary(n) || (n > 1 && escaped(&rest[..n]).len() > SHORT_LINE - 100) {
            n -= 1;
        }
        let (piece, r) = rest.split_at(n);
        let ack = format!("{nonce}-a{}", pieces.len());
        let start = if pieces.is_empty() { "__cernux_b=; " } else { "" };
        pieces.push((format!(" {start}__cernux_a {ack} {}\r", escaped(piece)), format!("\x1b]5379;{ack}\x07").into_bytes()));
        rest = r;
    }
    (pieces, typed_line(nonce, "\"$__cernux_b\"", cmd, mark))
}

/// The end of the escape sequence that starts at `i` (exclusive).
fn escape_end(b: &[u8], i: usize) -> usize {
    let until = |from: usize, f: &dyn Fn(u8) -> bool| b[from.min(b.len())..].iter().position(|&c| f(c)).map_or(b.len(), |p| from + p + 1);
    match b.get(i + 1) {
        Some(b'[') => until(i + 2, &|c| (0x40..=0x7e).contains(&c)),
        Some(b']' | b'P' | b'X' | b'^' | b'_') => {
            let mut j = i + 2;
            while j < b.len() {
                match b[j] {
                    0x07 => return j + 1,
                    0x1b => return (j + 2).min(b.len()),
                    _ => j += 1,
                }
            }
            j
        }
        Some(0x20..=0x2f) => until(i + 2, &|c| !(0x20..=0x2f).contains(&c)),
        _ => (i + 2).min(b.len()),
    }
}

/// The visible characters of `b` other than spaces, with their positions; and its escape
/// sequences that change a mode of the terminal (bracketed paste, cursor keys...).
fn visible(b: &[u8]) -> (Vec<u8>, Vec<usize>, Vec<u8>) {
    let (mut chars, mut at, mut modes) = (Vec::new(), Vec::new(), Vec::new());
    let mut i = 0;
    while i < b.len() {
        match b[i] {
            0x1b => {
                let end = escape_end(b, i);
                let seq = &b[i..end];
                let csi_mode = matches!(seq.get(2), Some(b'?' | b'>' | b'<' | b'=')) && seq.get(1) == Some(&b'[');
                if csi_mode || matches!(seq.get(1), Some(b'=' | b'>')) {
                    modes.extend_from_slice(seq);
                }
                i = end;
            }
            0..=0x20 | 0x7f => i += 1,
            c => {
                chars.push(c);
                at.push(i);
                i += 1;
            }
        }
    }
    (chars, at, modes)
}

/// What the terminal shows for a command: the command alone, in place of the echo of the line
/// typed for it.
pub(crate) struct EchoSwap {
    /// Printed by the helper when the command starts: the echo is over.
    marker: Vec<u8>,
    /// Empty when it was typed in pieces (all of it is the echo).
    typed: String,
    cmd: String,
}

impl EchoSwap {
    /// The output held back so far as it is to be shown, once it has the whole echo.
    pub fn apply(&self, held: &[u8]) -> Option<Vec<u8>> {
        let m = find(held, &self.marker)?;
        let mut v = clean_echo(&held[..m], &self.typed, &self.cmd);
        v.extend_from_slice(&held[m..]);
        Some(v)
    }
}

/// `echo` (what came between typing `typed` and its start) with the command in place of the line.
/// Output of other programs before or after it stays; so do the terminal modes the shell changed.
fn clean_echo(echo: &[u8], typed: &str, cmd: &str) -> Vec<u8> {
    let shown = cmd.replace('\n', "\r\n> ");
    let (chars, at, modes) = visible(echo);
    let (line, _, _) = visible(typed.as_bytes());
    let (Some(first), Some(last)) = (find(&chars, &line), memchr::memmem::rfind(&chars, &line)) else {
        // Redrawn, broken or not echoed: all of it is the echo.
        return [&modes, shown.as_bytes(), b"\r\n"].concat();
    };
    // Up to the line break of Enter it is still the same line (some shells colour it again).
    let (start, last) = (at[first], at[last + line.len() - 1] + 1);
    let end = echo[last..].iter().position(|&b| b == b'\n').map_or(echo.len(), |i| last + i + 1);
    let before = echo[..start].strip_suffix(b" ").unwrap_or(&echo[..start]);
    let (_, _, modes) = visible(&echo[start..end]);
    [before, &modes, shown.as_bytes(), b"\r\n", &echo[end..]].concat()
}

/// Type a command in the assistant's terminal `t`; returns once the shell has read it (or did
/// not within `ECHO_WAIT`).
pub(crate) async fn send_command(st: &AppState, t: &Arc<Session>, nonce: &str, cmd: &str, mark: &str, short_lines: bool) -> Result<(), String> {
    let mut line = command_line(nonce, cmd, mark);
    let mut pieces = Vec::new();
    if short_lines && line.len() > SHORT_LINE {
        (pieces, line) = command_in_pieces(nonce, cmd, mark);
    }
    let typed = if pieces.is_empty() { line.clone() } else { String::new() };
    /// However this ends (also when the call is cancelled), what is held back is shown.
    struct Held<'a>(&'a AppState, &'a Session);
    impl Drop for Held<'_> {
        fn drop(&mut self) {
            self.1.end_echo(self.0.is_unlocked());
        }
    }
    t.hold_echo(EchoSwap { marker: start_marker(nonce), typed, cmd: cmd.into() });
    let _held = Held(st, t);
    let failed = |e| format!("Could not send the command: {e}");
    for (piece, ack) in pieces {
        t.send(piece.as_bytes()).await.map_err(failed)?;
        let t0 = Instant::now();
        while !t.held_contains(&ack) {
            if t0.elapsed() > ECHO_WAIT || t.is_closed() {
                let _ = t.send(b"\x03").await;
                return Err("The server's shell did not take this long command: nothing was run. Put it in a file first, or use shorter commands.".into());
            }
            tokio::time::sleep(Duration::from_millis(15)).await;
        }
    }
    t.send(line.as_bytes()).await.map_err(failed)?;
    let t0 = Instant::now();
    while t.echo_held() && t0.elapsed() < ECHO_WAIT + Duration::from_millis(line.len() as u64) && !t.is_closed() {
        tokio::time::sleep(Duration::from_millis(15)).await;
    }
    Ok(())
}

/// A line that looks like a shell's prompt (not `50%` or `####` of a progress bar, nor the `>` of
/// other programs).
pub(crate) fn shell_prompt(line: &str) -> bool {
    let mut end = line.trim_end().chars().rev();
    match (end.next(), end.next()) {
        (Some('$'), _) => line.len() < 200,
        (Some(c @ ('#' | '%')), before) => line.len() < 200 && !before.is_some_and(|b| b == c || b.is_ascii_digit()),
        _ => false,
    }
}

/// The same prompt: equal but for its digits (a clock, the last exit status, a counter) and the
/// signs before its first letter (`1|user@host:~ $` after a failure, in mksh).
pub(crate) fn same_prompt(a: &str, b: &str) -> bool {
    let shape = |s: &str| -> String {
        let s: String = s.chars().filter(|c| !c.is_ascii_digit()).collect();
        let t = s.trim_start_matches(|c: char| !c.is_alphanumeric());
        if t.is_empty() { s } else { t.to_string() }
    };
    shape(a) == shape(b)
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

/// The same when the helper could not be defined: the last line only (the prompt after Ctrl+C).
/// Everything stays when a full-screen program (tmux) took our lines: its drawing is one piece.
fn cut_failed_setup(held: &[u8], tag: &str) -> Vec<u8> {
    let Some(first) = find(held, tag.as_bytes()) else { return held.to_vec() };
    if find(held, b"\x1b[?1049h").is_some() || find(held, b"\x1b[?47h").is_some() {
        return held.to_vec();
    }
    let line_start = held[..first].iter().rposition(|&b| b == b'\n').map_or(0, |i| i + 1);
    let last = held[first..].iter().rposition(|&b| b == b'\n').map_or(held.len(), |i| first + i + 1);
    let (_, _, modes) = visible(&held[line_start..last]);
    [&held[..line_start], b"\r\x1b[2K", &modes, &held[last..]].concat()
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

/// What the helper found in the shell where it was defined.
pub(crate) struct Helper {
    /// The shell reads short lines only.
    pub short_lines: bool,
    pub uid: Option<u32>,
    /// It has the terminal's key: a shell Cernux opened, not one started by a command in it.
    pub own_shell: bool,
    /// The ready marker, whole.
    marker: Vec<u8>,
}

/// The ready marker of `tag` in `held`, once whole.
fn read_ready(held: &[u8], tag: &str, key: &str) -> Option<Helper> {
    let prefix = ready_prefix(tag);
    let at = find(held, &prefix)?;
    let rest = &held[at + prefix.len()..];
    let end = rest.iter().take(200).position(|&b| b == 0x07)?;
    let text = String::from_utf8_lossy(&rest[..end]);
    let mut it = text.split(';');
    let short_lines = it.next() != Some("l");
    let uid = it.next().and_then(|v| v.trim().parse().ok());
    Some(Helper { short_lines, uid, own_shell: it.next() == Some(key), marker: held[at..at + prefix.len() + end + 1].to_vec() })
}

/// Define the helper in the terminal's current shell (again after it became root, left root, or
/// may be another one): None when it does not work there. `key`: the terminal's; given to the
/// shell when `give` (the one Cernux opened, before anything ran in it), else only looked for.
pub(crate) async fn define_helper(st: &AppState, s: &Arc<Session>, key: &str, give: bool) -> Option<Helper> {
    let tag = hex::encode(crate::vault::rand_bytes::<6>());
    s.start_hold();
    let found = if s.send(setup_lines(&tag, give.then_some(key)).as_bytes()).await.is_ok() {
        let t0 = Instant::now();
        loop {
            if let Some(h) = s.with_held(|h| read_ready(h, &tag, key)) {
                break Some(h);
            }
            if t0.elapsed() > Duration::from_secs(8) || s.is_closed() {
                break None;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    } else {
        None
    };
    if found.is_none() && !s.is_closed() {
        // Not a POSIX shell (fish, tcsh): whatever it made of our lines is ended with Ctrl+C, and
        // only its new prompt is shown.
        let _ = s.send(b"\x03").await;
        tokio::time::sleep(Duration::from_millis(600)).await;
    }
    let unlocked = st.is_unlocked();
    match &found {
        Some(x) => s.release_hold_map(|h| cut_setup(&h, &tag, &x.marker), unlocked),
        None => s.release_hold_map(|h| cut_failed_setup(&h, &tag), unlocked),
    }
    found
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
            blind_told: false,
        }
    }

    pub fn finished(&self) -> bool {
        self.done.is_some()
    }

    /// It ended without an exit status (told once).
    pub fn blind_end(&mut self) -> bool {
        let blind = self.done.is_some_and(|d| d.status.is_none());
        blind && !std::mem::replace(&mut self.blind_told, true)
    }

    /// The command is over but its shell has no helper (any more): the command replaced it
    /// (`exec bash`), or was typed in a shell started meanwhile. (Ctrl+C in the tab also ends
    /// here: the helper is then only defined again.)
    pub fn shell_changed(&self) -> bool {
        self.done.is_some_and(|d| d.status.is_none()) && !self.interrupted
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
        let back = matches!((&snap.last_line, &self.prompt), (Some(a), Some(b)) if same_prompt(a, b));
        // `exec bash`: another shell, with its own prompt.
        let other = self.out_start.is_some() && snap.last_line.as_deref().is_some_and(shell_prompt);
        if end > self.sent && ((back && quiet >= Duration::from_millis(1500)) || (other && quiet >= Duration::from_secs(4)) || (self.interrupted && quiet >= Duration::from_secs(3) && snap.last_line.is_some())) {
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
        assert_eq!(command_line("n1", "echo 'hi' there", "cursor"), " __cernux n1 'echo '\\''hi'\\'' there' ' # cursor'; eval \"$__cernux_c\"; __cernux_e\r");
        let ml = command_line("n1", "for i in 1 2\ndo echo \"$i\\n\"\ndone", "claude-code");
        assert_eq!(
            ml,
            " __cernux n1 \"$(printf '%b' 'for i in 1 2\\ndo echo \"$i\\\\n\"\\ndone')\" \"$(printf '\\n# claude-code')\"; eval \"$__cernux_c\"; __cernux_e\r"
        );
        assert!(!ml[..ml.len() - 1].contains('\r') && !ml.contains('\n'), "one line for the interactive shell");
        let s = setup_lines("abc", Some("0123456789abcdef"));
        assert!(s.starts_with(" : abc;") && s.ends_with("\r") && !s.contains('\x1b') && !s.contains('\n'));
        assert!(s.split('\r').all(|l| l.len() < SHORT_LINE), "every shell reads them whole");
        assert!(s.contains("__cernux_k=0123456789abcdef; ") && !setup_lines("abc", None).contains("__cernux_k="), "the key goes to Cernux's own shells only");
        assert!(s.split('\r').next().unwrap().contains("set +H"), "history expansion is off before any '!' is typed");
        assert!(!s.split('\r').next().unwrap().replace("!= ", "").contains('!'));
    }

    #[test]
    fn long_commands_in_pieces() {
        let cmd = format!("echo '{}' \\\n{}", "é'\\".repeat(400), "x".repeat(3000));
        let (pieces, line) = command_in_pieces("n", &cmd, "cursor");
        assert!(pieces.len() > 3 && pieces.iter().all(|(l, _)| l.len() <= SHORT_LINE) && line.len() < SHORT_LINE);
        // What `printf '%b'` makes of the quoted pieces is the command.
        let mut got = String::new();
        for (l, _) in &pieces {
            let q = l.split_once('\'').unwrap().1.strip_suffix("'\r").unwrap().replace("'\\''", "'");
            let mut it = q.chars();
            while let Some(c) = it.next() {
                got.push(if c != '\\' { c } else if it.next() == Some('n') { '\n' } else { '\\' });
            }
        }
        assert_eq!(got, cmd);
    }

    #[test]
    fn the_echo_shows_the_command_alone() {
        let cmd = "df -h | grep 'x y'";
        let line = command_line("ab12", cmd, "cursor");
        let typed = line.trim_end();
        let swap = EchoSwap { marker: start_marker("ab12"), typed: line.clone(), cmd: cmd.into() };
        let m = start_marker("ab12");
        let show = |echo: &[u8]| String::from_utf8(swap.apply(&[echo, &m, b"out"].concat()).unwrap()).unwrap();
        let mk = String::from_utf8(m.clone()).unwrap();
        // readline: wrapped at the edge (" \r"), bracketed paste turned off after Enter.
        let (a, b) = typed.split_at(30);
        assert_eq!(show(format!(" {} \r{}\r\n\x1b[?2004l\r", a.trim_start(), b).as_bytes()), format!("{cmd}\r\n\x1b[?2004l\r{mk}out"));
        // Output of a background program around it stays.
        assert_eq!(show(format!("[1] done\r\n{typed}\r\nlate\r\n").as_bytes()), format!("[1] done\r\n{cmd}\r\nlate\r\n{mk}out"));
        // Coloured again by zsh-syntax-highlighting.
        assert_eq!(show(format!("{typed}\x1b[80D\x1b[32m_\x1b[32m_c\x1b[14C\x1b[?2004l\r\r\nlate\r\n").as_bytes()), format!("\x1b[?2004l{cmd}\r\nlate\r\n{mk}out"));
        // Redrawn by the shell, or not echoed at all: the modes it changed stay.
        assert_eq!(show(b" __cer\x1b[4mnux ab12 'df\x1b[A\x1b[?2004l\r\n"), format!("\x1b[?2004l{cmd}\r\n{mk}out"));
        assert_eq!(show(b""), format!("{cmd}\r\n{mk}out"));
        assert!(swap.apply(typed.as_bytes()).is_none(), "the echo is not over");
        // Several lines, as a shell shows them.
        let ml = EchoSwap { marker: m.clone(), typed: command_line("ab12", "a\nb", "cursor"), cmd: "a\nb".into() };
        assert_eq!(String::from_utf8(ml.apply(&m).unwrap()).unwrap(), format!("a\r\n> b\r\n{mk}"));
    }

    #[test]
    fn prompts_with_a_clock_are_the_same() {
        assert!(same_prompt("[12:03:11 bob] $", "[12:03:15 bob] $") && same_prompt("1 $", "130 $"));
        assert!(same_prompt("1|bob@h:~ $", "bob@h:~ $") && same_prompt("$", "$"));
        assert!(!same_prompt("bob@h:~$", "root@h:~#") && !same_prompt("$", "#") && !same_prompt(">", "$"));
    }

    #[test]
    fn the_ready_marker_tells_whose_shell_it_is() {
        let m = |s: &str| format!("x\x1b]5379;t1-r;{s}\x07$ ").into_bytes();
        let h = read_ready(&m("l;1000;k1"), "t1", "k1").unwrap();
        assert!(!h.short_lines && h.uid == Some(1000) && h.own_shell && h.marker == b"\x1b]5379;t1-r;l;1000;k1\x07");
        // A shell started by a command: no key (or another terminal's).
        let h = read_ready(&m("s;0;"), "t1", "k1").unwrap();
        assert!(h.short_lines && h.uid == Some(0) && !h.own_shell);
        assert!(!read_ready(&m("l;1000;k2"), "t1", "k1").unwrap().own_shell);
        assert!(read_ready(b"\x1b]5379;t1-r;l;10", "t1", "k1").is_none(), "not whole yet");
    }

    #[test]
    fn prompts_of_another_shell() {
        assert!(["bob@h:/tmp$ ", "$", "[root@h ~]# ", "h% ", "/tmp $"].iter().all(|l| shell_prompt(l)));
        assert!(!["", "downloaded 50%", "######", ">>> ", "mysql> ", "Password: ", "done"].iter().any(|l| shell_prompt(l)));
    }

    #[test]
    fn unsupported_shell_shows_its_new_prompt_only() {
        let held = b"motd\r\nh> \x1b[?2004h : t1; [ -n ...\r\nerror\r\n__cernux_o() {^C\r\nh> ";
        assert_eq!(cut_failed_setup(held, "t1"), b"motd\r\n\r\x1b[2K\x1b[?2004hh> ".to_vec());
        let tmux = b"\x1b[?1049h\x1b[H : t1; x\r\n$ ";
        assert_eq!(cut_failed_setup(tmux, "t1"), tmux.to_vec());
    }

    #[test]
    fn setup_echo_is_cut() {
        let tag = "t1";
        let ready = [&ready_prefix(tag)[..], b"l\x07"].concat();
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
