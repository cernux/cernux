//! Controlled sudo elevation (spec §6.3).
//!
//! We type, in the interactive shell, a command with a **random one-time prompt**:
//!
//! ```text
//!  sudo -p 'SSHC%%<hex>%%: ' true && printf 'SSHC_%s_OK\n' <hex> && sudo -i
//! ```
//!
//! * sudo renders `%%` as `%`, so the real prompt is `SSHC%<hex>%: ` while the echoed
//!   command line contains `SSHC%%<hex>%%` - the echo can never trigger injection.
//! * The password is sent **once**, only when that exact prompt appears within the
//!   timeout. Generic "Password:" text, banners or later prompts never trigger it.
//! * If sudo does not prompt (NOPASSWD or cached credentials) no secret is sent.
//! * Success is confirmed only when `SSHC_<hex>_OK` is printed (printf renders `%s`, so
//!   the echoed command never contains that string). Then `sudo -i` opens a root shell
//!   reusing the sudo timestamp of the same TTY.
//! * A malicious/compromised server can still capture the password (spec §6.3); host-key
//!   verification does not make a server trustworthy.

use rand::RngCore;

pub struct SudoPlan {
    pub command: String,
    pub prompt_marker: Vec<u8>,
    pub ok_marker: Vec<u8>,
}

pub fn plan() -> SudoPlan {
    let mut b = [0u8; 8];
    rand::rngs::OsRng.fill_bytes(&mut b);
    let tag = hex::encode(b);
    SudoPlan {
        // Leading space: keeps it out of shell history where HISTCONTROL=ignorespace.
        command: format!(" sudo -p 'SSHC%%{tag}%%: ' true && printf 'SSHC_%s_OK\\n' {tag} && sudo -i\r"),
        prompt_marker: format!("SSHC%{tag}%:").into_bytes(),
        ok_marker: format!("SSHC_{tag}_OK").into_bytes(),
    }
}

#[derive(Debug, Clone, Copy, serde::Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum SudoStatus {
    /// Command sent, waiting.
    Started,
    /// sudo asked for a password and it was sent once.
    PasswordSent,
    /// Elevation confirmed (sudo succeeded; `sudo -i` started).
    Elevated,
    /// sudo prompted again after the password was sent: likely wrong password. Nothing
    /// more is sent automatically; the user can type it in the terminal.
    Rejected,
    /// Not confirmed within the timeout; nothing more will be sent.
    NotConfirmed,
    /// User cancelled providing the sudo password.
    Cancelled,
    /// The sudo credential could not be obtained.
    Failed,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn echo_never_contains_markers() {
        let p = plan();
        let cmd = p.command.as_bytes();
        let contains = |hay: &[u8], n: &[u8]| hay.windows(n.len()).any(|w| w == n);
        assert!(!contains(cmd, &p.prompt_marker));
        assert!(!contains(cmd, &p.ok_marker));
        assert!(p.command.starts_with(" sudo -p 'SSHC%%"));
        assert!(!p.command.contains("echo"));
        assert_ne!(plan().prompt_marker, p.prompt_marker);
    }
}
