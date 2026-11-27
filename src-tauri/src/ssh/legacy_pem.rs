//! Decryption of legacy OpenSSL "traditional" encrypted PEM private keys:
//!
//! ```text
//! -----BEGIN RSA PRIVATE KEY-----        (or EC / DSA)
//! Proc-Type: 4,ENCRYPTED
//! DEK-Info: AES-256-CBC,<hex IV>
//! <base64>
//! ```
//!
//! `russh` only handles the AES-128-CBC variant; keys created by `openssl genrsa -aes256/-des3`
//! or older tools fail even with the right passphrase. Format (OpenSSL `PEM_read_bio`):
//! key = EVP_BytesToKey(MD5, passphrase, salt = first 8 bytes of IV, 1 iteration), CBC with
//! PKCS#7 padding. Only maintained RustCrypto primitives are used (aes, des, cbc, md-5).
//! The output is the same key re-encoded as an *unencrypted* PEM, kept only in zeroizing memory.

use aes::cipher::{block_padding::Pkcs7, BlockDecryptMut, KeyIvInit};
use base64::engine::general_purpose::STANDARD as B64;
use base64::Engine;
use md5::{Digest, Md5};
use zeroize::Zeroizing;

#[derive(Debug, PartialEq, Eq)]
pub enum LegacyPemError {
    NotLegacy,
    Unsupported(String),
    Malformed,
    /// Padding/structure check failed: almost always a wrong passphrase.
    Decrypt,
}

pub fn is_legacy_encrypted(content: &str) -> bool {
    content.contains("Proc-Type: 4,ENCRYPTED") && content.contains("DEK-Info:")
}

fn evp_bytes_to_key(pass: &[u8], salt: &[u8], len: usize) -> Zeroizing<Vec<u8>> {
    let mut out = Zeroizing::new(Vec::with_capacity(len + 16));
    let mut prev: Option<Zeroizing<Vec<u8>>> = None;
    while out.len() < len {
        let mut h = Md5::new();
        if let Some(p) = &prev {
            h.update(p.as_slice());
        }
        h.update(pass);
        h.update(salt);
        let d = Zeroizing::new(h.finalize().to_vec());
        out.extend_from_slice(&d);
        prev = Some(d);
    }
    out.truncate(len);
    out
}

/// Returns the decrypted key as unencrypted PEM text.
pub fn decrypt(content: &str, passphrase: &str) -> Result<Zeroizing<String>, LegacyPemError> {
    if !is_legacy_encrypted(content) {
        return Err(LegacyPemError::NotLegacy);
    }
    let mut lines = content.lines().map(str::trim);
    let begin = lines.find(|l| l.starts_with("-----BEGIN ") && l.ends_with(" PRIVATE KEY-----")).ok_or(LegacyPemError::Malformed)?;
    let label = begin.trim_start_matches("-----BEGIN ").trim_end_matches("-----").to_string();
    let mut dek: Option<String> = None;
    let mut body = String::new();
    for l in lines {
        if l.starts_with("-----END ") {
            break;
        }
        if let Some(v) = l.strip_prefix("DEK-Info:") {
            dek = Some(v.trim().to_string());
        } else if l.contains(':') || l.is_empty() {
            continue; // other headers (Proc-Type) and the blank separator
        } else {
            body.push_str(l);
        }
    }
    let dek = dek.ok_or(LegacyPemError::Malformed)?;
    let (alg, iv_hex) = dek.split_once(',').ok_or(LegacyPemError::Malformed)?;
    let iv = hex::decode(iv_hex.trim()).map_err(|_| LegacyPemError::Malformed)?;
    let ct = B64.decode(body.as_bytes()).map_err(|_| LegacyPemError::Malformed)?;
    if iv.len() < 8 {
        return Err(LegacyPemError::Malformed);
    }
    let alg = alg.trim().to_ascii_uppercase();
    let key_len = match alg.as_str() {
        "AES-128-CBC" => 16,
        "AES-192-CBC" => 24,
        "AES-256-CBC" => 32,
        "DES-EDE3-CBC" => 24,
        other => return Err(LegacyPemError::Unsupported(other.to_string())),
    };
    let key = evp_bytes_to_key(passphrase.as_bytes(), &iv[..8], key_len);
    let der: Zeroizing<Vec<u8>> = Zeroizing::new(
        match alg.as_str() {
            "AES-128-CBC" => cbc::Decryptor::<aes::Aes128>::new_from_slices(&key, &iv)
                .map_err(|_| LegacyPemError::Malformed)?
                .decrypt_padded_vec_mut::<Pkcs7>(&ct),
            "AES-192-CBC" => cbc::Decryptor::<aes::Aes192>::new_from_slices(&key, &iv)
                .map_err(|_| LegacyPemError::Malformed)?
                .decrypt_padded_vec_mut::<Pkcs7>(&ct),
            "AES-256-CBC" => cbc::Decryptor::<aes::Aes256>::new_from_slices(&key, &iv)
                .map_err(|_| LegacyPemError::Malformed)?
                .decrypt_padded_vec_mut::<Pkcs7>(&ct),
            _ => cbc::Decryptor::<des::TdesEde3>::new_from_slices(&key, &iv)
                .map_err(|_| LegacyPemError::Malformed)?
                .decrypt_padded_vec_mut::<Pkcs7>(&ct),
        }
        .map_err(|_| LegacyPemError::Decrypt)?,
    );
    // A DER private key starts with a SEQUENCE; anything else means a wrong passphrase.
    if der.first() != Some(&0x30) {
        return Err(LegacyPemError::Decrypt);
    }
    let b64 = Zeroizing::new(B64.encode(der.as_slice()));
    let mut pem = Zeroizing::new(String::with_capacity(b64.len() + 128));
    pem.push_str(&format!("-----BEGIN {label}-----\n"));
    for chunk in b64.as_bytes().chunks(64) {
        pem.push_str(std::str::from_utf8(chunk).unwrap_or_default());
        pem.push('\n');
    }
    pem.push_str(&format!("-----END {label}-----\n"));
    Ok(pem)
}

#[cfg(test)]
mod tests {
    use super::*;

    // Known-answer test for EVP_BytesToKey(MD5, 1 iteration): MD5("password" || salt).
    #[test]
    fn evp_bytes_to_key_first_block() {
        let salt = [1u8, 2, 3, 4, 5, 6, 7, 8];
        let mut h = Md5::new();
        h.update(b"password");
        h.update(salt);
        let expected = h.finalize();
        assert_eq!(&evp_bytes_to_key(b"password", &salt, 16)[..], &expected[..]);
        assert_eq!(evp_bytes_to_key(b"password", &salt, 32).len(), 32);
    }

    #[test]
    fn rejects_non_legacy_and_unknown_cipher() {
        assert_eq!(decrypt("-----BEGIN OPENSSH PRIVATE KEY-----", "x").unwrap_err(), LegacyPemError::NotLegacy);
        let k = "-----BEGIN RSA PRIVATE KEY-----\nProc-Type: 4,ENCRYPTED\nDEK-Info: CAMELLIA-256-CBC,00112233445566778899AABBCCDDEEFF\n\nAAAA\n-----END RSA PRIVATE KEY-----\n";
        assert!(matches!(decrypt(k, "x"), Err(LegacyPemError::Unsupported(_))));
    }

    /// Round trip with real files produced by `openssl genrsa -aes256 / -des3 -traditional`
    /// and `openssl ec -aes256` (generated by scripts/test-ssh-integration.sh). Ignored unless
    /// SSHC_PEM_DIR is set.
    #[test]
    #[ignore]
    fn openssl_generated_keys() {
        let Ok(dir) = std::env::var("SSHC_PEM_DIR") else { return };
        for name in ["rsa_pem_aes256", "rsa_pem_des3", "ec_pem_aes256", "rsa_pem_aes128"] {
            let p = format!("{dir}/{name}");
            let Ok(c) = std::fs::read_to_string(&p) else { continue };
            assert_eq!(decrypt(&c, "wrong one").unwrap_err(), LegacyPemError::Decrypt, "{name}");
            let pem = decrypt(&c, "key-pass-123").unwrap_or_else(|e| panic!("{name}: {e:?}"));
            russh::keys::decode_secret_key(&pem, None).unwrap_or_else(|e| panic!("{name}: {e:?}"));
        }
    }
}
