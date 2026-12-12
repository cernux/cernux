//! Controlled elevation to root (spec §6.3, D08, D41, D42).
//!
//! We type, in the interactive shell, exactly the command the user chose (as they would type
//! it), with a **random one-time prompt** for sudo and two invisible markers:
//!
//! ```text
//!  printf '\033]5379;%s\007' <hex>-s; sudo -p '%p password (SSHC%%<hex>%%): ' -i; printf '\033]5379;%s\007' <hex>
//! ```
//!
//! * No preliminary `sudo true`: rules that allow only a shell or `su` without a password
//!   (`NOPASSWD: /bin/bash`, `NOPASSWD: /usr/bin/su -`) refused it or asked for a password.
//! * sudo renders `%%` as `%`, so the real prompt contains `SSHC%<hex>%` while the echoed
//!   command line contains `SSHC%%<hex>%%` - the echo can never trigger injection.
//! * `%p` is the user whose password sudo wants (it follows `rootpw`/`targetpw`/`runaspw`): the
//!   login password is only sent when sudo asks for the login user's own password, so a host
//!   where sudo wants root's password never gets a wrong attempt (D42).
//! * The password is sent **once**, only when that exact prompt appears. Generic "Password:"
//!   text, banners or later prompts never trigger it. If sudo does not prompt (NOPASSWD or
//!   cached credentials), no secret is sent.
//! * The start marker (an OSC sequence the terminal ignores) is printed just before sudo/su
//!   runs: when it never arrives, something between the shell and Cernux (tmux, screen) drops
//!   such sequences, so the end marker cannot be relied upon either and a root shell is never
//!   claimed from a prompt guess.
//! * The end marker (printf renders `%s` and `\033`, so the echo never contains it) is printed by
//!   the user's shell only when sudo/su has **ended**: it reports a failure at once, and later
//!   the user leaving the root shell.
//! * Root shell started = output went quiet on an unfinished line (a shell prompt) that is not
//!   sudo's prompt, not a question (`…:` / `…?`), and sudo has not ended.
//! * `su -` asks for root's password with a generic prompt: the user types it (Ctrl+Shift+P or
//!   the bar above the terminal can type it from a password manager); Cernux never answers a
//!   generic prompt by itself.
//! * A malicious/compromised server can still capture the password (spec §6.3); host-key
//!   verification does not make a server trustworthy.

use crate::model::SudoMethod;

pub struct SudoPlan {
    pub command: String,
    /// sudo's one-time prompt (None for `su -`).
    pub prompt_marker: Option<Vec<u8>>,
    /// Printed by the user's shell right before sudo/su starts.
    pub start_marker: Vec<u8>,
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

/// How the start marker ends after the tag (`ESC ] 5379 ; <tag>-s BEL`).
pub const START_MARKER_END: &[u8] = b"-s\x07";

pub fn plan(method: SudoMethod) -> SudoPlan {
    let tag = hex::encode(crate::vault::rand_bytes::<8>());
    let p = format!("-p '%p password (SSHC%%{tag}%%): '");
    let elevate = match method {
        SudoMethod::SudoI => format!("sudo {p} -i"),
        SudoMethod::SudoS => format!("sudo {p} -s"),
        SudoMethod::SudoSu => format!("sudo {p} su -"),
        SudoMethod::Su => "su -".to_string(),
    };
    SudoPlan {
        // Leading space: keeps it out of shell history where HISTCONTROL=ignorespace.
        command: format!(" printf '\\033]5379;%s\\007' {tag}-s; {elevate}; printf '\\033]5379;%s\\007' {tag}\r"),
        prompt_marker: (method != SudoMethod::Su).then(|| format!("SSHC%{tag}%").into_bytes()),
        start_marker: [format!("\x1b]5379;{tag}").as_bytes(), START_MARKER_END].concat(),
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

/// Remove terminal escape sequences (text only): CSI, OSC/DCS/APC/PM/SOS strings, character set
/// selections such as `ESC ( B` (written by `tput sgr0`) and two-character sequences.
pub fn strip_ansi(text: &str) -> String {
    let mut clean = String::with_capacity(text.len());
    let mut it = text.chars();
    while let Some(c) = it.next() {
        if c != '\u{1b}' {
            clean.push(c);
            continue;
        }
        match it.next() {
            Some('[') => {
                for x in it.by_ref() {
                    if ('@'..='~').contains(&x) {
                        break;
                    }
                }
            }
            Some(']' | 'P' | 'X' | '^' | '_') => {
                let mut prev = '\0';
                for x in it.by_ref() {
                    // BEL or ST (ESC \) ends the string.
                    if x == '\u{7}' || (prev == '\u{1b}' && x == '\\') {
                        break;
                    }
                    prev = x;
                }
            }
            // Intermediate bytes (0x20-0x2F), then one final byte.
            Some(x) if (' '..='/').contains(&x) => {
                for y in it.by_ref() {
                    if !(' '..='/').contains(&y) {
                        break;
                    }
                }
            }
            _ => {}
        }
    }
    clean
}

/// The user whose password sudo's one-time prompt asks for (`%p`), read from the line of the
/// last prompt marker: "root password (SSHC%…" (sudo) or "[sudo: root password (SSHC%…"
/// (sudo-rs). None when unknown: no marker, or a sudo that does not expand `%p`.
pub fn prompt_user(out: &[u8], marker: &[u8]) -> Option<String> {
    let pos = out.windows(marker.len()).rposition(|w| w == marker)?;
    let before = &out[..pos];
    let start = before.iter().rposition(|&b| b == b'\n' || b == b'\r').map_or(0, |i| i + 1);
    let line = strip_ansi(&String::from_utf8_lossy(&before[start..]));
    let user = line.strip_suffix(" password (")?.split_whitespace().last()?;
    let ok = user.len() <= 64 && user.chars().all(|c| c.is_alphanumeric() || "._-@\\$".contains(c));
    ok.then(|| user.to_string())
}

/// Whether two user names are the same account: case-insensitive, ignoring a domain part
/// ("user@example.org", "EXAMPLE\\user"), as SSSD/winbind may show either form.
pub fn same_user(a: &str, b: &str) -> bool {
    let norm = |u: &str| {
        let u = u.rsplit('\\').next().unwrap_or(u);
        u.split('@').next().unwrap_or(u).to_lowercase()
    };
    !a.is_empty() && norm(a) == norm(b)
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

/// The shell has echoed our whole command line and Enter (a line break after the last tag, the
/// end marker's argument): only then can the unfinished last line be sudo's/the root shell's (a
/// network pause or a line wrap in the middle of the echo must not look like a prompt). The tag
/// also appears earlier as the start marker's argument (`<tag>-s`) and in sudo's prompt
/// (`%<tag>%`): those occurrences do not count.
pub fn echo_done(out: &[u8], tag: &str) -> bool {
    let t = tag.as_bytes();
    let last_arg = out.windows(t.len()).enumerate().find(|(i, w)| {
        *w == t && (*i == 0 || out[i - 1] != b'%') && out.get(i + t.len()).is_none_or(|&b| b != b'-' && b != b'%')
    });
    last_arg.is_some_and(|(p, _)| out[p..].contains(&b'\n'))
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
/// is not allowed…", "sudo: command not found"), never our echoed command or a prompt. With
/// the start marker, only what sudo/su printed (after it) counts.
pub fn failure_reason(out: &[u8], start_marker: &[u8], end_marker: &[u8], tag: &str) -> Option<String> {
    let from = out.windows(start_marker.len()).position(|w| w == start_marker).map_or(0, |p| p + start_marker.len());
    let upto = out.windows(end_marker.len()).position(|w| w == end_marker).filter(|&e| e >= from).unwrap_or(out.len());
    let text = strip_ansi(&String::from_utf8_lossy(&out[from..upto]));
    // Between the markers everything is sudo's/su's output, ended: every line is complete.
    // Otherwise the unfinished last line (a prompt) is not a reason.
    let complete = if from > 0 && upto < out.len() { text.as_str() } else { text.rsplit_once('\n').map_or("", |(lines, _)| lines) };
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
            assert!(!contains(cmd, &p.start_marker));
            assert!(!contains(cmd, &p.end_marker));
            assert!(!contains(cmd, b"\x1b"), "the typed command has no escape character");
            let start = format!(" printf '\\033]5379;%s\\007' {}-s; ", p.tag);
            assert!(p.command.starts_with(&start), "{}", p.command);
            let elevate = if m == SudoMethod::Su { "su -".to_string() } else { format!("sudo -p '%p password (SSHC%%{}%%): ' ", p.tag) };
            assert!(p.command[start.len()..].starts_with(&elevate), "{}", p.command);
            assert!(p.command.ends_with(&format!("; printf '\\033]5379;%s\\007' {}\r", p.tag)), "{}", p.command);
            // The start and end markers differ (the end one is never a prefix match of the start).
            assert!(!contains(&p.start_marker, &p.end_marker));
        }
        assert!(plan(SudoMethod::SudoI).command.contains("%%): ' -i; printf"));
        assert!(plan(SudoMethod::SudoS).command.contains("%%): ' -s; printf"));
        assert!(plan(SudoMethod::SudoSu).command.contains("%%): ' su -; printf"));
        assert!(plan(SudoMethod::Su).prompt_marker.is_none());
        assert_ne!(plan(SudoMethod::SudoI).tag, plan(SudoMethod::SudoI).tag);
    }

    #[test]
    fn settled_classification() {
        let tag = "abcd";
        let echo = " printf '\\033]5379;%s\\007' abcd-s; sudo -p '%p password (SSHC%%abcd%%): ' -i; printf '\\033]5379;%s\\007' abcd\r\n";
        // Only the echo so far: waiting.
        assert_eq!(settled(echo.as_bytes(), tag), Settled::Waiting);
        // Echo still being drawn: not complete, so never classified (held_settled checks this).
        assert!(!echo_done(&echo.as_bytes()[..20], tag));
        // sudo's own prompt (also sudo-rs, with asterisks): waiting (answered separately).
        assert_eq!(settled(format!("{echo}erin password (SSHC%abcd%): ").as_bytes(), tag), Settled::Waiting);
        assert_eq!(settled(format!("{echo}[sudo: erin password (SSHC%abcd%): ] Password: ***").as_bytes(), tag), Settled::Waiting);
        // Password sent, sudo checking it.
        assert_eq!(settled(format!("{echo}erin password (SSHC%abcd%): \r\n").as_bytes(), tag), Settled::Waiting);
        // Root prompt, with colours, title and bracketed paste.
        let root = format!("{echo}\x1b]0;root@h: ~\x07\x1b[01;31mroot@h\x1b[00m:~# \x1b[?2004h");
        assert_eq!(settled(root.as_bytes(), tag), Settled::Shell("root@h:~#".into()));
        // A prompt coloured with tput (sgr0 writes ESC ( B).
        assert_eq!(settled(b"\r\n\x1b[1m\x1b[31mroot@h\x1b(B\x1b[m:~# ", tag), Settled::Shell("root@h:~#".into()));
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
    fn whose_password_sudo_wants() {
        let m = b"SSHC%abcd%";
        assert_eq!(prompt_user(b"...\r\nerin password (SSHC%abcd%): ", m).as_deref(), Some("erin"));
        // rootpw / targetpw: root's password.
        assert_eq!(prompt_user(b"\r\nroot password (SSHC%abcd%): ", m).as_deref(), Some("root"));
        // sudo-rs frames the prompt.
        assert_eq!(prompt_user(b"\r\n[sudo: gina password (SSHC%abcd%): ] Password: ", m).as_deref(), Some("gina"));
        // Domain accounts.
        assert_eq!(prompt_user(b"\r\nana@corp.example password (SSHC%abcd%): ", m).as_deref(), Some("ana@corp.example"));
        // A sudo that does not expand %p, no marker, or something unexpected: unknown.
        assert_eq!(prompt_user(b"\r\n%p password (SSHC%abcd%): ", m), None);
        assert_eq!(prompt_user(b"\r\nPassword: ", m), None);
        assert_eq!(prompt_user(b"\r\nSSHC%abcd%: ", m), None);
        // The echoed command never counts (no single-% marker in it).
        assert_eq!(prompt_user(b" sudo -p '%p password (SSHC%%abcd%%): ' -i\r\n", m), None);
        assert!(same_user("erin", "erin") && same_user("Erin", "erin"));
        assert!(same_user("ana@corp.example", "ana") && same_user("CORP\\ana", "ana"));
        assert!(!same_user("root", "erin") && !same_user("", ""));
    }

    #[test]
    fn echo_must_be_complete() {
        let p = plan(SudoMethod::Su);
        let cmd = p.command.as_bytes();
        // Pause in the middle of the echo, before the last tag.
        assert!(!echo_done(&cmd[..cmd.len() - 6], &p.tag), "only the start of the echo");
        assert!(!echo_done(cmd, &p.tag), "Enter not echoed yet");
        // A line wrap after the start of the echo is not its end.
        for m in [SudoMethod::Su, SudoMethod::SudoI] {
            let p = plan(m);
            let cmd = p.command.as_bytes();
            let mut wrapped = cmd[..cmd.len() - 12].to_vec();
            wrapped.extend_from_slice(b"\r\n");
            assert!(!echo_done(&wrapped, &p.tag), "{m:?}");
        }
        let mut out = cmd.to_vec();
        out.extend_from_slice(b"\nPassword: ");
        assert!(echo_done(&out, &p.tag));
    }

    #[test]
    fn failure_reason_is_the_last_line_before_the_marker() {
        let p = plan(SudoMethod::SudoI);
        let mut out = p.command.as_bytes().to_vec();
        out.extend_from_slice(b"\n");
        out.extend_from_slice(&p.start_marker);
        out.extend_from_slice(b"Sorry, user erin is not allowed to execute '/usr/bin/su -' as root on h.\r\n");
        out.extend_from_slice(&p.end_marker);
        out.extend_from_slice(b"erin@h:~$ ");
        assert_eq!(
            failure_reason(&out, &p.start_marker, &p.end_marker, &p.tag).as_deref(),
            Some("Sorry, user erin is not allowed to execute '/usr/bin/su -' as root on h.")
        );
        assert_eq!(failure_reason(p.command.as_bytes(), &p.start_marker, &p.end_marker, &p.tag), None);
        // An echo broken by a line wrap (no full tag on a piece) is never the reason.
        let mut out = p.command.as_bytes()[..40].to_vec();
        out.extend_from_slice(b" \r");
        out.extend_from_slice(&p.command.as_bytes()[40..]);
        out.extend_from_slice(b"\n");
        out.extend_from_slice(&p.start_marker);
        out.extend_from_slice(&p.end_marker);
        assert_eq!(failure_reason(&out, &p.start_marker, &p.end_marker, &p.tag), None);
        // Without the markers (e.g. inside tmux): the user's prompt is not a reason.
        let mut out = p.command.as_bytes().to_vec();
        out.extend_from_slice(b"\nsudo: command not found\r\nerin@h:~$ ");
        assert_eq!(failure_reason(&out, &p.start_marker, &p.end_marker, &p.tag).as_deref(), Some("sudo: command not found"));
    }

    #[test]
    fn strip_ansi_handles_all_sequence_kinds() {
        assert_eq!(strip_ansi("a\x1b]0;t\x07b\x1b]8;;u\x1b\\c\x1b[1md"), "abcd");
        assert_eq!(strip_ansi("x\x1b(By\x1b)0z\x1b7w\x1bPdcs\x1b\\v"), "xyzwv");
    }
}
