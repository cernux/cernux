# Local vault format (version 1)

File: `<app data dir>/vault.json` (Linux: `~/.local/share/io.github.sshclient.desktop/`,
Windows: `%APPDATA%\io.github.sshclient.desktop\`, macOS: `~/Library/Application Support/io.github.sshclient.desktop/`).
Permissions 0600 (file) / 0700 (dir) on Unix.

```json
{
  "format": "ssh-client-vault",
  "version": 1,
  "vault_id": "<uuid v4>",
  "kdf": "argon2id-v19",
  "kdf_params": { "m_kib": 65536, "t": 3, "p": 4 },
  "salt": "<base64, 16 random bytes>",
  "aead": "xchacha20poly1305",
  "dek_nonce": "<base64, 24 bytes>",
  "dek_ciphertext": "<base64, 32-byte DEK + 16-byte tag>",
  "state_nonce": "<base64, 24 bytes, fresh on every save>",
  "state_ciphertext": "<base64, encrypted state JSON + tag>"
}
```

## Derivation

```
KEK       = Argon2id(password_utf8, salt, m_kib, t, p, out=32)
AAD_hdr   = "format|version|vault_id|kdf|m|t|p|salt|aead"
DEK       = XChaCha20-Poly1305-Open(KEK, dek_nonce, dek_ciphertext, AAD_hdr)   # fails => wrong password or tampering
K_state   = HKDF-SHA256(ikm=DEK, salt=vault_id, info="ssh-client/state/v1")
AAD_state = "format|version|vault_id|state"
state     = XChaCha20-Poly1305-Open(K_state, state_nonce, state_ciphertext, AAD_state)
```

* The password is used as raw UTF-8 bytes, never truncated (max 4096 bytes), minimum 12 characters.
* Parameters read from disk must satisfy: 19 MiB ≤ m ≤ 1 GiB, 1 ≤ t ≤ 10, 1 ≤ p ≤ 16,
  m ≥ 8p, and (t ≥ 2 or m ≥ 46 MiB) — the OWASP Argon2id floor. Otherwise the vault is refused.
* Nonces are 192-bit random values (XChaCha), so random generation per save is safe.
* Changing the password: verify current → new salt → new KEK → **new random DEK** (and state
  key) → re-seal state → atomic write (since 0.1.21; before, the same DEK was re-wrapped). Old
  copies of the file (backups) remain openable with the old password, but someone who knew the
  old password cannot decrypt files written after the change.
* No rollback protection: an older copy of the file put back in place opens normally (with the
  password valid for that copy). It needs write access to the user's app data folder.

## State schema (`schema_version` 1)

See `src-tauri/src/model.rs`. Contents: contexts, inventories (names, source file names),
hosts (normalized address, port, optional label/hostname/username, credential **references**,
sudo opt-in), provider instances (non-secret config), provider auth material
(Bitwarden personal API key; KeePass association id + public identification key), manual
profiles (key file *path*, never key content), trusted host keys, settings.

Never stored: app master password, password-manager master passwords (exception: the opt-in
"Remember the master password" for a Bitwarden/Vaultwarden instance, DECISIONS D18), SSH/sudo
passwords, key passphrases, private keys, `BW_SESSION`, terminal output.

## Encrypted backup file (`ssh-client-backup`, version 1)
Settings > Backup. JSON header + ciphertext:
`format, version, created_at, includes_secrets, kdf ("argon2id-v19"), kdf_params, salt (16 B),
aead ("xchacha20poly1305"), nonce (24 B), ciphertext`.
* Key: Argon2id(backup password, salt, 64 MiB / t=3 / p=4) — a separate backup password
  (min. 12 characters). Parameters read from a file are bounded as for the vault.
* Plaintext: the whole state JSON (same schema as the vault state). Password-manager credentials
  (`provider_secrets`) are included only if the user ticks the option.
* AAD: every header field except nonce/ciphertext, so e.g. `includes_secrets` cannot be changed.
* Export and restore both require the current master password again. Restore replaces all data
  (after a preview of the counts and a confirmation); without credentials in the backup, the
  current credentials of password managers with the same id are kept. Files written with mode
  0600; never inside the app data folder.

