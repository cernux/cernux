# Technical decisions

Decisions taken while implementing `SSH_CLIENT_SPEC.md` v0.1, with deviations from the
spec's *proposals*. Product requirements marked **mandatory** in the spec were not changed.

| # | Topic | Decision | Status |
|---|---|---|---|
| D01 | Desktop stack | **Tauri 2.12** + Rust backend + React 19/TypeScript + xterm.js 6 (spec §9 proposal kept). | Adopted |
| D02 | SSH implementation | **`russh` 0.65** (pure Rust, Apache-2.0, `ring` backend) instead of spawning system OpenSSH. | Adopted |
| D03 | Local storage | **Single AEAD-encrypted JSON vault file** instead of SQLCipher. | Adopted (deviation) |
| D04 | KDF / AEAD | Argon2id (m=64 MiB, t=3, p=4) → KEK; random DEK wrapped with XChaCha20-Poly1305; HKDF-SHA256 per-purpose key. | Adopted |
| D05 | KeePassXC | keepassxc-browser protocol over KeePassXC's local socket / named pipe, own identity, explicit pairing. | Adopted, mock-tested |
| D06 | KeePass 2 | Same protocol via the **KeePassNatMsg** plugin endpoint (`kpxc_server`). KeePassRPC not implemented. | Experimental |
| D07 | Bitwarden/Vaultwarden | Official `bw` CLI, isolated **ephemeral** `BITWARDENCLI_APPDATA_DIR` per instance, wiped on lock/exit/startup. | Adopted, mock-tested |
| D08 | Sudo | Random one-time `sudo -p` prompt marker, password sent at most once, success confirmed by a printf marker. | Adopted, integration-tested |
| D09 | Host keys | App-owned known-hosts in the vault, scoped per **context** + host + port; TOFU with explicit confirmation; changes block. | Adopted |
| D10 | Sessions during lock | Keep SSH sessions in the backend without any view/interaction (spec proposal); opt-in "disconnect on lock". | Adopted |
| D11 | Single instance | `tauri-plugin-single-instance` to avoid two processes writing the vault. | Adopted |
| D12 | Licence | Apache-2.0 (spec proposal). All direct dependencies are MIT/Apache-2.0 compatible (see below). | Adopted |
| D13 | UI language | English UI through a small `t()` layer (`src/i18n.ts`) ready for translation. | Adopted |
| D15 | `freezePrototype` | Disabled: freezing `Object.prototype` breaks xterm.js 6 (it assigns `obj.toString`, which throws on a frozen prototype). Mitigated by strict CSP (`script-src 'self'`), no remote content and backend-side authorization of every command. | Adopted |
| D16 | Encrypted key passphrases | Legacy OpenSSL PEM (`DEK-Info` AES-128/192/256-CBC, DES-EDE3-CBC) is decrypted with RustCrypto `aes`/`des`/`cbc`/`md-5` (EVP_BytesToKey-MD5, as OpenSSL), because russh only handles AES-128-CBC. Before asking, passwords of password-manager entries for the host (remembered ref → host associations → search of allowed managers, max 8) are tried **locally** as the passphrase; each secret is wiped after the attempt; only a reference to the working entry is stored. | Adopted |
| D17 | Versioning | Every build bumps the patch version (`scripts/bump-version.sh`, called by `scripts/build-in-docker.sh`); "Unreleased" CHANGELOG section is dated automatically. | Adopted |
| D18 | Third-party master passwords | **Deviation from spec §1/§5.2/§7.2 by explicit decision of the product owner (2026-11-27)**: optional, per Bitwarden/Vaultwarden instance, **off by default**, "Remember the master password". When enabled, the password is stored after a successful unlock inside the encrypted app vault (`provider_secrets`) and used to unlock on demand (never at startup); a rejected password is forgotten; unticking deletes it. Risk accepted by the owner: someone who obtains a copy of the app data file **and** the app master password can recover the Bitwarden master password and, with the stored API key, sign in to the account elsewhere. (Using the unlocked app does not reveal it: the UI never displays secrets; malware reading process memory while unlocked could, as it could when the password is typed.) Default behaviour remains spec-compliant. KeePass master passwords are still never handled. | Adopted (owner decision) |
| D19 | Bitvise `.tlp` | Undocumented binary format: only printable ASCII/UTF-16LE strings are scanned for IPs; marked experimental until validated with a real sample. | Experimental |
| D20 | Legacy PKCS#8 keys | pkcs5 features `sha1-insecure` and `3des` enabled to **read** existing keys encrypted with PBES2 + PBKDF2-HMAC-SHA1 / DES-EDE3-CBC (a common legacy format accepted by ssh-keygen). The app never creates keys. PKCS#12-PBE/PBES1 not implemented (no maintained implementation; no custom crypto). | Adopted |
| D21 | OpenSSH `3des-cbc` keys | ssh-cipher feature `tdes` enabled to **read** existing OpenSSH keys encrypted with 3des-cbc (found on a real user key). Decryption only. | Adopted |
| D22 | SFTP + password on request | Added at the owner's request (spec lists SFTP as out of the initial scope, not excluded permanently). Small scope; details in the D22 section below. | Adopted (owner decision) |
| D23 | Encrypted backup | Spec §7.3 ("exportação/backup encriptado e restaurável pode ser adicionada posteriormente"), requested by the owner. Separate backup password, same primitives as the vault, master password required for export and restore, credentials of password managers optional (off by default), restore = replace all (no merge). Format in docs/VAULT_FORMAT.md. | Adopted |
| D24 | GUI tests | tauri-driver + WebKitWebDriver with a dependency-free W3C client (tests/e2e/run.mjs) instead of WebdriverIO: fewer dev dependencies (supply chain), same protocol. Linux only (no WebDriver for WKWebView on macOS). | Adopted |
| D25 | Close to tray | Owner request: the main window's X hides it; the app, its sessions and terminal/SFTP windows keep running with a tray / menu-bar icon (right click: Open SSH Client, Lock now, Quit; left click on Windows/macOS opens the window; launching the app again also opens it). Quit closes all sessions. If no tray can be created, X quits as before (never an invisible app without a way back). Inactivity auto-lock keeps working while hidden. Closing a tab or terminal window disconnects without confirmation (owner request). | Adopted (owner decision) |
| D14 | Identifier | `io.github.sshclient.desktop` — provisional, must change with the final product name. | Provisional |

## D02 — Why russh instead of system OpenSSH

The spec allows "OpenSSH do sistema ou biblioteca SSH mantida e auditável, após prova de conceito".
OpenSSH does not accept passwords by argument; feeding it securely needs `SSH_ASKPASS` helpers,
a PTY wrapper per platform (ConPTY on Windows) and parsing of `ssh` prompts — all of which are
the risky parts the spec warns about. `russh` gives us, in-process and identically on Windows,
Linux and macOS: password, public key (encrypted OpenSSH/PEM/PPK keys), agent (Unix socket,
Windows OpenSSH pipe, Pageant), keyboard-interactive, PTY, resize and a host-key callback that
runs **before** any credential is sent.

Proof of concept: `src-tauri/src/ssh/it_tests.rs` runs against a disposable OpenSSH 9.2 server
(Debian bookworm container): password auth, encrypted ed25519 key, host key accept/reject/change,
sudo with password, wrong sudo password, NOPASSWD. All pass on Linux. Windows/macOS have not been
run against a real server yet (see `docs/SUPPORT_MATRIX.md`).

`ring` was chosen over `aws-lc-rs` because it cross-compiles to Windows MSVC with `cargo-xwin`
without CMake/NASM.

## D03 — Why not SQLCipher

SQLCipher would add a C dependency with platform-specific builds (OpenSSL/CommonCrypto/BCrypt)
and its own licensing notices, for a data set that is small (hosts, references, settings).
The spec explicitly allows an "armazenamento AEAD autenticado com transações atómicas e schema
versionado". Implementation (`src-tauri/src/vault.rs`):

* the whole state is serialized and sealed with a fresh random 192-bit nonce on every save;
* write = temp file (0600) → fsync → atomic rename → fsync(dir): no WAL/journal in clear text;
* `schema_version` with forward-version refusal and a place for tested migrations;
* any tampering (header, KDF params, ciphertext) fails closed; KDF parameters read from disk are
  bounded (no downgrade below the OWASP floor, no memory-exhaustion values).

Trade-off: the full state is rewritten at every change. Acceptable up to tens of thousands of
hosts; revisit if profiling shows otherwise.

## D04 — Cryptography details

See `docs/VAULT_FORMAT.md`. Libraries: RustCrypto `argon2` 0.5, `chacha20poly1305` 0.10,
`hkdf` 0.12, `sha2` 0.10, `zeroize` 1.8. No primitive is implemented in this project.

## D05/D06 — KeePass

Sources reviewed (KeePassXC `develop` branch): `keepassxc-protocol.md`, `BrowserShared.cpp`,
`BrowserHost.cpp`, `BrowserAction.cpp`, `BrowserMessageBuilder.cpp`, `NativeMessagingProxy.cpp`;
KeePassNatMsg: `KeePassNatMsgExt.cs`, `Protocol/Actions.cs`, `Protocol/Listener/*`.

* The client generates its own session key pair and its own identification key; the user
  approves and names the association **inside KeePassXC**. We do not impersonate a browser
  extension and never touch KeePassXC's browser settings.
* We never call `lock-database`, never receive the KeePass master password and never open KDBX.
* Responses are verified: nonce = request nonce + 1 (little-endian, like `sodium_increment`),
  and inner nonce must match.
* Unix sockets owned by another user are refused.
* KeePassXC reports "no logins" both when nothing matches and when the user denies access, so a
  missing entry is **never** marked stale (it becomes `not_matching` and the user decides).
* KeePassRPC (Kee) was evaluated and not implemented: SRP + WebSocket with a browser-origin
  allow-list; adding it would mean emulating a browser origin, which the spec forbids without
  consent.
* Windows named-pipe names for KeePassXC are derived from the Qt `QLocalServer` name; the exact
  mapping is **not yet verified on Windows**, so three candidates are tried and an override field
  is available.

## D07 — Bitwarden CLI isolation

Documented flags/env used: `bw config server`, `bw login --apikey` with `BW_CLIENTID`/`BW_CLIENTSECRET`,
`bw unlock --passwordenv <VAR> --raw`, `BW_SESSION` (env, never `--session` argv), `bw sync`,
`bw list items --search`, `bw get item`, `bw lock`, `bw logout`, `BITWARDENCLI_APPDATA_DIR`,
`--nointeraction`. Child processes get a cleared environment plus an allow-list (PATH, HOME,
proxies, `NODE_EXTRA_CA_CERTS`...), no shell, stdin closed, `kill_on_drop`.

The CLI writes its own `data.json` (server config, tokens, encrypted vault cache) inside the
isolated dir. Because the spec forbids claiming "no tokens on disk" without validation, that
directory is treated as **sensitive and ephemeral**: created with 0700, `bw lock` + `bw logout`
+ recursive delete on app lock, exit, and at next start after a crash. Residual risk documented
in `docs/LIMITATIONS.md`.

## D08 — Sudo

See the module documentation in `src-tauri/src/ssh/sudo.rs`. The command line is visible in the
terminal (transparent to the user); the secret never is. Rejected passwords are not retried.

## D22 — SFTP and password on request (owner request, scope change)

The spec lists SFTP as out of the MVP scope (§11, "not a permanent exclusion"). The owner asked
for it explicitly (2026-11-27), together with typing a password into a `sudo`/`su` prompt on
request. Both were added with a deliberately small scope:

* **SFTP**: its own window (local left, server right), drag between panes, drop files from the
  system to upload, remote new folder / rename / delete (with confirmation), overwrite only after
  confirmation, progress. It uses the same connection flow (host key verification, remembered
  entry, search, choice) with purpose `sftp`, or a new channel on an open terminal session (no
  new authentication). The local side is only listed; it is written to only by downloads into the
  folder the user shows. Remote names are validated (no `/`, `\`, `..`, NUL, drive letters) so a
  malicious server cannot write outside the destination; remote symbolic links are never
  followed on download; local linked folders are not followed on upload (no cycles). SFTP
  windows can only call SFTP commands for their own session (checked in the backend) and are
  closed on lock. Not included: resume, permissions/chmod editing, queues, remote-to-remote,
  editing files in place, sync.
* **Ctrl+Shift+P** in a terminal: shows the entries for the host (the login entry first, then
  entries found in the managers allowed for the host) and types the chosen entry's password
  followed by Enter. Explicit user action only, never automatic. The backend refuses unless the
  last terminal line looks like a password prompt (ends with `:` and mentions password /
  passphrase / senha / palavra-passe / contraseña / mot de passe / passwort / kennwort), checked
  before and again after the manager answers, so a mis-pressed shortcut never types a password
  into the shell. Managers not allowed for the host's context are refused.

## Dependency licences (direct)

| Component | Licence |
|---|---|
| tauri, tauri plugins, @tauri-apps/* | Apache-2.0 OR MIT |
| russh, ssh-key | Apache-2.0 |
| RustCrypto (argon2, chacha20poly1305, hkdf, sha2, crypto_box) | Apache-2.0 OR MIT |
| tokio, serde, uuid, base64, rand, hex, thiserror, async-trait | MIT OR Apache-2.0 |
| React, xterm.js | MIT |
| Vite, Vitest, TypeScript | MIT / Apache-2.0 |

KeePassXC (GPL), KeePassNatMsg (GPL-3.0) and Bitwarden CLI (GPL-3.0) are **external programs**
communicated with over documented local protocols/process boundaries; no code was copied.
A full transitive licence/SBOM report is produced in CI (see `.github/workflows/ci.yml`).
