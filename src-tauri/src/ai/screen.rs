//! Terminal output as plain text for AI assistants (D43), and small input/output trackers used by the
//! sessions.
//!
//! Not a terminal emulator: each line is replayed with carriage returns, backspaces, cursor
//! moves along the line and up/down, and line/screen erases, so progress bars and redrawn
//! prompts read as they are shown. Concealed text (SGR 8, used by some programs for secrets) is
//! dropped, escape sequences are removed, and a full-screen program's screen (alternate screen:
//! vim, less, top) is replaced by what was shown before it once it ends.

/// Whether the shell's command line holds text after the user sent `data` (keys), starting
/// from `dirty`. Conservative: anything that may put text on the line (printable keys, paste,
/// history recall, completion, yank) makes it dirty; Enter, Ctrl+C and Ctrl+U clear it.
pub fn line_dirty_after(mut dirty: bool, data: &[u8]) -> bool {
    let mut i = 0;
    while i < data.len() {
        let b = data[i];
        i += 1;
        match b {
            b'\r' | b'\n' | 0x03 | 0x15 => dirty = false,
            // Tab (completion), Ctrl+Y (yank), Ctrl+P / Ctrl+N (history), Ctrl+R (search).
            0x09 | 0x19 | 0x10 | 0x0e | 0x12 => dirty = true,
            0x1b => match data.get(i) {
                Some(b'[') => {
                    i += 1;
                    let start = i;
                    while i < data.len() && !(0x40..=0x7e).contains(&data[i]) {
                        i += 1;
                    }
                    let fin = data.get(i).copied();
                    let params = &data[start..i.min(data.len())];
                    i += 1;
                    match fin {
                        // Up / Down: history recall.
                        Some(b'A') | Some(b'B') => dirty = true,
                        // Bracketed paste start: the pasted text follows.
                        Some(b'~') if params == b"200" => dirty = true,
                        _ => {}
                    }
                }
                Some(b'O') => {
                    if matches!(data.get(i + 1), Some(b'A') | Some(b'B')) {
                        dirty = true;
                    }
                    i += 2;
                }
                // Alt+key (e.g. Alt+. inserts the last argument).
                Some(_) => {
                    dirty = true;
                    i += 1;
                }
                None => {}
            },
            b if b >= 0x20 && b != 0x7f => dirty = true,
            _ => {}
        }
    }
    dirty
}

/// Characters that change how text displays without being visible: Unicode's
/// Default_Ignorable_Code_Point (bidirectional controls, zero-width characters, variation
/// selectors, tag characters, fillers...). Never in a command an assistant types; removed from
/// what is displayed.
pub fn is_invisible(c: char) -> bool {
    matches!(
        c,
        '\u{00AD}'
            | '\u{034F}'
            | '\u{061C}'
            | '\u{115F}'..='\u{1160}'
            | '\u{17B4}'..='\u{17B5}'
            | '\u{180B}'..='\u{180F}'
            | '\u{200B}'..='\u{200F}'
            | '\u{202A}'..='\u{202E}'
            | '\u{2060}'..='\u{206F}'
            | '\u{3164}'
            | '\u{FE00}'..='\u{FE0F}'
            | '\u{FEFF}'
            | '\u{FFA0}'
            | '\u{FFF0}'..='\u{FFF8}'
            | '\u{1BCA0}'..='\u{1BCA3}'
            | '\u{1D173}'..='\u{1D17A}'
            | '\u{E0000}'..='\u{E0FFF}'
    )
}

/// Not allowed in what an assistant types (D43): control and invisible characters, and those that
/// look like a space, like nothing, or like another character in the approval bar (spaces other
/// than U+0020, line separators, blank symbols, combining marks, private-use characters,
/// specials). What runs must be exactly what the user reads.
pub fn is_deceptive(c: char) -> bool {
    c.is_control()
        || is_invisible(c)
        || matches!(
            c,
            '\u{00A0}'
                | '\u{1680}'
                | '\u{2000}'..='\u{200A}'
                | '\u{2028}'..='\u{2029}'
                | '\u{202F}'
                | '\u{205F}'
                | '\u{3000}'
                | '\u{2800}'
                | '\u{0300}'..='\u{036F}'
                | '\u{1AB0}'..='\u{1AFF}'
                | '\u{1DC0}'..='\u{1DFF}'
                | '\u{20D0}'..='\u{20FF}'
                | '\u{FE20}'..='\u{FE2F}'
                | '\u{E000}'..='\u{F8FF}'
                | '\u{FFF9}'..='\u{FFFF}'
                | '\u{F0000}'..='\u{10FFFF}'
        )
}

/// Text for display in the interface: control and invisible characters removed.
pub fn clean_display(s: &str, max: usize) -> String {
    // Also the Unicode line and paragraph separators: a name never starts a new line.
    s.chars().filter(|c| !c.is_control() && !is_invisible(*c) && !matches!(c, '\u{2028}' | '\u{2029}')).take(max).collect()
}

/// Furthest column a cursor move goes to.
const MAX_COL: usize = 1000;
/// Longest line of printed text: more than a tool reads at once (`term::MAX_READ`), so a long
/// line (JSON, a certificate, a log) is never cut here without a word.
const MAX_LINE: usize = 1024 * 1024;
const MAX_ROWS: usize = 20_000;

/// Characters written over or filled in by erases and cursor moves for one text (far more than any
/// real output needs): a server repeating them over a huge line must not keep a processor busy.
const MAX_FILL: usize = 32 << 20;

struct Grid {
    rows: Vec<Vec<char>>,
    row: usize,
    col: usize,
    concealed: bool,
    /// Characters filled in so far (`MAX_FILL`).
    filled: usize,
    saved: Option<(Vec<Vec<char>>, usize, usize)>,
}

impl Grid {
    /// Whether `n` more characters may be filled in.
    fn may_fill(&mut self, n: usize) -> bool {
        self.filled = self.filled.saturating_add(n);
        self.filled <= MAX_FILL
    }

    fn put(&mut self, c: char) {
        if self.concealed || self.col >= MAX_LINE {
            return;
        }
        let len = self.rows[self.row].len();
        if len < self.col && !self.may_fill(self.col - len) {
            self.col = len;
        }
        let line = &mut self.rows[self.row];
        while line.len() < self.col {
            line.push(' ');
        }
        if self.col < line.len() {
            line[self.col] = c;
        } else {
            line.push(c);
        }
        self.col += 1;
    }

    fn down(&mut self, n: usize) {
        // A terminal stops at its last row (at most 500 rows here).
        self.row += n.min(500);
        while self.rows.len() <= self.row {
            self.rows.push(Vec::new());
        }
        // Oldest rows dropped in batches (amortized).
        if self.rows.len() > MAX_ROWS + 1000 {
            let cut = self.rows.len() - MAX_ROWS;
            self.rows.drain(..cut);
            self.row -= cut;
        }
    }

    fn csi(&mut self, private: bool, params: &str, fin: char) {
        let nums: Vec<usize> = params.split(';').map(|p| p.parse().unwrap_or(0)).collect();
        let n = nums.first().copied().unwrap_or(0).max(1);
        match (private, fin) {
            (false, 'K') => {
                let what = nums.first().copied().unwrap_or(0);
                let fill = what != 1 || self.may_fill(self.col.min(self.rows[self.row].len()));
                let line = &mut self.rows[self.row];
                match what {
                    0 => line.truncate(self.col),
                    1 if fill => {
                        for c in line.iter_mut().take(self.col + 1) {
                            *c = ' ';
                        }
                    }
                    _ => line.clear(),
                }
            }
            (false, 'J') => match nums.first().copied().unwrap_or(0) {
                0 => {
                    self.rows[self.row].truncate(self.col);
                    self.rows.truncate(self.row + 1);
                }
                // Screen cleared (`clear`): what was before is no longer shown.
                2 | 3 => {
                    self.rows = vec![Vec::new()];
                    self.row = 0;
                }
                _ => {}
            },
            (false, 'C') => self.col = (self.col + n).min(MAX_COL.max(self.col)),
            (false, 'D') => self.col = self.col.saturating_sub(n),
            (false, 'G') => self.col = (n - 1).min(MAX_COL.max(self.rows[self.row].len())),
            (false, 'A') => self.row = self.row.saturating_sub(n),
            (false, 'B') => self.down(n),
            (false, 'm') => self.concealed = sgr_conceal(params, self.concealed),
            (true, 'h') if nums.iter().any(|p| matches!(p, 47 | 1047 | 1049)) => {
                if self.saved.is_none() {
                    let rows = std::mem::replace(&mut self.rows, vec![Vec::new()]);
                    self.saved = Some((rows, self.row, self.col));
                    self.row = 0;
                    self.col = 0;
                }
            }
            (true, 'l') if nums.iter().any(|p| matches!(p, 47 | 1047 | 1049)) => {
                if let Some((rows, row, col)) = self.saved.take() {
                    self.rows = rows;
                    self.row = row;
                    self.col = col;
                }
            }
            _ => {}
        }
    }
}

/// Whether text is concealed (SGR 8) after these SGR parameters. Colour arguments are skipped,
/// not read as attributes: `38;2;0;255;0` (its zeros are not "reset"), `38;5;8` (not "conceal"),
/// and `38:2::0:255:0` sub-parameters.
fn sgr_conceal(params: &str, mut concealed: bool) -> bool {
    if params.is_empty() {
        return false;
    }
    // `ESC[>4;1m` and the like are not SGR (key modes): nothing changes.
    if params.starts_with(['<', '=', '>', '?']) {
        return concealed;
    }
    let parts: Vec<&str> = params.split(';').collect();
    let mut i = 0;
    while i < parts.len() {
        let p = parts[i];
        i += 1;
        if p.contains(':') {
            continue;
        }
        match if p.is_empty() { Some(0) } else { p.parse::<u32>().ok() } {
            Some(8) => concealed = true,
            Some(0 | 28) => concealed = false,
            Some(38 | 48 | 58) => {
                i += match parts.get(i).and_then(|x| x.parse::<u32>().ok()) {
                    Some(5) => 2,
                    Some(2) => 4,
                    _ => 0,
                }
            }
            _ => {}
        }
    }
    concealed
}

/// Whether text is concealed at the end of `bytes` (only SGR sequences are looked at): the
/// state a slice of output that starts there begins with.
pub fn concealed_after(bytes: &[u8]) -> bool {
    concealed_from(false, bytes)
}

/// As `concealed_after`, for `bytes` that start with text concealed or not.
pub fn concealed_from(concealed: bool, bytes: &[u8]) -> bool {
    conceal_scan(concealed, bytes).0
}

/// Where the parameters of a control sequence end: its final byte (as `to_text_from` reads it).
fn csi_end(bytes: &[u8]) -> Option<usize> {
    bytes.iter().position(|b| (0x40..=0x7e).contains(b))
}

/// Whether text is concealed after the control sequence with these parameters and final byte.
fn conceal_csi(concealed: bool, params: &[u8], fin: u8) -> bool {
    if fin != b'm' || params.contains(&b'?') {
        return concealed;
    }
    // As many as `to_text_from` keeps.
    std::str::from_utf8(&params[..params.len().min(64)]).map_or(concealed, |p| sgr_conceal(p, concealed))
}

/// Whether text is concealed at the end of `bytes`, and where a control sequence cut by that end
/// starts.
fn conceal_scan(mut concealed: bool, bytes: &[u8]) -> (bool, Option<usize>) {
    let mut i = 0;
    while let Some(k) = memchr::memchr(0x1b, &bytes[i..]) {
        let esc = i + k;
        match bytes.get(esc + 1) {
            None => return (concealed, Some(esc)),
            Some(b'[') => {
                let from = esc + 2;
                let Some(n) = csi_end(&bytes[from..]) else { return (concealed, Some(esc)) };
                concealed = conceal_csi(concealed, &bytes[from..from + n], bytes[from + n]);
                i = from + n + 1;
            }
            Some(_) => i = esc + 1,
        }
    }
    (concealed, None)
}

/// `bytes` are read from the middle of an output, `before` is what came just before them (which
/// started with text concealed or not): whether they start concealed. When they start inside a
/// control sequence, what is left of it is blanked (NUL, never shown) and it counts: a read that
/// starts within "conceal" would otherwise show the sequence's end and the hidden text.
pub fn start_slice(concealed: bool, before: &[u8], bytes: &mut [u8]) -> bool {
    let (concealed, cut) = conceal_scan(concealed, before);
    let Some(esc) = cut else { return concealed };
    let begun = &before[esc..];
    let skip = usize::from(begun.len() == 1);
    if skip == 1 && bytes.first() != Some(&b'[') {
        // Another kind of sequence (ESC and one more character).
        if let Some(b) = bytes.first_mut() {
            *b = 0;
        }
        return concealed;
    }
    let mut params = begun.get(2..).unwrap_or_default().to_vec();
    match csi_end(&bytes[skip..]) {
        Some(n) => {
            params.extend_from_slice(&bytes[skip..skip + n]);
            let after = conceal_csi(concealed, &params, bytes[skip + n]);
            bytes[..=skip + n].fill(0);
            after
        }
        None => {
            bytes.fill(0);
            concealed
        }
    }
}

/// The text a terminal shows for `bytes` of output (see the module documentation).
#[cfg(test)]
pub fn to_text(bytes: &[u8]) -> String {
    to_text_from(bytes, false)
}

/// As `to_text`, for output that starts with text already concealed or not (`concealed_after`
/// of what came before).
pub fn to_text_from(bytes: &[u8], concealed: bool) -> String {
    let text = String::from_utf8_lossy(bytes);
    let mut g = Grid { rows: vec![Vec::new()], row: 0, col: 0, concealed, filled: 0, saved: None };
    let mut it = text.chars().peekable();
    while let Some(c) = it.next() {
        match c {
            '\n' => {
                g.down(1);
                g.col = 0;
            }
            '\r' => g.col = 0,
            '\u{8}' => g.col = g.col.saturating_sub(1),
            // A tab moves the cursor (what it passes over is kept, as in a terminal).
            '\t' => g.col = (((g.col / 8) + 1) * 8).min(MAX_LINE),
            '\u{1b}' => match it.next() {
                Some('[') => {
                    let mut params = String::new();
                    let mut private = false;
                    let mut fin = None;
                    for x in it.by_ref() {
                        if ('@'..='~').contains(&x) {
                            fin = Some(x);
                            break;
                        }
                        if x == '?' {
                            private = true;
                        } else if params.len() < 64 {
                            params.push(x);
                        }
                    }
                    if let Some(f) = fin {
                        g.csi(private, &params, f);
                    }
                }
                Some(']' | 'P' | 'X' | '^' | '_') => {
                    let mut prev = '\0';
                    for x in it.by_ref() {
                        if x == '\u{7}' || (prev == '\u{1b}' && x == '\\') {
                            break;
                        }
                        prev = x;
                    }
                }
                Some('(' | ')' | '*' | '+' | '#' | '%') => {
                    it.next();
                }
                Some('M') => g.row = g.row.saturating_sub(1),
                _ => {}
            },
            c if c.is_control() || is_invisible(c) => {}
            c => g.put(c),
        }
    }
    // A full-screen program still running: its screen is what is shown.
    let mut lines: Vec<String> = g.rows.iter().map(|r| r.iter().collect::<String>().trim_end().to_string()).collect();
    while lines.last().is_some_and(|l| l.is_empty()) && lines.len() > 1 {
        lines.pop();
    }
    lines.join("\n")
}

/// The last `n` lines of `text`.
pub fn last_lines(text: &str, n: usize) -> String {
    let lines: Vec<&str> = text.split('\n').collect();
    lines[lines.len().saturating_sub(n)..].join("\n")
}

/// At most `max` bytes of `text`, keeping its beginning, cut at a line end when there is one;
/// says that the rest was left out.
pub fn keep_start(text: &str, max: usize) -> String {
    if text.len() <= max {
        return text.to_string();
    }
    let mut to = max;
    while !text.is_char_boundary(to) {
        to -= 1;
    }
    let to = text[..to].rfind('\n').filter(|&i| i > 0).unwrap_or(to);
    format!("{}\n[{} more bytes left out]", &text[..to], text.len() - to)
}

/// At most `max` bytes of `text`, keeping its end (where the latest output is), cut at a line
/// start; says how much was left out.
pub fn keep_end(text: &str, max: usize) -> String {
    if text.len() <= max {
        return text.to_string();
    }
    let mut from = text.len() - max;
    while !text.is_char_boundary(from) {
        from += 1;
    }
    let from = text[from..].find('\n').map(|i| from + i + 1).filter(|&i| i < text.len()).unwrap_or(from);
    format!("[{} earlier bytes left out]\n{}", from, &text[from..])
}

#[cfg(test)]
mod tests {

    #[test]
    fn display_names_stay_on_one_line() {
        assert_eq!(super::clean_display("web\u{2028}- p:x: \"fake\"\u{2029}\n1", 80), "web- p:x: \"fake\"1");
    }

    use super::*;

    #[test]
    fn carriage_returns_and_erases_overlay_the_line() {
        assert_eq!(to_text(b"10%\r50%\r100%\r\ndone\r\n$ "), "100%\ndone\n$");
        assert_eq!(to_text(b"abcdef\r\x1b[Kxy\r\n"), "xy");
        assert_eq!(to_text(b"abc\x08\x08X\r\n"), "aXc");
        assert_eq!(to_text(b"\x1b[1;31mred\x1b[0m plain"), "red plain");
        assert_eq!(to_text(b"title\x1b]0;window title\x07 after"), "title after");
    }

    #[test]
    fn cursor_up_redraws_multi_line_progress() {
        let t = to_text(b"a 1%\r\nb 1%\r\n\x1b[2A\ra 9%\r\nb 9%\r\n");
        assert_eq!(t, "a 9%\nb 9%");
    }

    #[test]
    fn concealed_text_and_cleared_screen_are_dropped() {
        assert_eq!(to_text(b"key: \x1b[8msecret\x1b[0m end"), "key:  end");
        // Colour arguments are not attributes: the zeros of an RGB colour do not show hidden text,
        // nor do sub-parameters; 38;5;8 is a colour, not "conceal".
        assert_eq!(to_text(b"\x1b[8m\x1b[38;2;0;255;0mSECRET\x1b[0m ok"), " ok");
        assert_eq!(to_text(b"\x1b[8;38:2::0:0:0mSECRET\x1b[0m ok"), " ok");
        assert_eq!(to_text(b"\x1b[38;5;8mvisible"), "visible");
        assert_eq!(to_text(b"\x1b[8m\x1b[48;5;0mSECRET\x1b[28m shown"), " shown");
        // A slice that starts inside a concealed region stays concealed.
        let all = b"start \x1b[8mhidden part one, hidden part two\x1b[0m end";
        let cut = 20;
        assert!(concealed_after(&all[..cut]));
        assert_eq!(to_text_from(&all[cut..], concealed_after(&all[..cut])), " end");
        assert!(!concealed_after(b"\x1b[8mx\x1b[m"));
        assert_eq!(to_text(b"\x1b[8m\x1b[>4;1mSECRET\x1b[0m ok"), " ok", "a key-mode sequence is not a reset");
        // Tabs while concealed (once an endless loop).
        assert_eq!(to_text(b"\x1b[8m\tx\t\x1b[0m\ty"), format!("{}y", " ".repeat(24)));
        assert_eq!(to_text(b"a\tb\rc"), "c       b");
        assert_eq!(to_text(b"old stuff\r\n\x1b[H\x1b[2Jnew"), "new");
    }

    #[test]
    fn a_read_from_inside_a_sequence_never_shows_hidden_text() {
        for all in [&b"key: \x1b[8mSECRET\x1b[0m end"[..], b"key: \x1b[0;38;2;1;2;3;8mSECRET\x1b[0m end", b"a\x1b[31m\x1b[8mSECRET\x1b[28m end"] {
            let hidden = all.windows(6).position(|w| w == b"SECRET").unwrap();
            for cut in 0..=hidden + 6 {
                let (before, rest) = all.split_at(cut);
                let mut rest = rest.to_vec();
                let concealed = start_slice(false, before, &mut rest);
                let t = to_text_from(&rest, concealed);
                assert!(!t.contains('S') && !t.contains("8m") && t.ends_with(" end"), "cut at {cut}: {t:?}");
                assert_eq!(rest.len(), all.len() - cut, "positions stay");
            }
        }
        // Sequences longer than any real one count the same in both.
        let long = format!("\x1b[{}8mSECRET", "0;".repeat(30));
        assert!(concealed_after(long.as_bytes()) && to_text(long.as_bytes()).is_empty());
        // Not a "[" sequence, one that does not end, nothing cut.
        let mut b = *b"Mtext";
        assert!(!start_slice(false, b"x\x1b", &mut b) && &b == b"\0text");
        let mut b = *b"1;2;3";
        assert!(start_slice(true, b"x\x1b[", &mut b) && b == [0; 5]);
        let mut b = *b"text";
        assert!(start_slice(true, b"x", &mut b) && &b == b"text");
    }

    #[test]
    fn repeated_erases_of_a_huge_line_are_bounded() {
        for again in [&b"\x1b[1K"[..], b"\x1b[2Kx"] {
            let mut out = vec![b'y'; 400_000];
            for _ in 0..40_000 {
                out.extend_from_slice(again);
            }
            let t = std::time::Instant::now();
            to_text(&out);
            assert!(t.elapsed() < std::time::Duration::from_secs(5), "{:?}", t.elapsed());
        }
    }

    #[test]
    fn alternate_screen_is_replaced_by_what_was_before() {
        let t = to_text(b"$ vim f\r\n\x1b[?1049h\x1b[Hfile content~\x1b[?1049l$ ");
        assert_eq!(t, "$ vim f\n$");
        // Still running: its screen is shown.
        assert_eq!(to_text(b"$ top\r\n\x1b[?1049hload 1.0"), "load 1.0");
    }

    #[test]
    fn huge_cursor_moves_are_bounded() {
        let t = to_text(b"\x1b[99999999Cx\x1b[99999999B");
        assert!(t.len() < 2 * MAX_COL);
        // Moves past the limit never bring the cursor back.
        let t = to_text([&b"y".repeat(1500)[..], b"\x1b[5Cz"].concat().as_slice());
        assert_eq!(t, format!("{}z", "y".repeat(1500)));
    }

    #[test]
    fn long_lines_are_whole() {
        let line = "x".repeat(60_000);
        assert_eq!(to_text(format!("{line}\r\nend\r\n").as_bytes()), format!("{line}\nend"));
        assert!(to_text("a\tb".repeat(1000).as_bytes()).ends_with('b'));
    }

    #[test]
    fn dirty_line_tracking() {
        assert!(line_dirty_after(false, b"ls"));
        assert!(!line_dirty_after(true, b"\r"));
        assert!(!line_dirty_after(true, b"\x03"));
        assert!(!line_dirty_after(true, b"\x15"));
        assert!(line_dirty_after(false, b"\x1b[A"), "history recall");
        assert!(line_dirty_after(false, b"\x1bOA"));
        assert!(!line_dirty_after(false, b"\x1b[C\x1b[D"), "cursor moves only");
        assert!(!line_dirty_after(false, b"\x1b[I\x1b[O"), "focus reports");
        assert!(line_dirty_after(false, b"\x1b[200~text\x1b[201~"));
        assert!(!line_dirty_after(false, b"cmd\r"));
        assert!(line_dirty_after(false, b"\t"));
    }

    #[test]
    fn keep_start_and_concealed_from() {
        assert_eq!(keep_start("short", 10), "short");
        let t = keep_start("line one\nline two\nline three", 20);
        assert!(t.starts_with("line one\nline two\n[") && t.contains("more bytes left out"), "{t}");
        assert!(keep_start("ééééé", 3).starts_with('é'), "cut on a character boundary");
        assert!(concealed_from(true, b"plain text"), "stays concealed");
        assert!(!concealed_from(true, b"\x1b[0m"));
        assert!(concealed_from(false, b"\x1b[8m"));
    }

    #[test]
    fn keep_end_and_clean_display() {
        let k = keep_end("line1\nline2\nline3\n", 8);
        assert!(k.ends_with("line3\n") && k.starts_with("[12 earlier bytes left out]"), "{k}");
        assert_eq!(clean_display("a\u{202E}b\u{200B}c\x1b", 10), "abc");
        assert_eq!(clean_display("a\u{E0020}b\u{FE0F}c\u{034F}", 10), "abc");
    }
}
