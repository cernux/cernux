# Local vault format (version 1)

File: `<app data dir>/vault.json` (Linux: `~/.local/share/io.github.cernux.desktop/`,
Windows: `%APPDATA%\io.github.cernux.desktop\`, macOS: `~/Library/Application Support/io.github.cernux.desktop/`).
Until 0.1.36 the app was called "SSH Client" (`io.github.sshclient.desktop`): on the first start of
Cernux, `vault.json` and `window-state.json` are copied once from that folder, which is left
unchanged (DECISIONS D35). The format tags and key-derivation labels below keep their original
`ssh-client` names: they are part of the file format, and changing them would make existing vaults
and backups unreadable.

Other files in the same folder (not secret): `window-state.json` (window positions, D29) and
`brand.json` (the logo colours of the last theme, so the native icons start in them, D35).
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

See `src-tauri/src/model.rs`. Contents: contexts, inventories (names, synced source files, and
live sources: Zabbix / Proxmox VE address, token id, filter, CA file path, confirmed certificate
fingerprint, last sync results), hosts (normalized address, port, optional
label/hostname/username, credential **references**, "become root" opt-in and method), provider instances (non-secret
config, including the 1Password account/vault and the Passbolt private key file *path*), provider
auth material (Bitwarden personal API key; KeePass association id + public identification key,
and the references of the entries seen in that database),
live source API tokens (`source_secrets`, DECISIONS D38), registered AI assistants (`ai_clients`:
name, kind, on/off) and their keys (`ai_secrets`, DECISIONS D43), each host's and manual
connection's settings per assistant (`ai`: access, access to the user's tab, terminal opened as root), manual
profiles (key file *path*, never key content), trusted host keys, tunnels (`tunnels`: name, server,
destination, local port, start with Cernux; DECISIONS D52), settings, interface state
(recently connected items, collapsed sidebar groups, "separate windows" mode, last and recent SFTP folders
per host). New fields are optional (`serde(default)`), so the schema version is unchanged.

Outside the vault, `window-state.json` (same folder, not encrypted, DECISIONS D29) keeps window
positions and sizes keyed by window kind and opaque host ids; it holds no names, addresses or
paths.

Never stored: app master password, password-manager master passwords (exception: the opt-in
"Remember the master password" for a Bitwarden/Vaultwarden instance, DECISIONS D18), SSH/sudo
passwords (exception: passwords of manual connections the user chose to save in Cernux,
`profile_secrets`, DECISIONS D34), key passphrases, private keys, `BW_SESSION`, terminal output.

## Encrypted backup file (`ssh-client-backup`, version 1)
Settings > Security > Backup. JSON header + ciphertext:
`format, version, created_at, includes_secrets, kdf ("argon2id-v19"), kdf_params, salt (16 B),
aead ("xchacha20poly1305"), nonce (24 B), ciphertext`.
* Key: Argon2id(backup password, salt, 64 MiB / t=3 / p=4) — a separate backup password
  (min. 12 characters). Parameters read from a file are bounded as for the vault.
* Plaintext: the whole state JSON (same schema as the vault state). Credentials
  (`provider_secrets`, saved SSH passwords `profile_secrets`, live source tokens `source_secrets`,
  AI assistant keys `ai_secrets`) are included only if the user ticks the option.
* AAD: every header field except nonce/ciphertext, so e.g. `includes_secrets` cannot be changed.
* Export and restore both require the current master password again. Restore replaces all data
  (after a preview of the counts and a confirmation); without credentials in the backup, the
  current credentials that still belong to the restored configuration are kept (same password
  manager server/program/CA/socket, same SSH account, same live source server/token id/trust). Files written with mode
  0600; never inside the app data folder.

