//! Host discovery from arbitrary text (spec §3.1).
//!
//! * Content is untrusted data: never executed, never sent anywhere, no DNS/ping/port scan.
//! * Candidates are found by a byte scanner and **validated with `std::net` parsers**.
//! * CIDR, netmasks and non-usable addresses are reported as special candidates and never
//!   expanded. Ports found next to addresses are ignored (SSH uses the configured port).
//! * Only normalized addresses are returned; nothing else from the file is kept.

use std::collections::HashSet;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};

use serde::Serialize;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum SpecialReason {
    Cidr,
    Netmask,
    Unspecified,
    Broadcast,
    Multicast,
    Loopback,
    LinkLocal,
    Reserved,
    PossibleVersion,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Special {
    pub text: String,
    pub reason: SpecialReason,
}

#[derive(Debug, Default, Clone, Serialize)]
pub struct Extraction {
    /// Unique, normalized, usable host addresses in order of first appearance.
    pub hosts: Vec<String>,
    /// Unique special candidates (not added as hosts).
    pub special: Vec<Special>,
    /// True if the host limit was reached.
    pub truncated: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Kind {
    Host,
    Special(SpecialReason),
}

#[derive(Debug, Clone)]
struct Found {
    normalized: String,
    text: String,
    kind: Kind,
}

#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum DecodeError {
    #[error("This looks like a binary file ({0}). Only text files are supported.")]
    Binary(&'static str),
    #[error("This file does not look like text.")]
    NotText,
}

/// Normalize an IP: IPv4-mapped IPv6 becomes IPv4; IPv6 uses RFC 5952 form.
pub fn normalize_ip(ip: IpAddr) -> String {
    match ip {
        IpAddr::V6(v6) => match v6.to_ipv4_mapped() {
            Some(v4) => v4.to_string(),
            None => v6.to_string(),
        },
        IpAddr::V4(v4) => v4.to_string(),
    }
}

/// Decode an uploaded file into text, rejecting binary/compressed/office formats.
pub fn decode_text(bytes: &[u8]) -> Result<String, DecodeError> {
    const MAGIC: &[(&[u8], &str)] = &[
        (b"%PDF", "PDF"),
        (b"PK\x03\x04", "ZIP/DOCX/XLSX"),
        (b"\x1f\x8b", "gzip"),
        (b"7z\xbc\xaf\x27\x1c", "7-Zip"),
        (b"Rar!", "RAR"),
        (b"\x89PNG", "PNG"),
        (b"GIF8", "GIF"),
        (b"\xff\xd8\xff", "JPEG"),
        (b"\x7fELF", "executable"),
        (b"MZ", "executable"),
        (b"\xd0\xcf\x11\xe0", "Office document"),
        (b"BZh", "bzip2"),
        (b"\xfd7zXZ", "xz"),
        (b"SQLite format 3", "SQLite"),
    ];
    for (m, name) in MAGIC {
        if bytes.starts_with(m) {
            return Err(DecodeError::Binary(name));
        }
    }
    if let Some(rest) = bytes.strip_prefix(b"\xff\xfe") {
        return decode_utf16(rest, true);
    }
    if let Some(rest) = bytes.strip_prefix(b"\xfe\xff") {
        return decode_utf16(rest, false);
    }
    let bytes = bytes.strip_prefix(b"\xef\xbb\xbf").unwrap_or(bytes);
    let head = &bytes[..bytes.len().min(64 * 1024)];
    if head.contains(&0) {
        return Err(DecodeError::Binary("contains NUL bytes"));
    }
    let text = match std::str::from_utf8(bytes) {
        Ok(s) => s.to_string(),
        // Legacy single-byte encodings (e.g. Windows-1252): IP characters are ASCII anyway.
        Err(_) => bytes.iter().map(|&b| b as char).collect(),
    };
    let controls = text
        .chars()
        .take(64 * 1024)
        .filter(|c| c.is_control() && !matches!(c, '\n' | '\r' | '\t' | '\x0c'))
        .count();
    if controls * 100 > text.chars().take(64 * 1024).count().max(1) {
        return Err(DecodeError::NotText);
    }
    Ok(text)
}

/// Readable strings of a binary file (like `strings`): ASCII runs and UTF-16LE runs of at
/// least 4 characters, one per line. Used for undocumented binary profile formats
/// (Bitvise .tlp); the result only feeds IP extraction.
pub fn extract_strings(bytes: &[u8]) -> String {
    const MIN: usize = 4;
    let printable = |c: u8| (0x20..0x7f).contains(&c);
    let mut out = String::new();
    let mut run = String::new();
    for &b in bytes {
        if printable(b) {
            run.push(b as char);
        } else {
            if run.len() >= MIN {
                out.push_str(&run);
                out.push('\n');
            }
            run.clear();
        }
    }
    if run.len() >= MIN {
        out.push_str(&run);
        out.push('\n');
    }
    for start in 0..2 {
        run.clear();
        // `get`: an empty file has no byte at offset 1 (slicing would panic).
        for pair in bytes.get(start..).unwrap_or_default().chunks_exact(2) {
            if printable(pair[0]) && pair[1] == 0 {
                run.push(pair[0] as char);
            } else {
                if run.len() >= MIN {
                    out.push_str(&run);
                    out.push('\n');
                }
                run.clear();
            }
        }
        if run.len() >= MIN {
            out.push_str(&run);
            out.push('\n');
        }
    }
    out
}

fn decode_utf16(b: &[u8], le: bool) -> Result<String, DecodeError> {
    let units = b.chunks_exact(2).map(|c| if le { u16::from_le_bytes([c[0], c[1]]) } else { u16::from_be_bytes([c[0], c[1]]) });
    Ok(char::decode_utf16(units).map(|r| r.unwrap_or('\u{fffd}')).collect())
}

fn is_alnum(b: u8) -> bool {
    b.is_ascii_alphanumeric()
}

fn classify_v4(ip: Ipv4Addr) -> Kind {
    let o = ip.octets();
    if ip.is_unspecified() {
        Kind::Special(SpecialReason::Unspecified)
    } else if ip.is_broadcast() {
        Kind::Special(SpecialReason::Broadcast)
    } else if o[0] == 255 && is_contiguous_mask(u32::from(ip)) {
        Kind::Special(SpecialReason::Netmask)
    } else if ip.is_multicast() {
        Kind::Special(SpecialReason::Multicast)
    } else if ip.is_loopback() {
        Kind::Special(SpecialReason::Loopback)
    } else if ip.is_link_local() {
        Kind::Special(SpecialReason::LinkLocal)
    } else if o[0] >= 240 || o[0] == 0 {
        Kind::Special(SpecialReason::Reserved)
    } else {
        Kind::Host
    }
}

fn is_contiguous_mask(m: u32) -> bool {
    m != 0 && (!m).wrapping_add(1) & !m == 0
}

fn classify_v6(ip: Ipv6Addr) -> Kind {
    if let Some(v4) = ip.to_ipv4_mapped() {
        return classify_v4(v4);
    }
    let s0 = ip.segments()[0];
    if ip.is_unspecified() {
        Kind::Special(SpecialReason::Unspecified)
    } else if ip.is_loopback() {
        Kind::Special(SpecialReason::Loopback)
    } else if ip.is_multicast() {
        Kind::Special(SpecialReason::Multicast)
    } else if (s0 & 0xffc0) == 0xfe80 {
        Kind::Special(SpecialReason::LinkLocal)
    } else {
        Kind::Host
    }
}

/// Reads an optional "/prefix" at `j`. Returns (prefix, new_end).
fn read_prefix(b: &[u8], j: usize, max: u32) -> Option<(u32, usize)> {
    if b.get(j) != Some(&b'/') {
        return None;
    }
    let mut k = j + 1;
    while k < b.len() && b[k].is_ascii_digit() && k - j <= 3 {
        k += 1;
    }
    if k == j + 1 || (k < b.len() && is_alnum(b[k])) {
        return None;
    }
    let p: u32 = std::str::from_utf8(&b[j + 1..k]).ok()?.parse().ok()?;
    (p <= max).then_some((p, k))
}

fn preceded_by_version_word(s: &str, start: usize) -> bool {
    let from = start.saturating_sub(12);
    let window = s.get(from..start).unwrap_or("").to_ascii_lowercase();
    window.contains("version") || window.ends_with("ver ") || window.ends_with("v ") || window.contains("release")
}

fn scan(s: &str) -> Vec<Found> {
    let mut out = Vec::new();
    scan_each(s, |f| {
        out.push(f);
        true
    });
    out
}

/// Every address in `s`, in order, handed to `emit` (nothing accumulates here: a file repeating
/// one address millions of times costs no memory); stops when `emit` returns false.
fn scan_each(s: &str, mut emit: impl FnMut(Found) -> bool) {
    let b = s.as_bytes();
    // Bytes inside an IPv6 address (one bit each): the IPv4 pass skips them.
    let mut taken = vec![0u64; b.len() / 64 + 1];
    let take = |taken: &mut Vec<u64>, from: usize, to: usize| (from..to).for_each(|t| taken[t / 64] |= 1 << (t % 64));
    let is_taken = |taken: &Vec<u64>, t: usize| taken[t / 64] >> (t % 64) & 1 == 1;

    // ---- IPv6 (bracketed and bare); done first so embedded IPv4 is not double counted.
    let mut i = 0;
    while i < b.len() {
        let c = b[i];
        if c == b'[' {
            if let Some(rel) = b[i + 1..b.len().min(i + 64)].iter().position(|&x| x == b']') {
                let inner = &s[i + 1..i + 1 + rel];
                let addr = inner.split('%').next().unwrap_or("");
                if addr.contains(':') {
                    if let Ok(ip) = addr.parse::<Ipv6Addr>() {
                        let end = i + 2 + rel;
                        if !emit(Found { normalized: normalize_ip(IpAddr::V6(ip)), text: s[i..end].to_string(), kind: classify_v6(ip) }) {
                            return;
                        }
                        take(&mut taken, i, end);
                        i = end;
                        continue;
                    }
                }
            }
            i += 1;
            continue;
        }
        let starts = (c.is_ascii_hexdigit() || c == b':')
            && (i == 0 || !(is_alnum(b[i - 1]) || b[i - 1] == b':' || b[i - 1] == b'.'));
        if !starts {
            i += 1;
            continue;
        }
        let mut j = i;
        while j < b.len() && (b[j].is_ascii_hexdigit() || b[j] == b':' || b[j] == b'.') {
            j += 1;
        }
        let mut end = j;
        // Trim sentence punctuation.
        while end > i && (b[end - 1] == b'.' || (b[end - 1] == b':' && !(end >= 2 && b[end - 2] == b':'))) {
            end -= 1;
        }
        let token = &s[i..end];
        if token.bytes().filter(|&x| x == b':').count() >= 2 {
            let mut k = end;
            if b.get(k) == Some(&b'%') {
                k += 1;
                // Interface names are short (IFNAMSIZ 16 on Linux); a longer run is not a zone id
                // and would otherwise be copied into the "special" entry shown in the UI.
                let zone_start = k;
                while k < b.len() && k - zone_start < 64 && (is_alnum(b[k]) || b[k] == b'_' || b[k] == b'-') {
                    k += 1;
                }
            }
            let right_ok = k >= b.len() || !is_alnum(b[k]) || end < j;
            if right_ok {
                if let Ok(ip) = token.parse::<Ipv6Addr>() {
                    let (kind, k2) = match read_prefix(b, k, 128) {
                        Some((128, k2)) => (classify_v6(ip), k2),
                        Some((_, k2)) => (Kind::Special(SpecialReason::Cidr), k2),
                        None => (classify_v6(ip), k),
                    };
                    if !emit(Found { normalized: normalize_ip(IpAddr::V6(ip)), text: s[i..k2].to_string(), kind }) {
                        return;
                    }
                    take(&mut taken, i, k2);
                    i = k2;
                    continue;
                }
            }
        }
        i = j.max(i + 1);
    }

    // ---- IPv4
    let mut i = 0;
    while i < b.len() {
        if is_taken(&taken, i) || !b[i].is_ascii_digit() || (i > 0 && (is_alnum(b[i - 1]) || b[i - 1] == b'.')) {
            i += 1;
            continue;
        }
        // Parse d{1,3}(.d{1,3}){3}
        let mut j = i;
        let mut parts = 0;
        let mut ok = true;
        loop {
            let st = j;
            while j < b.len() && b[j].is_ascii_digit() && j - st < 4 {
                j += 1;
            }
            let len = j - st;
            if len == 0 || len > 3 {
                ok = false;
                break;
            }
            parts += 1;
            if parts == 4 {
                break;
            }
            if b.get(j) == Some(&b'.') && b.get(j + 1).is_some_and(|x| x.is_ascii_digit()) {
                j += 1;
            } else {
                ok = false;
                break;
            }
        }
        // Skip the whole digit/dot run on failure to avoid re-matching inside it.
        let skip_run = |mut k: usize| {
            while k < b.len() && (b[k].is_ascii_digit() || b[k] == b'.') {
                k += 1;
            }
            k
        };
        if !ok {
            i = skip_run(i);
            continue;
        }
        // Right boundary: not followed by alnum or ".<digit>" (e.g. 1.2.3.4.5 is not an IP).
        if j < b.len() && (is_alnum(b[j]) || (b[j] == b'.' && b.get(j + 1).is_some_and(|x| x.is_ascii_digit()))) {
            i = skip_run(j);
            continue;
        }
        let text = &s[i..j];
        let ip = match text.parse::<Ipv4Addr>() {
            Ok(ip) => ip, // std rejects octets > 255 and leading zeros (ambiguous octal)
            Err(_) => {
                i = j;
                continue;
            }
        };
        let (kind, end) = match read_prefix(b, j, 32) {
            Some((32, k)) => (classify_v4(ip), k),
            Some((_, k)) => (Kind::Special(SpecialReason::Cidr), k),
            None => {
                let k = classify_v4(ip);
                if k == Kind::Host && preceded_by_version_word(s, i) {
                    (Kind::Special(SpecialReason::PossibleVersion), j)
                } else {
                    (k, j)
                }
            }
        };
        if !emit(Found { normalized: ip.to_string(), text: s[i..end].to_string(), kind }) {
            return;
        }
        i = end;
    }
}

/// Extract usable hosts and special candidates from text.
pub fn extract(text: &str, max_hosts: usize) -> Extraction {
    let mut ex = Extraction::default();
    let mut seen_hosts = HashSet::new();
    let mut seen_special = HashSet::new();
    // Deduplicated as found; past the host limit the scan stops (the list is cut anyway).
    scan_each(text, |f| {
        match f.kind {
            Kind::Host => {
                if seen_hosts.contains(&f.normalized) {
                    return true;
                }
                if ex.hosts.len() >= max_hosts {
                    ex.truncated = true;
                    return false;
                }
                seen_hosts.insert(f.normalized.clone());
                ex.hosts.push(f.normalized);
            }
            Kind::Special(reason) => {
                if seen_special.len() < 1000 && seen_special.insert(f.text.clone()) {
                    ex.special.push(Special { text: f.text, reason });
                }
            }
        }
        true
    });
    ex
}

/// True if `haystack` mentions `target` as a complete address (boundary-checked):
/// 10.0.0.1 never matches 10.0.0.10. Works for IPs (normalized compare) and hostnames.
pub fn text_mentions_host(haystack: &str, target: &str) -> bool {
    if let Ok(ip) = target.parse::<IpAddr>() {
        let t = normalize_ip(ip);
        return scan(haystack).iter().any(|f| {
            f.normalized == t && !matches!(f.kind, Kind::Special(SpecialReason::Cidr) | Kind::Special(SpecialReason::Netmask))
        });
    }
    let h = haystack.to_ascii_lowercase();
    let t = target.to_ascii_lowercase();
    if t.is_empty() {
        return false;
    }
    let hb = h.as_bytes();
    let bound = |x: Option<&u8>| x.is_none_or(|c| !(is_alnum(*c) || *c == b'-' || *c == b'.' || *c == b'_'));
    let mut from = 0;
    while let Some(pos) = h[from..].find(&t) {
        let st = from + pos;
        let en = st + t.len();
        let before = if st == 0 { None } else { hb.get(st - 1) };
        // Allow a trailing dot only as sentence punctuation.
        let after_ok = bound(hb.get(en)) || (hb.get(en) == Some(&b'.') && bound(hb.get(en + 1)));
        if bound(before) && after_ok {
            return true;
        }
        from = st + 1;
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hosts(t: &str) -> Vec<String> {
        extract(t, 10_000).hosts
    }
    fn specials(t: &str) -> Vec<(String, SpecialReason)> {
        extract(t, 10_000).special.into_iter().map(|s| (s.text, s.reason)).collect()
    }

    #[test]
    fn basic_ipv4_formats() {
        let t = "web1 ansible_host=10.0.0.11\n10.0.0.12:2222, \"192.0.2.50\"\nhttp://198.51.100.7/path";
        assert_eq!(hosts(t), vec!["10.0.0.11", "10.0.0.12", "192.0.2.50", "198.51.100.7"]);
    }

    #[test]
    fn yaml_json_csv_ini_hcl() {
        let yaml = "all:\n  hosts:\n    db: {ansible_host: 10.1.0.5}\n";
        let json = r#"{"servers":[{"ip":"10.1.0.6"},{"ip":"10.1.0.6"}]}"#;
        let csv = "name,ip\nweb,10.1.0.7\n";
        let ini = "[web]\nweb01 ansible_host=10.1.0.8 ansible_user=admin ansible_password=Secr3t!\n";
        let hcl = "resource \"x\" \"y\" {\n  private_ip = \"10.1.0.9\"\n}\n";
        assert_eq!(hosts(yaml), vec!["10.1.0.5"]);
        assert_eq!(hosts(json), vec!["10.1.0.6"]);
        assert_eq!(hosts(csv), vec!["10.1.0.7"]);
        assert_eq!(hosts(ini), vec!["10.1.0.8"]);
        assert_eq!(hosts(hcl), vec!["10.1.0.9"]);
    }

    #[test]
    fn invalid_and_versions_rejected() {
        assert!(hosts("999.1.1.1 1.2.3 01.2.3.4 1.2.3.4.5 v1.2.3.4 10.0.0.1a").is_empty());
        let s = specials("nginx version 1.25.3.1 installed");
        assert_eq!(s, vec![("1.25.3.1".into(), SpecialReason::PossibleVersion)]);
    }

    #[test]
    fn boundaries_no_partial_matches() {
        assert_eq!(hosts("x110.0.0.1 10.0.0.10"), vec!["10.0.0.10"]);
    }

    #[test]
    fn cidr_and_masks_not_expanded() {
        let e = extract("net 10.0.0.0/8 mask 255.255.255.0 host 10.0.0.5/32 bcast 255.255.255.255 any 0.0.0.0", 100);
        assert_eq!(e.hosts, vec!["10.0.0.5"]);
        let r: Vec<_> = e.special.iter().map(|s| s.reason).collect();
        assert_eq!(r, vec![SpecialReason::Cidr, SpecialReason::Netmask, SpecialReason::Broadcast, SpecialReason::Unspecified]);
    }

    #[test]
    fn special_addresses() {
        let t = "127.0.0.1 224.0.0.1 169.254.1.1 240.0.0.1 ::1 fe80::1%eth0 ff02::1";
        let mut got = specials(t);
        got.sort_by(|a, b| a.0.cmp(&b.0));
        assert_eq!(
            got,
            vec![
                ("127.0.0.1".to_string(), SpecialReason::Loopback),
                ("169.254.1.1".to_string(), SpecialReason::LinkLocal),
                ("224.0.0.1".to_string(), SpecialReason::Multicast),
                ("240.0.0.1".to_string(), SpecialReason::Reserved),
                ("::1".to_string(), SpecialReason::Loopback),
                ("fe80::1%eth0".to_string(), SpecialReason::LinkLocal),
                ("ff02::1".to_string(), SpecialReason::Multicast),
            ]
        );
        assert!(hosts(t).is_empty());
    }

    #[test]
    fn ipv6_forms_and_normalization() {
        let t = "a 2001:DB8:0:0:0:0:0:1 b [2001:db8::2]:2222 c 2001:db8::3. d ::ffff:192.0.2.9 e 2001:db8::/32";
        assert_eq!(hosts(t), vec!["2001:db8::1", "2001:db8::2", "2001:db8::3", "192.0.2.9"]);
        assert_eq!(specials(t), vec![("2001:db8::/32".into(), SpecialReason::Cidr)]);
    }

    #[test]
    fn not_ipv6_false_positives() {
        assert!(hosts("time 12:30:45 mac aa:bb:cc:dd:ee:ff std::vector Foo::Bar").is_empty());
    }

    #[test]
    fn dedup_preserves_order() {
        assert_eq!(hosts("10.0.0.2 10.0.0.1 10.0.0.2"), vec!["10.0.0.2", "10.0.0.1"]);
    }

    #[test]
    fn host_limit() {
        let t: String = (1..=50).map(|i| format!("10.0.0.{i} ")).collect();
        let e = extract(&t, 10);
        assert_eq!(e.hosts.len(), 10);
        assert!(e.truncated);
    }

    #[test]
    fn decode_rejects_binary() {
        assert_eq!(decode_text(b"%PDF-1.7 ...").unwrap_err(), DecodeError::Binary("PDF"));
        assert!(matches!(decode_text(b"PK\x03\x04xxxx"), Err(DecodeError::Binary(_))));
        assert!(matches!(decode_text(b"abc\0def"), Err(DecodeError::Binary(_))));
    }

    #[test]
    fn decode_utf16_and_latin1() {
        let utf16: Vec<u8> = [0xFF, 0xFE].into_iter().chain("ip 10.9.9.9".encode_utf16().flat_map(|u| u.to_le_bytes())).collect();
        assert_eq!(hosts(&decode_text(&utf16).unwrap()), vec!["10.9.9.9"]);
        let latin1 = b"servidor \xe9 10.8.8.8";
        assert_eq!(hosts(&decode_text(latin1).unwrap()), vec!["10.8.8.8"]);
    }

    #[test]
    fn strings_from_binary_profile() {
        let mut blob = vec![0u8, 1, 2, 0xff];
        blob.extend_from_slice(b"\x0b\x00\x00\x00192.0.2.77\x00\x16\x00");
        blob.extend("198.51.100.8".encode_utf16().flat_map(|u| u.to_le_bytes()));
        blob.extend_from_slice(&[0, 0, 7, 9, 0x80]);
        let text = extract_strings(&blob);
        assert_eq!(hosts(&text), vec!["192.0.2.77", "198.51.100.8"]);
        assert!(decode_text(&blob).is_err(), "regular import still rejects binaries");
    }

    #[test]
    fn mentions_host_boundaries() {
        assert!(text_mentions_host("ssh://10.0.0.1:22", "10.0.0.1"));
        assert!(text_mentions_host("Server 10.0.0.1.", "10.0.0.1"));
        assert!(!text_mentions_host("10.0.0.10", "10.0.0.1"));
        assert!(!text_mentions_host("110.0.0.1", "10.0.0.1"));
        assert!(!text_mentions_host("10.0.0.0/24", "10.0.0.0"));
        assert!(text_mentions_host("[2001:db8::1]:22", "2001:0db8::1"));
        assert!(text_mentions_host("host db.example.test here", "db.example.test"));
        assert!(!text_mentions_host("mydb.example.test", "db.example.test"));
        assert!(!text_mentions_host("db.example.testing", "db.example.test"));
    }

    #[test]
    fn strings_of_tiny_files_do_not_panic() {
        assert_eq!(extract_strings(b""), "");
        assert_eq!(extract_strings(b"a"), "");
        assert!(crate::sources::extract_bytes("empty.tlp", b"").unwrap().hosts.is_empty());
    }

    #[test]
    fn ipv6_zone_id_is_bounded() {
        let long = format!("fe80::1%{} ", "a".repeat(100_000));
        let ex = extract(&long, 100);
        assert!(ex.special.iter().all(|s| s.text.len() < 200), "zone id copied in full");
    }

    #[test]
    fn repeated_addresses_and_the_host_limit() {
        let ex = extract(&"10.0.0.1 [2001:db8::1] ".repeat(200_000), 100);
        assert_eq!(ex.hosts, vec!["2001:db8::1".to_string(), "10.0.0.1".to_string()]);
        assert!(!ex.truncated);
        let many: String = (1..=20).map(|i| format!("10.0.0.{i}\n")).collect();
        let ex = extract(&many, 5);
        assert_eq!(ex.hosts.len(), 5);
        assert!(ex.truncated);
    }
}
