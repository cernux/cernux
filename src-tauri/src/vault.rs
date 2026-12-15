//! Encrypted local vault (spec §7).
//!
//! File format (JSON, version 1) — see docs/VAULT_FORMAT.md:
//!   * Argon2id(master password, salt, m/t/p) -> KEK (256 bit)
//!   * random DEK (256 bit) wrapped with XChaCha20-Poly1305(KEK), AAD = header fields
//!   * state key = HKDF-SHA256(DEK, salt = vault_id, info = "ssh-client/state/v1")
//!   * state JSON sealed with XChaCha20-Poly1305(state key), fresh random 192-bit nonce per save,
//!     AAD = format/version/vault_id
//!
//! The master password is never stored. Successful AEAD decryption of the DEK is the
//! password check. Any tampering with header, parameters or ciphertext fails closed.

use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};

use argon2::{Algorithm, Argon2, Params, Version};
use base64::engine::general_purpose::STANDARD as B64;
use base64::Engine;
use chacha20poly1305::aead::{Aead, KeyInit, Payload};
use chacha20poly1305::{XChaCha20Poly1305, XNonce};
use hkdf::Hkdf;
use serde::{Deserialize, Serialize};
use sha2::Sha256;
use zeroize::Zeroizing;

use crate::error::{AppError, AppResult};
use crate::model::State;

/// Format tags and HKDF labels keep the project's former name ("SSH Client"): they are part of the
/// file format; changing them would make existing vaults and backups unreadable (D35).
pub const FORMAT: &str = "ssh-client-vault";
pub const VERSION: u32 = 1;
pub const VAULT_FILE: &str = "vault.json";

/// Minimum accepted master password length (characters, not bytes).
pub const MIN_PASSWORD_CHARS: usize = 12;
/// Upper bound only to avoid absurd inputs; never truncated silently.
pub const MAX_PASSWORD_BYTES: usize = 4096;

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
pub struct KdfParams {
    pub m_kib: u32,
    pub t: u32,
    pub p: u32,
}

/// Spec §7.1 proposal: 64 MiB, 3 iterations, parallelism 4 (above OWASP minimum profiles).
pub const KDF_DEFAULT: KdfParams = KdfParams { m_kib: 64 * 1024, t: 3, p: 4 };

impl KdfParams {
    /// Bounds for parameters read from disk: refuse downgrades below the OWASP
    /// Argon2id floor (19 MiB, t=2, p=1) and refuse values that would exhaust memory/CPU.
    pub fn validate(&self) -> AppResult<()> {
        let ok = (19 * 1024..=1024 * 1024).contains(&self.m_kib)
            && (1..=10).contains(&self.t)
            && (1..=16).contains(&self.p)
            && self.m_kib >= 8 * self.p
            // OWASP: m=19MiB requires t>=2; t=1 requires m>=46MiB.
            && (self.t >= 2 || self.m_kib >= 46 * 1024);
        if ok {
            Ok(())
        } else {
            Err(AppError::Integrity)
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct VaultFile {
    pub format: String,
    pub version: u32,
    pub vault_id: String,
    pub kdf: String,
    pub kdf_params: KdfParams,
    pub salt: String,
    pub aead: String,
    pub dek_nonce: String,
    pub dek_ciphertext: String,
    pub state_nonce: String,
    pub state_ciphertext: String,
}

/// In-memory unlocked vault. DEK and derived key are zeroized on drop.
pub struct Unlocked {
    pub path: PathBuf,
    header: VaultFile,
    dek: Zeroizing<[u8; 32]>,
    state_key: Zeroizing<[u8; 32]>,
    pub state: State,
}

/// Counts what would be written.
struct Measure(usize);

impl std::io::Write for Measure {
    fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
        self.0 += b.len();
        Ok(b.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

/// Serialize into a wiped-on-drop buffer of exactly the right size: measured first, so it never
/// grows (growing frees the earlier, unwiped, copies of what it held).
pub fn to_json_zeroizing<T: Serialize>(v: &T) -> AppResult<Zeroizing<Vec<u8>>> {
    let err = |e: serde_json::Error| AppError::Other(e.to_string());
    let mut size = Measure(0);
    serde_json::to_writer(&mut size, v).map_err(err)?;
    let mut buf = Zeroizing::new(Vec::with_capacity(size.0));
    serde_json::to_writer(&mut *buf, v).map_err(err)?;
    debug_assert_eq!(buf.len(), size.0);
    Ok(buf)
}

impl std::fmt::Debug for Unlocked {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Unlocked(***)")
    }
}

pub fn rand_bytes<const N: usize>() -> [u8; N] {
    let mut b = [0u8; N];
    // The OS generator failing is unrecoverable (no safe key or nonce can be made).
    getrandom::fill(&mut b).expect("OS random number generator unavailable");
    b
}

fn b64d(s: &str) -> AppResult<Vec<u8>> {
    B64.decode(s).map_err(|_| AppError::Integrity)
}

pub fn check_new_password(pw: &str) -> AppResult<()> {
    if pw.chars().count() < MIN_PASSWORD_CHARS {
        return Err(AppError::invalid(format!(
            "The master password must have at least {MIN_PASSWORD_CHARS} characters."
        )));
    }
    if pw.len() > MAX_PASSWORD_BYTES {
        return Err(AppError::invalid("The master password is too long."));
    }
    Ok(())
}

fn derive_kek(password: &[u8], salt: &[u8], p: KdfParams) -> AppResult<Zeroizing<[u8; 32]>> {
    p.validate()?;
    let params = Params::new(p.m_kib, p.t, p.p, Some(32)).map_err(|_| AppError::Integrity)?;
    let argon = Argon2::new(Algorithm::Argon2id, Version::V0x13, params);
    let mut out = Zeroizing::new([0u8; 32]);
    argon
        .hash_password_into(password, salt, out.as_mut())
        .map_err(|_| AppError::Integrity)?;
    Ok(out)
}

fn header_aad(h: &VaultFile) -> Vec<u8> {
    format!(
        "{}|{}|{}|{}|{}|{}|{}|{}|{}",
        h.format, h.version, h.vault_id, h.kdf, h.kdf_params.m_kib, h.kdf_params.t, h.kdf_params.p, h.salt, h.aead
    )
    .into_bytes()
}

fn state_aad(h: &VaultFile) -> Vec<u8> {
    format!("{}|{}|{}|state", h.format, h.version, h.vault_id).into_bytes()
}

fn derive_state_key(dek: &[u8; 32], vault_id: &str) -> Zeroizing<[u8; 32]> {
    let hk = Hkdf::<Sha256>::new(Some(vault_id.as_bytes()), dek);
    let mut out = Zeroizing::new([0u8; 32]);
    hk.expand(b"ssh-client/state/v1", out.as_mut())
        .expect("32 bytes is a valid HKDF-SHA256 output length");
    out
}

fn seal(key: &[u8; 32], plaintext: &[u8], aad: &[u8]) -> AppResult<([u8; 24], Vec<u8>)> {
    let cipher = XChaCha20Poly1305::new(key.into());
    let nonce = rand_bytes::<24>();
    let ct = cipher
        .encrypt(&XNonce::from(nonce), Payload { msg: plaintext, aad })
        .map_err(|_| AppError::Other("encryption failed".into()))?;
    Ok((nonce, ct))
}

fn open(key: &[u8; 32], nonce: &[u8], ct: &[u8], aad: &[u8]) -> Option<Zeroizing<Vec<u8>>> {
    let nonce = XNonce::try_from(nonce).ok()?; // exactly 24 bytes
    let cipher = XChaCha20Poly1305::new(key.into());
    cipher
        .decrypt(&nonce, Payload { msg: ct, aad })
        .ok()
        .map(Zeroizing::new)
}

pub fn vault_path(dir: &Path) -> PathBuf {
    dir.join(VAULT_FILE)
}

pub fn exists(dir: &Path) -> bool {
    vault_path(dir).is_file()
}

/// Create the data directory with restrictive permissions.
pub fn ensure_private_dir(dir: &Path) -> AppResult<()> {
    fs::create_dir_all(dir)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(dir, fs::Permissions::from_mode(0o700))?;
    }
    Ok(())
}

/// Temporary files of writes that were cut short (power loss, killed process): `atomic_write`
/// leaves them in the data folder, and the vault's are whole encrypted copies. Called at start,
/// before anything writes, and when the data is erased.
pub fn remove_leftovers(dir: &Path) {
    let Ok(rd) = fs::read_dir(dir) else { return };
    for e in rd.flatten() {
        let name = e.file_name();
        let Some(n) = name.to_str() else { continue };
        let temp = n.starts_with('.') && n.rsplit_once(".tmp-").is_some_and(|(_, r)| r.len() == 12 && r.bytes().all(|b| b.is_ascii_hexdigit()));
        if (temp || n == format!(".{VAULT_FILE}.deleted")) && e.file_type().is_ok_and(|t| t.is_file()) {
            let _ = fs::remove_file(e.path());
        }
    }
}

/// Atomic write: temp file (0600) + fsync + rename + fsync(dir).
pub fn atomic_write(path: &Path, data: &[u8]) -> AppResult<()> {
    let dir = path.parent().ok_or_else(|| AppError::Io("invalid path".into()))?;
    let tmp = dir.join(format!(
        ".{}.tmp-{}",
        path.file_name().and_then(|n| n.to_str()).unwrap_or("vault"),
        hex::encode(rand_bytes::<6>())
    ));
    {
        let mut opts = fs::OpenOptions::new();
        opts.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            opts.mode(0o600);
        }
        let mut f = opts.open(&tmp)?;
        let res = f.write_all(data).and_then(|_| f.sync_all());
        if let Err(e) = res {
            let _ = fs::remove_file(&tmp);
            return Err(e.into());
        }
    }
    if let Err(e) = fs::rename(&tmp, path) {
        let _ = fs::remove_file(&tmp);
        return Err(e.into());
    }
    #[cfg(unix)]
    {
        if let Ok(d) = fs::File::open(dir) {
            let _ = d.sync_all();
        }
    }
    Ok(())
}

impl Unlocked {
    /// First run: create a new vault protected by `password` (spec §2.1, A01).
    pub fn create(dir: &Path, password: &str) -> AppResult<Unlocked> {
        Self::create_with_params(dir, password, KDF_DEFAULT)
    }

    pub fn create_with_params(dir: &Path, password: &str, params: KdfParams) -> AppResult<Unlocked> {
        check_new_password(password)?;
        ensure_private_dir(dir)?;
        let path = vault_path(dir);
        if path.exists() {
            return Err(AppError::AlreadyExists);
        }
        let dek = Zeroizing::new(rand_bytes::<32>());
        let header = Self::wrap_header(password, &dek, params, uuid::Uuid::new_v4().to_string())?;
        let state_key = derive_state_key(&dek, &header.vault_id);
        let mut u = Unlocked { path, header, dek, state_key, state: State::new_default() };
        u.save()?;
        Ok(u)
    }

    fn wrap_header(password: &str, dek: &[u8; 32], params: KdfParams, vault_id: String) -> AppResult<VaultFile> {
        let salt = rand_bytes::<16>();
        let mut h = VaultFile {
            format: FORMAT.into(),
            version: VERSION,
            vault_id,
            kdf: "argon2id-v19".into(),
            kdf_params: params,
            salt: B64.encode(salt),
            aead: "xchacha20poly1305".into(),
            dek_nonce: String::new(),
            dek_ciphertext: String::new(),
            state_nonce: String::new(),
            state_ciphertext: String::new(),
        };
        let kek = derive_kek(password.as_bytes(), &salt, params)?;
        let (nonce, ct) = seal(&kek, dek, &header_aad(&h))?;
        h.dek_nonce = B64.encode(nonce);
        h.dek_ciphertext = B64.encode(ct);
        Ok(h)
    }

    fn read_header(path: &Path) -> AppResult<VaultFile> {
        let raw = fs::read(path).map_err(|e| {
            if e.kind() == std::io::ErrorKind::NotFound {
                AppError::NotInitialised
            } else {
                AppError::from(e)
            }
        })?;
        let h: VaultFile = serde_json::from_slice(&raw).map_err(|_| AppError::Integrity)?;
        if h.format != FORMAT || h.version != VERSION || h.kdf != "argon2id-v19" || h.aead != "xchacha20poly1305" {
            return Err(AppError::Integrity);
        }
        h.kdf_params.validate()?;
        Ok(h)
    }

    fn unwrap_dek(h: &VaultFile, password: &str) -> AppResult<Zeroizing<[u8; 32]>> {
        let salt = b64d(&h.salt)?;
        if salt.len() < 16 {
            return Err(AppError::Integrity);
        }
        let kek = derive_kek(password.as_bytes(), &salt, h.kdf_params)?;
        let pt = open(&kek, &b64d(&h.dek_nonce)?, &b64d(&h.dek_ciphertext)?, &header_aad(h))
            // AEAD failure: wrong password OR tampered header. Indistinguishable by design.
            .ok_or(AppError::BadPassword)?;
        if pt.len() != 32 {
            return Err(AppError::Integrity);
        }
        let mut dek = Zeroizing::new([0u8; 32]);
        dek.copy_from_slice(&pt);
        Ok(dek)
    }

    /// Unlock an existing vault (spec §2.2, A02/A03).
    pub fn unlock(dir: &Path, password: &str) -> AppResult<Unlocked> {
        if password.len() > MAX_PASSWORD_BYTES {
            return Err(AppError::BadPassword);
        }
        let path = vault_path(dir);
        let header = Self::read_header(&path)?;
        let dek = Self::unwrap_dek(&header, password)?;
        let state_key = derive_state_key(&dek, &header.vault_id);
        let pt = open(
            &state_key,
            &b64d(&header.state_nonce)?,
            &b64d(&header.state_ciphertext)?,
            &state_aad(&header),
        )
        .ok_or(AppError::Integrity)?;
        let state = State::from_json(&pt)?;
        Ok(Unlocked { path, header, dek, state_key, state })
    }

    /// Persist the current state (fresh nonce on every save; never reused).
    pub fn save(&mut self) -> AppResult<()> {
        let pt = to_json_zeroizing(&self.state)?;
        let (nonce, ct) = seal(&self.state_key, &pt, &state_aad(&self.header))?;
        self.header.state_nonce = B64.encode(nonce);
        self.header.state_ciphertext = B64.encode(ct);
        let bytes = serde_json::to_vec_pretty(&self.header).map_err(|e| AppError::Other(e.to_string()))?;
        atomic_write(&self.path, &bytes)
    }

    /// Change the master password (spec §7.3, A04): verify current, new salt + KEK, and a NEW
    /// data key (so someone who knew the old password and kept an old copy of the file cannot
    /// decrypt future versions); the state is re-encrypted; atomic write.
    pub fn change_password(&mut self, current: &str, new: &str) -> AppResult<()> {
        check_new_password(new)?;
        let on_disk = Self::read_header(&self.path)?;
        let dek = Self::unwrap_dek(&on_disk, current)?;
        if dek.as_ref() != self.dek.as_ref() {
            return Err(AppError::Integrity);
        }
        let dek = Zeroizing::new(rand_bytes::<32>());
        let h = Self::wrap_header(new, &dek, KDF_DEFAULT, self.header.vault_id.clone())?;
        let old = (std::mem::replace(&mut self.header, h), std::mem::replace(&mut self.dek, dek));
        let old_key = std::mem::replace(&mut self.state_key, derive_state_key(&self.dek, &self.header.vault_id));
        // Re-seal the state under the new key and header; on failure keep the previous keys
        // (the file on disk is unchanged: atomic write).
        if let Err(e) = self.save() {
            self.header = old.0;
            self.dek = old.1;
            self.state_key = old_key;
            return Err(e);
        }
        Ok(())
    }
}

// ------------------------------------------------------------------ encrypted backup (spec §7.3)

pub const BACKUP_FORMAT: &str = "ssh-client-backup";
pub const BACKUP_VERSION: u32 = 1;

/// Backup file: the app state encrypted with a backup password (Argon2id + XChaCha20-Poly1305,
/// same primitives as the vault). Everything in the header is authenticated (AAD).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BackupFile {
    pub format: String,
    pub version: u32,
    pub created_at: u64,
    pub includes_secrets: bool,
    pub kdf: String,
    pub kdf_params: KdfParams,
    pub salt: String,
    pub aead: String,
    pub nonce: String,
    pub ciphertext: String,
}

fn backup_aad(b: &BackupFile) -> Vec<u8> {
    format!(
        "{}|{}|{}|{}|{}|{}|{}|{}|{}|{}",
        b.format, b.version, b.created_at, b.includes_secrets, b.kdf, b.kdf_params.m_kib, b.kdf_params.t, b.kdf_params.p, b.salt, b.aead
    )
    .into_bytes()
}

/// Encrypt a copy of the state. Without `include_secrets`, password-manager credentials
/// (Bitwarden API key / remembered master password, KeePassXC pairing keys), saved SSH
/// passwords, source API tokens and AI assistant keys are left out.
pub fn export_backup(state: &State, password: &str, include_secrets: bool, params: KdfParams) -> AppResult<Vec<u8>> {
    check_new_password(password)?;
    let mut copy = state.clone();
    if !include_secrets {
        copy.provider_secrets.clear();
        copy.profile_secrets.clear();
        copy.source_secrets.clear();
        copy.ai_secrets.clear();
    }
    let pt = to_json_zeroizing(&copy)?;
    drop(copy);
    let salt = rand_bytes::<16>();
    let mut b = BackupFile {
        format: BACKUP_FORMAT.into(),
        version: BACKUP_VERSION,
        created_at: crate::model::now_secs(),
        includes_secrets: include_secrets,
        kdf: "argon2id-v19".into(),
        kdf_params: params,
        salt: B64.encode(salt),
        aead: "xchacha20poly1305".into(),
        nonce: String::new(),
        ciphertext: String::new(),
    };
    let kek = derive_kek(password.as_bytes(), &salt, params)?;
    let (nonce, ct) = seal(&kek, &pt, &backup_aad(&b))?;
    b.nonce = B64.encode(nonce);
    b.ciphertext = B64.encode(ct);
    serde_json::to_vec_pretty(&b).map_err(|e| AppError::Other(e.to_string()))
}

/// Decrypt a backup file (wrong password and tampering are indistinguishable).
pub fn read_backup(bytes: &[u8], password: &str) -> AppResult<(BackupFile, State)> {
    let b: BackupFile = serde_json::from_slice(bytes).map_err(|_| AppError::invalid("This is not a Cernux backup file."))?;
    if b.format != BACKUP_FORMAT || b.kdf != "argon2id-v19" || b.aead != "xchacha20poly1305" {
        return Err(AppError::invalid("This is not a Cernux backup file."));
    }
    if b.version > BACKUP_VERSION {
        return Err(AppError::invalid("This backup was written by a newer version of Cernux."));
    }
    if password.len() > MAX_PASSWORD_BYTES {
        return Err(AppError::BadPassword);
    }
    let salt = b64d(&b.salt)?;
    if salt.len() < 16 {
        return Err(AppError::Integrity);
    }
    let kek = derive_kek(password.as_bytes(), &salt, b.kdf_params)?;
    let pt = open(&kek, &b64d(&b.nonce)?, &b64d(&b.ciphertext)?, &backup_aad(&b)).ok_or(AppError::BadPassword)?;
    let state = State::from_json(&pt)?;
    Ok((b, state))
}

impl Unlocked {
    /// Check the master password against the file on disk (re-authentication for sensitive
    /// operations such as export/restore; the app uses `password_check`).
    #[cfg(test)]
    pub fn verify_password(&self, password: &str) -> AppResult<()> {
        self.password_check().verify(password)
    }

    /// What is needed to check the master password later, without holding the vault (Argon2 takes
    /// about a second; other commands must not wait for it).
    pub fn password_check(&self) -> PasswordCheck {
        PasswordCheck { path: self.path.clone(), dek: self.dek.clone() }
    }
}

pub struct PasswordCheck {
    path: PathBuf,
    dek: Zeroizing<[u8; 32]>,
}

impl PasswordCheck {
    pub fn verify(&self, password: &str) -> AppResult<()> {
        if password.len() > MAX_PASSWORD_BYTES {
            return Err(AppError::BadPassword);
        }
        let on_disk = Unlocked::read_header(&self.path)?;
        let dek = Unlocked::unwrap_dek(&on_disk, password)?;
        if dek.as_ref() != self.dek.as_ref() {
            return Err(AppError::Integrity);
        }
        Ok(())
    }
}

/// Destructive local reset (spec §7.3, A32): only removes this application's vault.
pub fn destroy(dir: &Path) -> AppResult<()> {
    remove_leftovers(dir);
    let p = vault_path(dir);
    if !p.exists() {
        return Ok(());
    }
    // Move it out of the way first: if the overwrite below is interrupted, the app sees "no
    // vault" (first run) instead of a zero-filled vault.json that fails every unlock.
    let doomed = dir.join(format!(".{VAULT_FILE}.deleted"));
    fs::rename(&p, &doomed)?;
    // Overwrite the same file in place (best effort; SSDs/journaling/copy-on-write file systems
    // may keep old blocks), then delete it.
    if let Ok(mut f) = fs::OpenOptions::new().write(true).open(&doomed) {
        let len = f.metadata().map(|m| m.len()).unwrap_or(0).min(64 * 1024 * 1024) as usize;
        let _ = f.write_all(&vec![0u8; len]).and_then(|_| f.sync_all());
    }
    fs::remove_file(&doomed)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    // Fast parameters for tests only (still within validate() bounds).
    const FAST: KdfParams = KdfParams { m_kib: 19 * 1024, t: 2, p: 1 };
    const PW: &str = "correct horse battery staple";

    #[test]
    fn leftovers_of_interrupted_writes_are_removed() {
        let d = tempfile::tempdir().unwrap();
        let touch = |n: &str| fs::write(d.path().join(n), b"x").unwrap();
        for n in [".vault.json.tmp-0123456789ab", ".window-state.json.tmp-aabbccddeeff", ".vault.json.deleted", "vault.json", "window-state.json", ".vault.json.tmp-notes", "x.tmp-0123456789ab"] {
            touch(n);
        }
        remove_leftovers(d.path());
        let mut left: Vec<String> = fs::read_dir(d.path()).unwrap().flatten().map(|e| e.file_name().into_string().unwrap()).collect();
        left.sort();
        assert_eq!(left, [".vault.json.tmp-notes", "vault.json", "window-state.json", "x.tmp-0123456789ab"]);
        touch(".vault.json.tmp-0123456789ab");
        destroy(d.path()).unwrap();
        assert!(!d.path().join(".vault.json.tmp-0123456789ab").exists() && !d.path().join("vault.json").exists());
    }

    #[test]
    fn create_unlock_roundtrip_and_no_plaintext_on_disk() {
        let d = tempfile::tempdir().unwrap();
        let mut u = Unlocked::create_with_params(d.path(), PW, FAST).unwrap();
        u.state.settings.auto_lock_minutes = 7;
        u.state.contexts.push(crate::model::Context {
            id: "ctx-secret-marker".into(),
            name: "CLIENT-A-PROD".into(),
            allowed_providers: None,
        });
        u.save().unwrap();
        drop(u);
        let raw = fs::read_to_string(vault_path(d.path())).unwrap();
        assert!(!raw.contains("CLIENT-A-PROD"));
        assert!(!raw.contains(PW));
        let u2 = Unlocked::unlock(d.path(), PW).unwrap();
        assert_eq!(u2.state.settings.auto_lock_minutes, 7);
        assert_eq!(u2.state.contexts.last().unwrap().name, "CLIENT-A-PROD");
    }

    #[test]
    fn wrong_password_fails_generically() {
        let d = tempfile::tempdir().unwrap();
        Unlocked::create_with_params(d.path(), PW, FAST).unwrap();
        let e = Unlocked::unlock(d.path(), "correct horse battery stapl3").unwrap_err();
        assert!(matches!(e, AppError::BadPassword));
        // Data still present (no destruction on failure).
        assert!(exists(d.path()));
    }

    #[test]
    fn tampered_state_fails_closed() {
        let d = tempfile::tempdir().unwrap();
        Unlocked::create_with_params(d.path(), PW, FAST).unwrap();
        let p = vault_path(d.path());
        let mut h: VaultFile = serde_json::from_slice(&fs::read(&p).unwrap()).unwrap();
        let mut ct = B64.decode(&h.state_ciphertext).unwrap();
        ct[0] ^= 1;
        h.state_ciphertext = B64.encode(ct);
        fs::write(&p, serde_json::to_vec(&h).unwrap()).unwrap();
        assert!(matches!(Unlocked::unlock(d.path(), PW).unwrap_err(), AppError::Integrity));
    }

    #[test]
    fn tampered_kdf_params_fail_closed() {
        let d = tempfile::tempdir().unwrap();
        Unlocked::create_with_params(d.path(), PW, FAST).unwrap();
        let p = vault_path(d.path());
        let mut h: VaultFile = serde_json::from_slice(&fs::read(&p).unwrap()).unwrap();
        // Downgrade attempt below the floor.
        h.kdf_params.m_kib = 1024;
        fs::write(&p, serde_json::to_vec(&h).unwrap()).unwrap();
        assert!(matches!(Unlocked::unlock(d.path(), PW).unwrap_err(), AppError::Integrity));
        // In-bounds but different params: AAD mismatch -> generic failure.
        h.kdf_params = KdfParams { m_kib: 20 * 1024, t: 2, p: 1 };
        fs::write(&p, serde_json::to_vec(&h).unwrap()).unwrap();
        assert!(Unlocked::unlock(d.path(), PW).is_err());
    }

    #[test]
    fn backup_roundtrip_secrets_optional_and_tamper_evident() {
        let d = tempfile::tempdir().unwrap();
        let mut u = Unlocked::create_with_params(d.path(), PW, FAST).unwrap();
        u.state.settings.default_port = 2200;
        u.state.provider_secrets.insert(
            "p1".into(),
            crate::model::ProviderSecret::Bitwarden {
                client_id: crate::secret::Sensitive::new("user.x".into()),
                client_secret: crate::secret::Sensitive::new("api-secret-value".into()),
                master_password: None,
            },
        );
        let bpw = "backup passphrase 1";
        assert!(export_backup(&u.state, "short", false, FAST).is_err(), "weak backup password refused");
        let without = export_backup(&u.state, bpw, false, FAST).unwrap();
        let with = export_backup(&u.state, bpw, true, FAST).unwrap();
        for f in [&without, &with] {
            let txt = String::from_utf8_lossy(f);
            assert!(!txt.contains("api-secret-value") && !txt.contains("2200"), "nothing in clear");
        }
        let (meta, st) = read_backup(&without, bpw).unwrap();
        assert!(!meta.includes_secrets && st.provider_secrets.is_empty() && st.settings.default_port == 2200);
        let (meta, st) = read_backup(&with, bpw).unwrap();
        assert!(meta.includes_secrets && st.provider_secrets.len() == 1);
        assert!(matches!(read_backup(&with, "wrong backup password").unwrap_err(), AppError::BadPassword));
        // Flipping the authenticated "includes_secrets" flag breaks decryption.
        let mut b: BackupFile = serde_json::from_slice(&with).unwrap();
        b.includes_secrets = false;
        assert!(read_backup(&serde_json::to_vec(&b).unwrap(), bpw).is_err());
        assert!(read_backup(b"{}", bpw).is_err());
        u.verify_password(PW).unwrap();
        assert!(u.verify_password("not the password").is_err());
    }

    #[test]
    fn change_password_old_no_longer_works() {
        let d = tempfile::tempdir().unwrap();
        let mut u = Unlocked::create_with_params(d.path(), PW, FAST).unwrap();
        assert!(u.change_password("wrong wrong wrong", "new passphrase 123").is_err());
        u.state.settings.default_port = 2299;
        u.save().unwrap();
        let old_dek = *u.dek;
        u.change_password(PW, "new passphrase 123").unwrap();
        assert_ne!(old_dek, *u.dek, "the data key is rotated");
        drop(u);
        assert!(Unlocked::unlock(d.path(), PW).is_err());
        let u = Unlocked::unlock(d.path(), "new passphrase 123").unwrap();
        assert_eq!(u.state.settings.default_port, 2299, "state kept");
    }

    #[test]
    fn short_password_rejected_and_unicode_accepted() {
        let d = tempfile::tempdir().unwrap();
        assert!(Unlocked::create_with_params(d.path(), "short", FAST).is_err());
        Unlocked::create_with_params(d.path(), "naïve café crème ☕ 2026", FAST).unwrap();
        Unlocked::unlock(d.path(), "naïve café crème ☕ 2026").unwrap();
    }

    #[test]
    fn nonces_are_fresh_per_save() {
        let d = tempfile::tempdir().unwrap();
        let mut u = Unlocked::create_with_params(d.path(), PW, FAST).unwrap();
        let n1 = u.header.state_nonce.clone();
        u.save().unwrap();
        assert_ne!(n1, u.header.state_nonce);
    }

    #[test]
    fn destroy_removes_vault() {
        let d = tempfile::tempdir().unwrap();
        Unlocked::create_with_params(d.path(), PW, FAST).unwrap();
        destroy(d.path()).unwrap();
        assert!(!exists(d.path()));
    }

    #[test]
    fn default_params_are_valid() {
        KDF_DEFAULT.validate().unwrap();
    }
}

#[cfg(test)]
mod destroy_tests {
    use super::*;

    #[test]
    fn destroy_removes_the_vault_and_leaves_nothing() {
        let d = tempfile::tempdir().unwrap();
        Unlocked::create_with_params(d.path(), "correct horse battery staple", KdfParams { m_kib: 19 * 1024, t: 2, p: 1 }).unwrap();
        assert!(exists(d.path()));
        destroy(d.path()).unwrap();
        assert!(!exists(d.path()));
        assert_eq!(fs::read_dir(d.path()).unwrap().count(), 0, "temporary or zeroed copies left behind");
    }
}

/// Files written by v0.1.38 (Argon2id/XChaCha20-Poly1305/HKDF through the RustCrypto crates of
/// that time): every later version must still open them byte-for-byte.
#[cfg(test)]
mod format_fixtures {
    use super::*;

    fn fixtures() -> std::path::PathBuf {
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures")
    }

    #[test]
    fn opens_v0_1_38_vault() {
        let d = tempfile::tempdir().unwrap();
        fs::copy(fixtures().join("vault-v1.json"), vault_path(d.path())).unwrap();
        assert!(matches!(Unlocked::unlock(d.path(), "fixture password 12"), Err(AppError::BadPassword)));
        let u = Unlocked::unlock(d.path(), "fixture password 123").unwrap();
        assert_eq!(u.state.contexts.last().unwrap().name, "FIXTURE-CTX");
        assert_eq!(u.state.profile_secrets["prof-fixture"].password, "fixture ssh pw");
        match &u.state.provider_secrets["bw-fixture"] {
            crate::model::ProviderSecret::Bitwarden { client_secret, master_password, .. } => {
                assert_eq!(client_secret.expose(), "fixture-client-secret");
                assert_eq!(master_password.as_ref().unwrap().expose(), "fixture master");
            }
            _ => panic!("wrong secret kind"),
        }
    }

    #[test]
    fn opens_v0_1_38_backup() {
        let bytes = fs::read(fixtures().join("backup-v1.json")).unwrap();
        assert!(read_backup(&bytes, "fixture backup pw 2").is_err());
        let (b, st) = read_backup(&bytes, "fixture backup pw 1").unwrap();
        assert!(b.includes_secrets);
        assert_eq!(st.profile_secrets["prof-fixture"].password, "fixture ssh pw");
    }
}
