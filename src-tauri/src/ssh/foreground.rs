//! What runs in a tab's terminal, told by its server over another channel of the same connection.
//!
//! "Become root" in an open tab types a password into whatever shell is there: after `ssh other`
//! in that tab it would be another server's, whose `sudo` can keep it. What the terminal shows
//! proves nothing (that server writes it), so the question goes to the first server itself.

use std::time::Duration;

use russh::ChannelMsg;

use super::Session;
use crate::ai::screen::clean_display;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Foreground {
    /// The login shell itself, waiting at its prompt.
    LoginShell,
    /// Another program (its name), e.g. `ssh`, `tmux`, `su`.
    Program(String),
    /// No answer that proves it (no `sh`, `/proc` or `ps`; several terminals on the connection).
    Unknown,
}

/// The shells of a connection are children of the server's process for it, which is also the
/// parent of this command. Quoted so that any login shell (also fish, csh) runs it.
const COMMAND: &str = "exec sh -c 'echo P $PPID; if [ -r /proc/self/stat ]; then cat /proc/[0-9]*/stat 2>/dev/null; else ps -A -o pid= -o ppid= -o pgid= -o tpgid= -o tty= -o comm=; fi'";
const MAX: usize = 8 << 20;
const SHELLS: &[&str] = &["sh", "bash", "zsh", "dash", "ash", "ksh", "ksh93", "mksh", "oksh", "fish", "csh", "tcsh", "yash", "busybox", "nu", "pwsh", "elvish", "xonsh"];

struct Proc<'a> {
    pid: i64,
    ppid: i64,
    pgid: i64,
    tpgid: i64,
    tty: bool,
    name: &'a str,
}

/// `/proc/<pid>/stat`: "pid (name) state ppid pgrp session tty_nr tpgid ..."; or a line of ps.
fn parse(line: &str) -> Option<Proc<'_>> {
    if let (Some(a), Some(b)) = (line.find(" ("), line.rfind(") ")) {
        let f: Vec<&str> = line.get(b + 2..)?.split_whitespace().collect();
        let n = |i: usize| f.get(i).and_then(|x| x.parse::<i64>().ok());
        return Some(Proc { pid: line[..a].trim().parse().ok()?, ppid: n(1)?, pgid: n(2)?, tty: n(4)? != 0, tpgid: n(5)?, name: line.get(a + 2..b)? });
    }
    let mut f = line.split_whitespace();
    let mut n = || f.next().and_then(|x| x.parse::<i64>().ok());
    let (pid, ppid, pgid, tpgid) = (n()?, n()?, n()?, n()?);
    let tty = !matches!(f.next()?, "?" | "??" | "-");
    Some(Proc { pid, ppid, pgid, tpgid, tty, name: f.next()? })
}

fn verdict(out: &str) -> Foreground {
    let mut lines = out.lines();
    // (Messages of the account's shell files may come first.)
    let Some(server) = lines.by_ref().find_map(|l| l.strip_prefix("P ").and_then(|x| x.trim().parse::<i64>().ok())) else {
        return Foreground::Unknown;
    };
    let all: Vec<Proc> = lines.filter_map(parse).collect();
    let name = |p: &Proc| p.name.rsplit('/').next().unwrap_or(p.name).trim_start_matches('-').to_string();
    let terminals: Vec<&Proc> = all.iter().filter(|p| p.ppid == server && p.tty).collect();
    let idle = |p: &&&Proc| p.tpgid == p.pgid && SHELLS.contains(&name(p).as_str());
    let busy: Vec<&&Proc> = terminals.iter().filter(|p| !idle(p)).collect();
    match (terminals.len(), busy.as_slice()) {
        (0, _) => Foreground::Unknown,
        (_, []) => Foreground::LoginShell,
        (1, [p]) => {
            let front = all.iter().find(|x| x.pid == p.tpgid).map_or_else(|| name(p), name);
            Foreground::Program(clean_display(&front, 40))
        }
        // An assistant's terminal may be the busy one: it cannot be told which.
        _ => Foreground::Unknown,
    }
}

pub async fn check(s: &Session) -> Foreground {
    let ask = async {
        let mut ch = s.open_channel().await.ok()?;
        ch.exec(true, COMMAND).await.ok()?;
        let mut out = Vec::new();
        while let Some(m) = ch.wait().await {
            match m {
                ChannelMsg::Data { data } => {
                    out.extend_from_slice(&data);
                    if out.len() > MAX {
                        return None;
                    }
                }
                ChannelMsg::Failure => return None,
                _ => {}
            }
        }
        Some(verdict(&String::from_utf8_lossy(&out)))
    };
    tokio::time::timeout(Duration::from_secs(6), ask).await.ok().flatten().unwrap_or(Foreground::Unknown)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_an_idle_login_shell_counts() {
        let stat = |shell_tpgid: i64, extra: &str| {
            format!("Welcome\nP 100\n1 (systemd) S 0 1 1 0 -1 0\n100 (sshd) S 1 90 90 0 -1 0\n101 (bash) S 100 101 101 34816 {shell_tpgid} 0\n120 (sh) S 100 120 120 0 -1 0\n{extra}")
        };
        assert_eq!(verdict(&stat(101, "")), Foreground::LoginShell);
        assert_eq!(verdict(&stat(150, "150 (ssh) S 101 150 101 34816 150 0\n")), Foreground::Program("ssh".into()));
        // `exec ssh`: it took the shell's place.
        assert_eq!(verdict("P 100\n101 (ssh) S 100 101 101 34816 101 0\n"), Foreground::Program("ssh".into()));
        // A program whose name imitates a line adds one, but does not hide the real one.
        assert_eq!(verdict(&stat(150, "150 (x) S 100 7 7 9 7\n7 (bash) S 100 7 7 9 7 0) S 101 150 101 34816 150 0\n")), Foreground::Unknown);
        // Another terminal of the connection is busy: which one is this tab's is not known.
        assert_eq!(verdict(&stat(101, "130 (bash) S 100 130 130 34817 140 0\n")), Foreground::Unknown);
        // ps (BSD, macOS).
        assert_eq!(verdict("P 100\n 101 100 101 101 ttys001 -zsh\n 120 100 120 0 ?? sh\n"), Foreground::LoginShell);
        assert_eq!(verdict("P 100\n 101 100 101 150 pts/1 -zsh\n 150 101 150 150 pts/1 /usr/bin/ssh\n"), Foreground::Program("ssh".into()));
        for none in ["", "P 100\n", "P x\n", "This account is restricted.\n"] {
            assert_eq!(verdict(none), Foreground::Unknown, "{none:?}");
        }
    }
}
