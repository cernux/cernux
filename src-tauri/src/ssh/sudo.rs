//! Controlled elevation to root (spec §6.3, D08, D41).
//!
//! We type, in the interactive shell, exactly the command the user chose (as they would type
//! it), with a **random one-time prompt** for sudo and an invisible end marker:
//!
//! ```text
//!  sudo -p 'SSHC%%<hex>%%: ' -i; printf '\033]5379;%s\007' <hex>
//! ```
//!
//! * No preliminary `sudo true`: rules that allow only a shell or `su` without a password
//!   (`NOPASSWD: /bin/bash`, `NOPASSWD: /usr/bin/su -`) refused it or asked for a password.
//! * sudo renders `%%` as `%`, so the real prompt is `SSHC%<hex>%: ` while the echoed
//!   command line contains `SSHC%%<hex>%%` - the echo can never trigger injection.
//! * The password is sent **once**, only when that exact prompt appears. Generic "Password:"
//!   text, banners or later prompts never trigger it. If sudo does not prompt (NOPASSWD or
//!   cached credentials), or the host is set to "no password", no secret is sent.
//! * The marker (an OSC sequence the terminal ignores; printf renders `%s` and `\033`, so the
//!   echo never contains it) is printed by the user's shell only when sudo/su has **ended**:
//!   it reports a failure at once, and later the user leaving the root shell.
//! * Root shell started = output went quiet on an unfinished line (a shell prompt) that is not
//!   sudo's prompt, not a question (`…:` / `…?`), and sudo has not ended.
//! * `su -` asks for root's password with a generic prompt: the user types it (Ctrl+Shift+P
//!   can type it from a password manager); Cernux never answers a generic prompt.
//! * A malicious/compromised server can still capture the password (spec §6.3); host-key
//!   verification does not make a server trustworthy.

use crate::model::SudoMethod;

pub struct SudoPlan {
    pub command: String,
    /// sudo's one-time prompt (None for `su -`).
    pub prompt_marker: Option<Vec<u8>>,
    /// Printed by the user's shell when the elevation command ended.
    pub end_marker: Vec<u8>,
    /// The random tag: found in the echoed command and in sudo's prompt.
    pub tag: String,
}

/// The command as shown to the user ("sudo -i", "sudo su -"...).
pub fn label(method: SudoMethod) -> &'static str {
    match method {
        SudoMethod::SudoI => "sudo -i",
        SudoMethod::SudoS => "sudo -s",
        SudoMethod::SudoSu => "sudo su -",
        SudoMethod::Su => "su -",
    }
}

pub fn plan(method: SudoMethod) -> SudoPlan {
    let tag = hex::encode(crate::vault::rand_bytes::<8>());
    let p = format!("-p 'SSHC%%{tag}%%: '");
    let elevate = match method {
        SudoMethod::SudoI => format!("sudo {p} -i"),
        SudoMethod::SudoS => format!("sudo {p} -s"),
        SudoMethod::SudoSu => format!("sudo {p} su -"),
        SudoMethod::Su => "su -".to_string(),
    };
    SudoPlan {
        // Leading space: keeps it out of shell history where HISTCONTROL=ignorespace.
        command: format!(" {elevate}; printf '\\033]5379;%s\\007' {tag}\r"),
        prompt_marker: (method != SudoMethod::Su).then(|| format!("SSHC%{tag}%:").into_bytes()),
        end_marker: format!("\x1b]5379;{tag}\x07").into_bytes(),
        tag,
    }
}

#[derive(Debug, Clone, Copy, serde::Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum SudoStatus {
    /// Command sent, waiting.
    Started,
    /// sudo asked for a password and it was sent once.
    PasswordSent,
    /// Root shell started.
    Elevated,
    /// sudo prompted again after the password was sent: likely wrong password. Nothing
    /// more is sent automatically; the user can type it in the terminal.
    Rejected,
    /// The terminal is left to the user (a password or question Cernux does not answer, or no
    /// result in time). Nothing else will be sent automatically.
    NotConfirmed,
    /// User cancelled (password dialog, Ctrl+C).
    Cancelled,
    /// sudo/su ended without a root shell, or the sudo credential could not be obtained.
    Failed,
}

/// What the retained/visible output shows once it went quiet.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Settled {
    /// Still running: nothing waits on the last line, or it is our command / sudo's own prompt.
    Waiting,
    /// A question Cernux does not answer (generic password prompt, 2FA code, "…?").
    Question(String),
    /// A shell prompt (or another unfinished line that is not a question).
    Shell(String),
}

/// Remove ANSI CSI/OSC sequences (text only).
pub fn strip_ansi(text: &str) -> String {
    let mut clean = String::with_capacity(text.len());
    let mut it = text.chars().peekable();
    while let Some(c) = it.next() {
        if c == '\u{1b}' {
            match it.peek() {
                Some('[') => {
                    it.next();
                    for x in it.by_ref() {
                        if ('@'..='~').contains(&x) {
                            break;
                        }
                    }
                }
                Some(']') => {
                    let mut prev = '\0';
                    for x in it.by_ref() {
                        // BEL or ST (ESC \) ends an OSC sequence.
                        if x == '\u{7}' || (prev == '\u{1b}' && x == '\\') {
                            break;
                        }
                        prev = x;
                    }
                }
                _ => {
                    it.next();
                }
            }
            continue;
        }
        clean.push(c);
    }
    clean
}

/// The unfinished last line of terminal output (what a program waits on), without escape
/// sequences and control characters; None when the output ends with a line break.
pub fn unfinished_line(out: &[u8]) -> Option<String> {
    let text = strip_ansi(&String::from_utf8_lossy(out));
    let last = text.rsplit('\n').next().unwrap_or("");
    // A carriage return redraws the line: the last non-blank segment is what is shown.
    let seg = last.rsplit('\r').find(|s| !s.trim().is_empty())?;
    let line: String = seg.chars().filter(|c| !c.is_control()).collect();
    let line = line.trim().to_string();
    (!line.is_empty()).then_some(line)
}

/// The shell has echoed our whole command line and Enter (a line break after the tag): only
/// then can the unfinished last line be sudo's/the root shell's (a network pause in the middle
/// of the echo must not look like a prompt).
pub fn echo_done(out: &[u8], tag: &str) -> bool {
    let t = tag.as_bytes();
    out.windows(t.len()).position(|w| w == t).is_some_and(|p| out[p..].contains(&b'\n'))
}

/// Classify the output of the elevation exchange once it went quiet.
pub fn settled(out: &[u8], tag: &str) -> Settled {
    let Some(line) = unfinished_line(out) else { return Settled::Waiting };
    if line.contains(tag) {
        return Settled::Waiting;
    }
    if line.ends_with(':') || line.ends_with('：') || line.ends_with('?') {
        return Settled::Question(line);
    }
    Settled::Shell(line)
}

/// Last complete line of output before the end marker that explains a failure ("Sorry, user x
/// is not allowed…", "sudo: command not found"), never our echoed command or a prompt.
pub fn failure_reason(out: &[u8], end_marker: &[u8], tag: &str) -> Option<String> {
    let upto = out.windows(end_marker.len()).position(|w| w == end_marker).unwrap_or(out.len());
    let text = strip_ansi(&String::from_utf8_lossy(&out[..upto]));
    let complete = text.rsplit_once('\n').map_or("", |(lines, _)| lines);
    complete
        .split(['\n', '\r'])
        .map(|l| l.chars().filter(|c| !c.is_control()).collect::<String>().trim().to_string())
        .rfind(|l| !l.is_empty() && !l.contains(tag))
        .map(|l| l.chars().take(200).collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn contains(hay: &[u8], n: &[u8]) -> bool {
        hay.windows(n.len()).any(|w| w == n)
    }

    #[test]
    fn echo_never_contains_markers() {
        for m in [SudoMethod::SudoI, SudoMethod::SudoS, SudoMethod::SudoSu, SudoMethod::Su] {
            let p = plan(m);
            let cmd = p.command.as_bytes();
            if let Some(pm) = &p.prompt_marker {
                assert!(!contains(cmd, pm));
            }
            assert!(!contains(cmd, &p.end_marker));
            assert!(!contains(cmd, b"\x1b"), "the typed command has no escape character");
            let start = if m == SudoMethod::Su { " su -; " } else { " sudo -p 'SSHC%%" };
            assert!(p.command.starts_with(start), "{}", p.command);
            assert!(p.command.contains(&p.tag));
            assert!(p.command.ends_with('\r'));
        }
        assert_eq!(plan(SudoMethod::SudoI).command.split(';').next().unwrap().split(' ').last(), Some("-i"));
        assert!(plan(SudoMethod::SudoSu).command.contains("%%: ' su -;"));
        assert!(plan(SudoMethod::Su).command.starts_with(" su -; printf"));
        assert!(plan(SudoMethod::Su).prompt_marker.is_none());
        assert_ne!(plan(SudoMethod::SudoI).tag, plan(SudoMethod::SudoI).tag);
    }

    #[test]
    fn settled_classification() {
        let tag = "abcd";
        let echo = " sudo -p 'SSHC%%abcd%%: ' -i; printf '\\033]5379;%s\\007' abcd\r\n";
        // Only the echo so far: waiting.
        assert_eq!(settled(echo.as_bytes(), tag), Settled::Waiting);
        // Echo still being drawn (no line break yet).
        assert_eq!(settled(&echo.as_bytes()[..20], tag), Settled::Waiting);
        // sudo's own prompt (also sudo-rs, with asterisks): waiting (answered separately).
        assert_eq!(settled(format!("{echo}SSHC%abcd%: ").as_bytes(), tag), Settled::Waiting);
        assert_eq!(settled(format!("{echo}[sudo: SSHC%abcd%: ] Password: ***").as_bytes(), tag), Settled::Waiting);
        // Password sent, sudo checking it.
        assert_eq!(settled(format!("{echo}SSHC%abcd%: \r\n").as_bytes(), tag), Settled::Waiting);
        // Root prompt, with colours, title and bracketed paste.
        let root = format!("{echo}\x1b]0;root@h: ~\x07\x1b[01;31mroot@h\x1b[00m:~# \x1b[?2004h");
        assert_eq!(settled(root.as_bytes(), tag), Settled::Shell("root@h:~#".into()));
        // zsh right prompt: the cursor goes back with a carriage return.
        assert_eq!(settled(b"\r\nh% \x1b[12C~\r\x1b[4C", tag), Settled::Shell("h% ~".into()));
        // A prompt Cernux does not answer.
        assert_eq!(settled(format!("{echo}Password: ").as_bytes(), tag), Settled::Question("Password:".into()));
        assert_eq!(settled(b"\r\n[sudo] password for erin: ", tag), Settled::Question("[sudo] password for erin:".into()));
        assert_eq!(settled(b"\r\nVerification code: ", tag), Settled::Question("Verification code:".into()));
        assert_eq!(settled(b"\r\nContinue? ", tag), Settled::Question("Continue?".into()));
        // An error line still being followed by more output.
        assert_eq!(settled(b"\r\nsudo: unable to resolve host x\r\n", tag), Settled::Waiting);
    }

    #[test]
    fn echo_must_be_complete() {
        let p = plan(SudoMethod::Su);
        let cmd = p.command.as_bytes();
        // Pause in the middle of the echo, before the tag (su - has it only at the end).
        assert!(!echo_done(&cmd[..cmd.len() - 6], &p.tag));
        assert!(!echo_done(cmd, &p.tag), "Enter not echoed yet");
        let mut out = cmd.to_vec();
        out.extend_from_slice(b"\nPassword: ");
        assert!(echo_done(&out, &p.tag));
    }

    #[test]
    fn failure_reason_is_the_last_line_before_the_marker() {
        let p = plan(SudoMethod::SudoI);
        let mut out = p.command.as_bytes().to_vec();
        out.extend_from_slice(b"\nSorry, user erin is not allowed to execute '/usr/bin/su -' as root on h.\r\n");
        out.extend_from_slice(&p.end_marker);
        out.extend_from_slice(b"erin@h:~$ ");
        assert_eq!(
            failure_reason(&out, &p.end_marker, &p.tag).as_deref(),
            Some("Sorry, user erin is not allowed to execute '/usr/bin/su -' as root on h.")
        );
        assert_eq!(failure_reason(p.command.as_bytes(), &p.end_marker, &p.tag), None);
        // Without the marker (e.g. inside tmux): the user's prompt is not a reason.
        let mut out = p.command.as_bytes().to_vec();
        out.extend_from_slice(b"\nsudo: command not found\r\nerin@h:~$ ");
        assert_eq!(failure_reason(&out, &p.end_marker, &p.tag).as_deref(), Some("sudo: command not found"));
    }

    #[test]
    fn strip_ansi_handles_osc_terminators() {
        assert_eq!(strip_ansi("a\x1b]0;t\x07b\x1b]8;;u\x1b\\c\x1b[1md"), "abcd");
    }
}
