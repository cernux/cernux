//! The terminal's modes at a point of a session's output: what earlier output left switched on
//! (alternate screen, mouse reports, application cursor keys, bracketed paste, scroll region...).
//! A view that starts in the middle of the output begins with them; without them the mouse and
//! the arrow keys stop working in a program that had set them long before.

/// Private modes (`ESC [ ? n h/l`) that are off in a new terminal and worth restoring.
/// Not here: synchronized output (2026), which only ever lasts an instant.
const OFF_BY_DEFAULT: [u16; 8] = [1, 6, 45, 66, 1004, 1006, 1016, 2004];
/// Private modes that are on in a new terminal: wrapping and the visible cursor.
const ON_BY_DEFAULT: [u16; 2] = [7, 25];
/// Mouse reports: one kind at a time.
const MOUSE: [u16; 4] = [9, 1000, 1002, 1003];
const ALT: [u16; 3] = [47, 1047, 1049];
/// Longest sequence followed; a longer one is none of ours.
const MAX_SEQ: usize = 64;

#[derive(Default, Clone, Debug, PartialEq)]
pub struct Modes {
    /// A full-screen program (alternate screen: vim, less, top) is shown.
    pub alt: bool,
    /// Bits of `OFF_BY_DEFAULT` switched on.
    on: u8,
    /// Bits of `ON_BY_DEFAULT` switched off.
    off: u8,
    mouse: Option<u16>,
    /// Scroll region (first and last line).
    region: Option<(u16, u16)>,
    /// Text is concealed (SGR 8): never given to an AI assistant (D43).
    concealed: bool,
    /// The start of a sequence cut by the end of the last chunk.
    partial: Vec<u8>,
}

enum Seq<'a> {
    /// Whole: its bytes after ESC, and its length.
    Whole(&'a [u8], usize),
    Cut,
    Other,
}

/// The control sequence at the start of `b` (an ESC).
fn sequence(b: &[u8]) -> Seq<'_> {
    match b.get(1) {
        None => Seq::Cut,
        Some(b'[') => match b[2..].iter().take(MAX_SEQ).position(|c| !(0x20..=0x3f).contains(c)) {
            Some(i) if (0x40..=0x7e).contains(&b[2 + i]) => Seq::Whole(&b[1..3 + i], 3 + i),
            Some(_) => Seq::Other,
            None if b.len() < MAX_SEQ => Seq::Cut,
            None => Seq::Other,
        },
        Some(b'=' | b'>' | b'c') => Seq::Whole(&b[1..2], 2),
        Some(_) => Seq::Other,
    }
}

fn numbers(b: &[u8]) -> impl Iterator<Item = u16> + '_ {
    b.split(|&c| c == b';').map(|n| std::str::from_utf8(n).ok().and_then(|n| n.parse().ok()).unwrap_or(0))
}

impl Modes {
    /// Follow displayed output (sequences may be split across chunks). Runs on every chunk of
    /// every session: only the escape sequences are looked at.
    pub fn feed(&mut self, data: &[u8]) {
        let mut data = data;
        if !self.partial.is_empty() && !data.is_empty() {
            let had = self.partial.len();
            let mut edge = std::mem::take(&mut self.partial);
            edge.extend_from_slice(&data[..data.len().min(MAX_SEQ)]);
            match sequence(&edge) {
                Seq::Whole(s, n) => {
                    self.apply(s);
                    data = &data[n - had..];
                }
                Seq::Cut => {
                    self.partial = edge;
                    return;
                }
                Seq::Other => {}
            }
        }
        let mut at = 0;
        while let Some(i) = memchr::memchr(0x1b, &data[at..]) {
            at += i;
            match sequence(&data[at..]) {
                Seq::Whole(s, n) => {
                    self.apply(s);
                    at += n;
                }
                Seq::Cut => {
                    self.partial = data[at..].to_vec();
                    return;
                }
                Seq::Other => at += 1,
            }
        }
    }

    /// Whether text is concealed here, and the start of a sequence cut at this point.
    pub fn conceal_state(&self) -> (bool, &[u8]) {
        (self.concealed, &self.partial)
    }

    /// One sequence, without its ESC.
    fn apply(&mut self, s: &[u8]) {
        match s {
            b"c" => *self = Modes::default(),
            b"=" => self.set(66, true),
            b">" => self.set(66, false),
            // Soft reset (`reset`, `tput init`): everything but the alternate screen and the mouse.
            b"[!p" => *self = Modes { alt: self.alt, mouse: self.mouse, ..Modes::default() },
            [b'[', b'?', params @ .., end @ (b'h' | b'l')] => {
                for n in numbers(params) {
                    self.set(n, *end == b'h');
                }
            }
            [b'[', .., b'm'] => self.concealed = crate::ai::screen::concealed_from(self.concealed, &[b"\x1b", s].concat()),
            [b'[', params @ .., b'r'] if params.iter().all(|c| c.is_ascii_digit() || *c == b';') => {
                let mut n = numbers(params);
                let (top, bottom) = (n.next().unwrap_or(0), n.next().unwrap_or(0));
                self.region = (bottom > 0 && bottom > top).then_some((top.max(1), bottom));
            }
            _ => {}
        }
    }

    fn set(&mut self, n: u16, on: bool) {
        if ALT.contains(&n) {
            if self.alt != on {
                // Each screen has its own.
                self.region = None;
            }
            self.alt = on;
        } else if MOUSE.contains(&n) {
            self.mouse = on.then_some(n);
        } else if let Some(i) = OFF_BY_DEFAULT.iter().position(|&m| m == n) {
            self.on = if on { self.on | 1 << i } else { self.on & !(1 << i) };
        } else if let Some(i) = ON_BY_DEFAULT.iter().position(|&m| m == n) {
            self.off = if on { self.off & !(1 << i) } else { self.off | 1 << i };
        }
    }

    /// What brings a new terminal to these modes (empty when it has them already).
    pub fn restore(&self) -> String {
        let mut s = String::new();
        if self.alt {
            s.push_str("\x1b[?1049h");
        }
        if let Some((top, bottom)) = self.region {
            s.push_str(&format!("\x1b[{top};{bottom}r"));
        }
        let on = OFF_BY_DEFAULT.iter().enumerate().filter(|(i, _)| self.on & (1 << i) != 0).map(|(_, n)| *n);
        for n in on.chain(self.mouse) {
            s.push_str(&format!("\x1b[?{n}h"));
        }
        for (_, n) in ON_BY_DEFAULT.iter().enumerate().filter(|(i, _)| self.off & (1 << i) != 0) {
            s.push_str(&format!("\x1b[?{n}l"));
        }
        s
    }

    /// What brings a terminal in these modes back to a new terminal's (the reverse of `restore`):
    /// the output that follows starts as in a new terminal (a session that connects again in the
    /// place of one that dropped in the middle of a full-screen program, D50).
    pub fn leave(&self) -> String {
        let mut s = String::new();
        if self.alt {
            s.push_str("\x1b[?1049l");
        }
        if self.region.is_some() {
            s.push_str("\x1b[r");
        }
        let on = OFF_BY_DEFAULT.iter().enumerate().filter(|(i, _)| self.on & (1 << i) != 0).map(|(_, n)| *n);
        for n in on.chain(self.mouse) {
            s.push_str(&format!("\x1b[?{n}l"));
        }
        for (_, n) in ON_BY_DEFAULT.iter().enumerate().filter(|(i, _)| self.off & (1 << i) != 0) {
            s.push_str(&format!("\x1b[?{n}h"));
        }
        s
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn after(chunks: &[&[u8]]) -> Modes {
        let mut m = Modes::default();
        chunks.iter().for_each(|c| m.feed(c));
        m
    }

    #[test]
    fn follows_what_programs_switch_on() {
        let tmux = b"\x1b[?1049h\x1b[?1h\x1b=\x1b[?1000l\x1b[?1002h\x1b[?1006h\x1b[?2004h\x1b[1;41rtext";
        let m = after(&[tmux]);
        assert!(m.alt);
        assert_eq!(m.restore(), "\x1b[?1049h\x1b[1;41r\x1b[?1h\x1b[?66h\x1b[?1006h\x1b[?2004h\x1b[?1002h");
        // The same whatever the chunks, and from what it restores.
        for n in 1..tmux.len() {
            assert_eq!(after(&[&tmux[..n], &tmux[n..]]).restore(), m.restore(), "cut at {n}");
        }
        let one: Vec<&[u8]> = tmux.chunks(1).collect();
        assert_eq!(after(&one), m);
        assert_eq!(after(&[m.restore().as_bytes()]), m);
        // Left: everything is as in a new terminal.
        let m = after(&[tmux, b"\x1b[r\x1b[?1l\x1b>\x1b[?1006;1002l\x1b[?2004l\x1b[?1049l"]);
        assert_eq!((m.restore(), m.alt), (String::new(), false));
    }

    #[test]
    fn several_at_once_resets_and_noise() {
        assert_eq!(after(&[b"\x1b[?25;7l"]).restore(), "\x1b[?7l\x1b[?25l");
        assert_eq!(after(&[b"\x1b[?1000;1006h\x1bc"]), Modes::default());
        assert_eq!(after(&[b"\x1b[?1049h\x1b[?1h\x1b[!p"]).restore(), "\x1b[?1049h");
        assert_eq!(after(&[b"\x1b[?2026h\x1b[31m\x1b]0;t\x07\x1b[2J\x1b\x1b[?1h"]).restore(), "\x1b[?1h");
        // Not a sequence, or one that never ends: nothing is kept waiting.
        let mut m = after(&[b"\x1b[?"]);
        m.feed(&[b'1'; 200]);
        assert!(m.partial.is_empty());
        assert_eq!(after(&[b"\x1b[?47h", b"", b"x"]).restore(), "\x1b[?1049h");
        assert!(after(&[b"\x1b[5;2r\x1b[?r"]).region.is_none());
    }

    #[test]
    fn leave_goes_back_to_a_new_terminal() {
        // tmux in the alternate screen, the cursor hidden and wrapping off in the normal one.
        let mut m = after(&[b"\x1b[?25l\x1b[?7l\x1b[2;20r\x1b[?1049h\x1b[?1h\x1b=\x1b[?1002h\x1b[?1006h\x1b[?2004h\x1b[1;41r"]);
        assert_eq!(m.leave(), "\x1b[?1049l\x1b[r\x1b[?1l\x1b[?66l\x1b[?1006l\x1b[?2004l\x1b[?1002l\x1b[?7h\x1b[?25h");
        m.feed(m.leave().as_bytes());
        assert_eq!(m, Modes::default());
        // The normal screen's scroll region.
        let mut m = after(&[b"\x1b[3;9r"]);
        assert_eq!(m.leave(), "\x1b[r");
        m.feed(m.leave().as_bytes());
        assert_eq!(m, Modes::default());
        assert_eq!(Modes::default().leave(), "");
    }
}
