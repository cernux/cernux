# Threat model (v0.1)

## Assets

| Asset | Where it lives |
|---|---|
| SSH / sudo passwords | Password managers; in SSH Client memory only during a connection |
| Password-manager master passwords | Typed by the user, passed once to the provider (bw) and wiped; never stored |
| Bitwarden personal API key | Encrypted vault; child-process environment during `bw login` |
| `BW_SESSION` | SSH Client memory; child-process environment during `bw` calls |
| KeePass association (id + public id key) | Encrypted vault |
| Inventories, IPs, references, known host keys | Encrypted vault |
| Terminal output | Memory only (scrollback ≤ 2 MiB per session) |
| App master password / DEK | Never stored / memory while unlocked |

## Trust boundaries

1. **User ↔ WebView UI**: the UI is treated as less trusted than the backend.
2. **WebView ↔ Rust backend (IPC)**: strict command allow-list, lock check, window check.
3. **Backend ↔ password managers**: local socket/pipe (KeePass), child process (`bw`).
4. **Backend ↔ SSH server** (network, potentially hostile).
5. **Imported files** (untrusted data).

## Threats and mitigations (STRIDE-style)

| Threat | Mitigation | Residual risk |
|---|---|---|
| Stolen disk / copied app data | Vault encrypted (Argon2id/XChaCha20-Poly1305); no plaintext WAL/temp files; atomic writes | Weak master password → offline brute force (Argon2id cost slows it) |
| Tampering with vault / KDF downgrade | AEAD over header & state; bounded KDF params; fail closed | Deleting the file (DoS) |
| Online guessing at unlock screen | Generic error, progressive delay (1→30 s), Argon2id cost | Local attacker with file copy bypasses the delay |
| MITM on SSH | Host-key TOFU with explicit confirmation; change blocks before auth; per-context pinning | User accepting a wrong fingerprint on first use |
| Malicious server capturing sudo password | Opt-in only; one random prompt marker; sent once; never on generic "Password:" text | A compromised server can still capture it (inherent) |
| Remote output attacking the UI | xterm.js without clipboard/links addons; OSC 8 links ignored; no HTML rendering; CSP `script-src 'self'` | xterm.js parser bugs |
| Imported file abuse (code exec, scanning) | Parsed as data only; no execution; no DNS/ping/port probes; binary formats rejected; size and host limits | Huge files limited by `max_import_mib` |
| Inventory injecting SSH options | Addresses normalized/validated; usernames validated; no shell or argv for SSH (in-process library) | — |
| Fake KeePass socket (other user) | Unix: socket must be owned by the current uid | Windows named-pipe squatting by same-user malware |
| KeePass protocol spoofing/replay | NaCl box with per-session keys; response nonce verified | Same-user malware can talk to KeePassXC too |
| `bw` secrets on command line / logs | Env vars of the child only (`--passwordenv`, `BW_SESSION`, `BW_CLIENT*`); no shell; stdout parsed then wiped | Same-user processes/admins can read a child's environment while it runs |
| Remembered Bitwarden master password (opt-in, D18) | Off by default; only inside the encrypted vault; used on demand; forgotten when rejected; deleted when the option is unticked | Copy of the data file + app master password ⇒ Bitwarden master password recovered ⇒ whole vault and account (with the API key) — accepted by the owner when enabled. Memory-reading malware while unlocked (same as when typed) |
| `bw` data at rest | Isolated dir 0700, `lock`+`logout`+delete on lock/exit/startup | Data present on disk while unlocked; crash leaves it until next start |
| Secrets crossing to the UI | Backend returns metadata only; candidate lists exclude secrets | Prompts typed in the UI transit the WebView once |
| Lock bypass via another window | Every command checks lock + window label; detached windows closed on lock | — |
| Running two instances concurrently | Single-instance plugin | — |
| Supply chain | Lockfiles, pinned versions, CI audit, SBOM, checksums | Upstream compromise |

## Out of scope

Malware/root on the client, physical memory attacks while unlocked, compromised password
managers, compromised SSH servers (beyond host-key pinning), side channels.
