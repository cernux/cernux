//! Byte encodings to try for a key passphrase.
//!
//! Keys created with `ssh-keygen` in a Windows console may have been encrypted with the
//! passphrase in the console code page (CP850 for Western European OEM consoles, or
//! Windows-1252) instead of UTF-8. A passphrase with accents (ç, ã, é, €...) then never matches
//! when typed as UTF-8. Trying the same characters in these encodings is purely local (the key
//! is decrypted on this machine; nothing is sent to any server) and adds no guessing: the user
//! typed exactly these characters.

use zeroize::Zeroizing;

/// CP850 bytes 0x80..=0xFF as Unicode code points (standard IBM code page 850 table).
const CP850_HIGH: [u32; 128] = [
    0x00C7, 0x00FC, 0x00E9, 0x00E2, 0x00E4, 0x00E0, 0x00E5, 0x00E7, 0x00EA, 0x00EB, 0x00E8, 0x00EF, 0x00EE, 0x00EC, 0x00C4, 0x00C5,
    0x00C9, 0x00E6, 0x00C6, 0x00F4, 0x00F6, 0x00F2, 0x00FB, 0x00F9, 0x00FF, 0x00D6, 0x00DC, 0x00F8, 0x00A3, 0x00D8, 0x00D7, 0x0192,
    0x00E1, 0x00ED, 0x00F3, 0x00FA, 0x00F1, 0x00D1, 0x00AA, 0x00BA, 0x00BF, 0x00AE, 0x00AC, 0x00BD, 0x00BC, 0x00A1, 0x00AB, 0x00BB,
    0x2591, 0x2592, 0x2593, 0x2502, 0x2524, 0x00C1, 0x00C2, 0x00C0, 0x00A9, 0x2563, 0x2551, 0x2557, 0x255D, 0x00A2, 0x00A5, 0x2510,
    0x2514, 0x2534, 0x252C, 0x251C, 0x2500, 0x253C, 0x00E3, 0x00C3, 0x255A, 0x2554, 0x2569, 0x2566, 0x2560, 0x2550, 0x256C, 0x00A4,
    0x00F0, 0x00D0, 0x00CA, 0x00CB, 0x00C8, 0x0131, 0x00CD, 0x00CE, 0x00CF, 0x2518, 0x250C, 0x2588, 0x2584, 0x00A6, 0x00CC, 0x2580,
    0x00D3, 0x00DF, 0x00D4, 0x00D2, 0x00F5, 0x00D5, 0x00B5, 0x00FE, 0x00DE, 0x00DA, 0x00DB, 0x00D9, 0x00FD, 0x00DD, 0x00AF, 0x00B4,
    0x00AD, 0x00B1, 0x2017, 0x00BE, 0x00B6, 0x00A7, 0x00F7, 0x00B8, 0x00B0, 0x00A8, 0x00B7, 0x00B9, 0x00B3, 0x00B2, 0x25A0, 0x00A0,
];

/// Windows-1252 bytes 0x80..=0x9F (0 = undefined); 0xA0..=0xFF equal Latin-1.
const CP1252_C1: [u32; 32] = [
    0x20AC, 0, 0x201A, 0x0192, 0x201E, 0x2026, 0x2020, 0x2021, 0x02C6, 0x2030, 0x0160, 0x2039, 0x0152, 0, 0x017D, 0,
    0, 0x2018, 0x2019, 0x201C, 0x201D, 0x2022, 0x2013, 0x2014, 0x02DC, 0x2122, 0x0161, 0x203A, 0x0153, 0, 0x017E, 0,
];

fn encode_cp850(s: &str) -> Option<Vec<u8>> {
    s.chars()
        .map(|c| {
            let u = c as u32;
            if u < 0x80 {
                Some(u as u8)
            } else if c == '€' {
                Some(0xD5) // CP858 (CP850 with the euro sign)
            } else {
                CP850_HIGH.iter().position(|&x| x == u).map(|i| 0x80 + i as u8)
            }
        })
        .collect()
}

fn encode_cp1252(s: &str) -> Option<Vec<u8>> {
    s.chars()
        .map(|c| {
            let u = c as u32;
            if u < 0x80 || (0xA0..=0xFF).contains(&u) {
                Some(u as u8)
            } else {
                CP1252_C1.iter().position(|&x| x == u && x != 0).map(|i| 0x80 + i as u8)
            }
        })
        .collect()
}

/// UTF-8 first; for non-ASCII passphrases also Windows-1252 and CP850 (deduplicated).
pub fn variants(pass: &str) -> Vec<Zeroizing<Vec<u8>>> {
    let mut v: Vec<Zeroizing<Vec<u8>>> = vec![Zeroizing::new(pass.as_bytes().to_vec())];
    if !pass.is_ascii() {
        for enc in [encode_cp1252(pass), encode_cp850(pass)].into_iter().flatten() {
            let enc = Zeroizing::new(enc);
            if !v.iter().any(|x| x.as_slice() == enc.as_slice()) {
                v.push(enc);
            }
        }
    }
    v
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ascii_has_single_variant() {
        assert_eq!(variants("plain pass 1").len(), 1);
    }

    #[test]
    fn portuguese_accents_in_code_pages() {
        let v = variants("çãé€");
        assert_eq!(v[0].as_slice(), "çãé€".as_bytes());
        assert!(v.iter().any(|x| x.as_slice() == [0xE7, 0xE3, 0xE9, 0x80]), "cp1252");
        assert!(v.iter().any(|x| x.as_slice() == [0x87, 0xC6, 0x82, 0xD5]), "cp850/858");
    }

    #[test]
    fn unencodable_chars_skip_code_pages() {
        assert_eq!(variants("☕").len(), 1);
    }
}
