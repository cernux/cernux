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
| D12 | Licence | **GPL-3.0-or-later** since 0.2.0, the first public release (D37). Apache-2.0 (the spec proposal) was never published. All direct dependencies are compatible (see below). | Adopted (owner decision, D37) |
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
| D25 | Close to tray | Owner request: the main window's X hides it; the app, its sessions and terminal/SFTP windows keep running with a tray / menu-bar icon (right click: Open Cernux, Lock now, Quit; left click on Windows/macOS opens the window; launching the app again also opens it). Quit closes all sessions. If no tray can be created, X quits as before (never an invisible app without a way back). Inactivity auto-lock keeps working while hidden. Closing a tab or terminal window disconnects without confirmation (owner request). | Adopted (owner decision) |
| D26 | Clipboard writes by the server (OSC 52) | Spec §5 asks to disable OSC 52 clipboard writes **by default** and A29 forbids writing the clipboard without permission. Programs such as Claude Code (its own mouse selection over SSH), tmux and vim copy only through OSC 52, so copying "did not work" in them. Now: clipboard **reads are never answered**; a write is only considered within 3 s after a click or key press in that terminal while it is visible and the window focused (otherwise silently ignored); by default a bar asks (Copy / Always allow / ignore); "Always allow" is a per-computer preference (Settings > General), off by default; every accepted copy shows a notice; the permission bar shows the text; max ~1 MiB. Control
characters are removed from OSC 52 copies and from every paste into a terminal (0.1.29; xterm.js
passes escape sequences in pasted text through, so `ESC[201~` could end the bracketed paste
early and run the rest). Holding Shift (Option on macOS) while selecting keeps using the terminal's own selection, as in other terminals. | Adopted (owner request, default spec-compliant) |
| D27 | Sidebar group state | Collapsed sidebar groups are stored in the encrypted vault (`collapsed`, ids only) instead of WebView localStorage: written to disk before the command returns (WebView storage is flushed lazily and can be lost when the app quits right after a change), and included in backups. The old per-computer value is migrated once. | Adopted |
| D28 | Separate windows mode and dialog windows | Owner request. **Mode**: stored in the vault (`window_mode`); main window narrowed to the sidebar by the backend (min 220 px; the previous size and maximized state are restored when leaving the mode or locking); tabs are moved to windows by one rule ("in this mode, a tab is always detached"), which covers entering the mode, unlock, new connections and returning sessions; detached windows hide the re-attach handle. **Dialog windows**: functional analysis — panels and forms that are kept open while working (Settings, Import, host and manual-connection editors) became normal windows (one per item, owned by the main window, closed on lock); prompts that belong to an action just started (server key, password, credential choice, failures), confirmations and connection details stay in the window that triggered them, so a security prompt cannot end up hidden behind another window. Dialog windows (`dlg-*`) may call the data commands the main window uses (they show local UI only, no remote content); terminal and SFTP windows stay restricted to their own session. Data changes broadcast `state-changed` (no payload) so every window refreshes. | Adopted (owner request) |
| D29 | Window positions, SFTP folders | **Positions**: `window-state.json` in the app data folder, **not encrypted**, because the main window must open in its place before unlock. Contents: logical position/size/maximized per key (`main:tabs`, `main:windows`, `term:<mode>:<host id>`, `dlg:<kind>`, `sftp:<host id>` …) — opaque ids only, no names or addresses; written atomically at most every 2 s and at exit; ignored when invalid or off-screen; deleted by the local data reset. Implemented in the backend (no window-state plugin: one less dependency, and terminal windows have random labels). **SFTP folders**: in the encrypted vault (`sftp_paths`, per host/manual connection; entries of removed hosts dropped), saved by the SFTP window only for its own session. **SFTP column widths**: per-computer preference (WebView storage, like the theme). | Adopted (owner request) |
| D30 | Terminal fonts | Owner request ("the most used and appealing"). No survey asks developers about fonts (Stack Overflow and JetBrains surveys do not), so measurable data was used (Nov 2026): Google Fonts popularity rank among 1961 families (Roboto Mono 17, JetBrains Mono 43, Inconsolata 67, IBM Plex Mono 69, Source Code Pro 87, Fira Code 264), GitHub stars (Fira Code 82k, Maple Mono 30k, Cascadia Code 28k, Iosevka 23k, Source Code Pro 20k, Hack 17k, JetBrains Mono 13k) and defaults (JetBrains IDEs: JetBrains Mono; Windows Terminal: Cascadia Mono). Chosen: **Cascadia Mono** (default), **JetBrains Mono**, **Fira Code**, **Source Code Pro**, **Maple Mono**, plus the system font. Checked glyph coverage: a terminal needs box drawing/blocks (htop, mc, tmux, Claude Code); the Google Fonts builds of JetBrains Mono, Source Code Pro, Roboto Mono and IBM Plex Mono have none, so Cascadia Mono (complete) always follows in the font stack. Not chosen: Roboto Mono (web design font, no box drawing or arrows), IBM Plex Mono (no box drawing; its npm package runs telemetry on install), Iosevka (~1 MB per weight). Bundled from `@fontsource/*` (exact versions, no install scripts), only woff2, regular + bold, needed subsets: 544 KB. Registered with the FontFace API and loaded before terminals measure their cells. Ligatures are shown (the terminal draws text through the browser engine): Fira Code, JetBrains Mono and Maple Mono turn e.g. `=>` / `!=` into one symbol; Cascadia Mono and Source Code Pro have none (said in Settings). Licences: OFL 1.1, notices in `public/licenses/fonts.txt`. | Adopted (owner request) |
| D31 | Re-attach by the title bar | The OS moves a window dragged by its title bar and Tauri gives no "move ended" event, so on a "moved" event of a detached window while the primary button is down, a watcher polls the mouse position and button (Windows: `GetCursorPos`/`GetAsyncKeyState` via `windows-sys`; Linux X11: GDK pointer state; both already in the dependency tree) until release; released over the main window's tab bar (reported by the main window, ±18 px) = re-attach there. Moves in the first second after creation (the app placing it) are ignored. Not possible on Wayland (no global pointer position) and not implemented on macOS: those keep the re-attach handle. Detached terminal windows may open SFTP for their own session (`sftp_from_session` accepts the owning window). | Adopted (owner request) |
| D32 | SFTP keyboard, recent folders, transfers | Owner design, evaluated before implementing: Shift+↑/↓ keeps its universal meaning (extend the selection), so the recent folders use Ctrl+↑/↓ with an Alt+Tab-like list (only the chosen folder is opened, no server listing per key press); Alt+←/→ dropped (Enter/Backspace). Recent = folders *worked in* (file selected, copy from/to, path typed, change made), max 10 per side per host, vault (`sftp_paths.recent_*`). Transfers: identified by the window, cancel flag checked between chunks/files, the partial file deleted on cancel, at most 2 in parallel on the SFTP session, queue in the window. Filter: text / `*` `?` wildcards / `/regex/` (≤ 200 chars, case-insensitive). Later (0.1.35, owner requests): the local side, until then only listed, can also be changed from the SFTP window — Delete to the Recycle Bin / Trash (`trash` crate, MIT), Shift+Delete permanently (both after a confirmation), rename in place (never replacing an existing item) and new folder; names validated as for downloads; links removed, never followed. Back/forward history per side (mouse buttons 4/5, Alt+arrows dropped by the owner). | Adopted (owner request) |
| D33 | Arranging separate windows | Owner rules: remembered places win and only new windows are arranged, except windows on top of each other (only those are re-placed); "Organize windows" re-tiles all; the list stays on the monitor where it is. Grid per monitor chosen by cost (cells near square, empty slots penalised, never below 480×300 logical px ≈ 80×20 characters), in physical pixels per monitor (mixed scale factors), from each monitor's work area (taskbar excluded). Several monitors: main window's monitor first, then left to right; each takes a comfortable count (cells ≥ 800×500 logical: Full HD 4, ultrawide 3440×1440 8, 5120×1440 12), then all get denser relative to their capacity, then cascade. Pure functions with unit tests (`src-tauri/src/arrange.rs`). Closing a window does not re-arrange the others (no jumping windows). Wayland: sizes only (no positioning). 0.1.35 fix: windows placed by the app are marked "automatic" (also in `window-state.json`) and make room when a new window opens, until the user moves/resizes them; free cells are searched in denser grids and the other monitors; cascade positions never coincide with another window's corner; arrangements are serialised. | Adopted (owner request) |
| D34 | Saved SSH passwords | **Deviation from spec §7.2 ("SSH and sudo passwords: never persist, even encrypted") by explicit decision of the product owner (2026-11-29).** Manual connections only; always the user's choice, asked after a typed password worked (or set in the editor): save in a password manager (entry created through KeePassXC/KeePassNatMsg `set-login` or `bw create item` with the JSON on stdin — never on the command line; the connection then refers to the entry), in Cernux (`profile_secrets` in the encrypted vault, never sent to the UI, zeroized when dropped, left out of backups without credentials, deleted with the connection), or both (the vault copy is used only when the manager cannot answer). Without a configured manager the choice is Cernux. "Never for this connection" is remembered. The typed password waits in memory at most 5 minutes for the answer and is wiped on lock. Risk accepted by the owner: a copy of the data file plus the master password reveals saved SSH passwords. Also: key + password servers (`AuthenticationMethods publickey,password`) are supported (password after the key: entry, saved password, or asked). | Adopted (owner decision) |
| D35 | Cernux identity | Name **Cernux** (Cernunnos + Unix), tagline *Where hosts meet credentials.*; the owner's brand kit is kept as delivered in `brand/` (logo 01A, palette "Verde celta"). **Names:** product/window titles/tray "Cernux", crate and binary `cernux`, identifier `io.github.cernux.desktop` (D14). On the first start the vault and window positions are COPIED from `io.github.sshclient.desktop` (`legacy.rs`: once, marker file, never overwrites, old folder untouched, so uninstalling SSH Client even with "delete application data" cannot touch Cernux's data); preferences kept in the WebView's storage (theme, scale, fonts, OSC 52) start from their defaults. The vault/backup format tags and HKDF labels keep their `ssh-client` strings (part of the file format); new backups are `.cernuxbak`, `.sshcbak` is still restored. **In the app** the logo is inline SVG (an SVG in `<img>` would not inherit CSS variables), geometry from `brand.ts` (tested against the official files), coloured by the five `--logo-*` variables set from the theme: hosts antler = accent (the brand's primary colour), credentials antler = the warm secondary (`warn`), or `ok` when the accent is itself warm (hue distance < 40°), face = text, face fill = panel, background = theme background; tests require ≥ 3:1 contrast and distinct antlers for every theme. New theme **Cernux** = the official palette, default when the system prefers dark. Shown on the setup/unlock screens, the empty terminal area, Settings → About and the icon preview in Settings → General. **Native icons** (`brand.rs`): the official SVG with its five colours swapped (single pass, `<style>` dropped) rendered with resvg: Windows title bar + taskbar/Alt+Tab (ICON_SMALL/ICON_BIG at the window's DPI, WM_SETICON) and tray; Linux X11 window icon list (16-128 px) and tray (Wayland shells use the .desktop icon); macOS Dock (`setApplicationIconImage`), menu bar = monochrome template tinted by macOS. Updated live on theme change and remembered in `brand.json` for the next start. **Optical size:** the official strokes (4/280) are under 0.5 px at 16-32 px and the antlers vanish, so icons drawn below ~90 px get strokes of at least 1.25 px (only `stroke-width`; paths, proportions and colours unchanged). **Distribution** keeps the official identity: bundle icons (PNG/ICO/ICNS, macOS inside Apple's icon margin), NSIS sidebar/header and WiX banner/dialog bitmaps, GitHub social preview, all generated from `brand/` by `scripts/gen-brand-assets.sh`; installers and shortcuts are never recoloured. Not verified here: macOS (CI only) and Windows/Linux tray rendering on real desktops. | Adopted (owner request) |
| D36 | Security audit fixes (0.1.39) | Owner asked to fix every finding of a full audit (2026-11-29). Behaviour decisions: **secret scope** — Bitwarden API key / remembered master password and KeePassXC pairings are forgotten when the server URL, `bw` executable, CA file, system-CA option or socket/pipe changes (they must never reach another server or program), and a saved SSH password (D34) is forgotten when the connection's address, port or user changes or its auth no longer uses it; a restore without credentials keeps current secrets only under those same conditions. **Lock** — lock/unlock/create are serialised; password managers are "closed" at once (no new unlock even from a task that started before the lock) and locked in parallel; every wait on the network during lock/exit is bounded; master-password re-checks (backup, password change) share the unlock's progressive delay and run one at a time. **Terminal** — flow control (the view acknowledges output; reading from the server pauses above 1 MiB unacknowledged); the scrollback is replayed as a separate event whose terminal answers are never sent; terminal input no longer counts as activity (windows report real keys/clicks in the capture phase), so a server cannot keep the app unlocked; during the sudo flow user keys are held back (Ctrl+C/Ctrl+D pass and cancel), and the password is only sent if the marker prompt is still the last line. **Files** — SFTP transfers write to a temporary name and rename at the end (a cancelled/failed "Replace" keeps the original), never write through local links, and local rename never replaces another item (renameat2/MoveFileEx). **Process** — release builds unwind on panic (one failing task no longer kills every session; Zeroize runs), core dumps disabled; OpenSSH keys above 10 000 bcrypt rounds refused; Windows: the KeePass pipe server must run as the current user and the endpoint override must be a local pipe, `bw` runs in its private folder and its process tree is ended on timeout. **Dependencies** — one RustCrypto generation (argon2 0.6, chacha20poly1305 0.11, hkdf 0.13, sha2 0.11, aes/des 0.9, cbc 0.2), `getrandom` instead of `rand`, explicit tokio features, no russh zlib, Tauri without `dynamic-acl`; vault/backup files written by 0.1.38 are pinned by test fixtures. | Adopted (owner request) |
| D37 | Licence GPL-3.0-or-later | **Owner decision (2026-11-30), before the first publication:** the code is published on GitHub (organization `cernux`) under **GPL-3.0-or-later** instead of the Apache-2.0 proposed by the spec (no version was ever published under Apache-2.0). Goal: open and auditable code (it handles SSH credentials), while nobody can turn it into a closed product. The notices read "Copyright (C) 2026 The Cernux authors" (owner decision, 2026-11-30: no personal name in the README, the app, the installers or the website; the commits keep their author). The author is the single copyright holder, who may also license the code under other terms (e.g. a commercial licence to embed it in a closed product). To keep that possible: no outside code contributions for now (`CONTRIBUTING.md`; a contributor licence agreement may come later) and no code copied from other projects. The licence does not cover the name or logo (`brand/`, GPL-3.0 §7(e)); registering the trademark is up to the owner. Dependencies: MIT, Apache-2.0, BSD, ISC, Zlib, BSL-1.0, Unicode-3.0 and MPL-2.0 (§3.3 secondary licences) are all compatible with GPL-3.0; GTK/WebKitGTK (LGPL) are linked dynamically (the system's for deb/rpm; the AppImage carries copies, which the LGPL allows under any licence). Appropriate Legal Notices (§5(d)): Settings → About shows the copyright, the licence, "no warranty", where the source is, and the full licence text (`public/licenses/GPL-3.0.txt`, identical to `LICENSE`). Installers declare `GPL-3.0-or-later` (bundle `license`, `copyright`). Releases are built from the public repository by CI, so the corresponding source of every installer is the tagged commit. | Adopted (owner decision) |
| D38 | Live host sources: Zabbix and Proxmox VE | **Owner request (2026-11-30), before the first publication.** An inventory (sidebar list) can be fed by servers as well as files: `Inventory.live_sources` (kind, name, URL, Proxmox token id, filter, CA file path, confirmed certificate SHA-256, sync interval, last results) with the API token in `State::source_secrets` (encrypted vault, never sent to the UI, out of backups without credentials, dropped when URL / token id / CA / confirmed certificate change, `LiveSource::same_secret_scope`). Same review rules as files: new hosts added with their source name (`Host::hostname`, which now comes before the password-manager entry title in the sidebar; a name the user changed is never overwritten), hosts no longer listed only flagged. Automatic sync while unlocked on the chosen interval (default 30 min, 0 = manual), one source at a time in the background, retried at most every max(interval, 5 min) after a failure; the user is told about new hosts and new problems only. **HTTPS client (`net.rs`):** no HTTP stack existed; reqwest/ureq cannot pin a certificate, so hyper (HTTP/1.1 client) + tokio-rustls + rustls with *ring* (the crypto already used by SSH; aws-lc-rs avoided for the Windows cross-build, D02) + rustls-platform-verifier (OS trust store on every platform, plus the CA file as extra roots). A self-signed server (every fresh Proxmox install) is handled like SSH host keys: the failed verification returns the presented certificate's SHA-256, the UI asks the user to compare it with the server's and confirm, and from then on exactly that certificate is accepted (name/chain not checked, handshake signature still verified); a different one is refused as "changed". HTTPS only (plain http to a real loopback address), no redirects, no proxy, 10 s connect / 60 s request / 32 MiB, bodies zeroized. **Zabbix** (5.4+, tested 6.0/7.0): `apiinfo.version` → token in `Authorization: Bearer` from 6.4 (required from 7.2), in the request `auth` before; `hostgroup.get` by name for the filter; `host.get` monitored hosts with interfaces; address = main interface (agent, SNMP, IPMI, JMX), IP or DNS by `useip`; loopback skipped. **Proxmox VE**: `PVEAPIToken` header; `/cluster/resources?type=vm` (single nodes too), templates skipped, filter by tags or `pool:`; address from the QEMU agent (VMs) / interfaces (containers) when running, else static cloud-init `ipconfigN` / `netN ip=`; IPv4 preferred; loopback, link-local and container-engine bridges ignored; 8 requests in parallel; suggested permissions PVEAuditor + VM.GuestAgent.Audit (9) / VM.Monitor (8). New crates: hyper, hyper-util, http-body-util, tokio-rustls, rustls, rustls-platform-verifier, url (rcgen for tests only); all MIT/Apache/ISC. Tests: unit (parsers, local TLS server), real Zabbix 7.0.32 and 6.0.49 in containers (`scripts/test-sources-integration.sh`), simulated Proxmox (unit + GUI step). | Adopted (owner request) |
| D39 | 1Password and Passbolt | **Owner request (2026-11-30): "the two most used" after the existing ones**; the spec's phase 2 already named them (§5.3, §5.4). Both through their official CLIs with the Bitwarden rules, factored into `providers/cli.rs`: no shell, `env_clear` + a short pass-through list (adds the session-bus/runtime variables the 1Password app integration needs), private working folder per instance (`op-<id>` / `pb-<id>`, deleted on lock and by the startup cleanup), secrets never in argv (fake-CLI tests record argv), Windows process tree ended on timeout. **1Password (`op` 2.x):** desktop app integration only (no service-account token, spec §5.3): the 1Password app shows its own approval, Cernux stores nothing; new `ProviderAction::SignIn` ("Sign in" button, `authenticate(None)` runs `op vault list`); isolated `OP_CONFIG_DIR`; optional account and vault; search `op item list --categories Login,Password,Server,Database` matched on title, URLs and the username hint; `op item get --reveal` (retried without `--reveal` for older CLIs) only at connection time; `op signout` on lock; one command at a time; 120 s timeout to leave time for the approval. **Passbolt (`passbolt`, go-passbolt-cli):** server address + private key file path (`--userPrivateKeyFile`, the key is not copied); the passphrase is asked (`EnterMasterPassword`), kept in memory until lock, never stored (spec §5.4), and given on stdin (the CLI reads it from a pipe when `userPassword` is unset; not an environment variable, which other same-user processes could read); `--config` in the private folder so the user's own CLI configuration is never read or written; `--mfaMode none` (MFA reported as unsupported instead of waiting for a TOTP); search lists only ID/Name/Username/URI columns (no secrets decrypted), `get resource` only for the chosen one; optional CA file passed as `SSL_CERT_FILE` (honoured by Go on Linux/Unix). Saving a typed password into these managers is not offered (both CLIs would need it on the command line or a template file). Tested only against fake CLIs; documented as such. | Adopted (owner request) |
| D14 | Identifier | `io.github.cernux.desktop` since the product got its name (D35); was `io.github.sshclient.desktop` (provisional), whose data is copied once on the first start. | Adopted |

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
| russh | Apache-2.0 |
| ssh-key | Apache-2.0 OR MIT |
| russh-sftp | Apache-2.0 |
| RustCrypto (argon2, chacha20poly1305, hkdf, sha2, crypto_box, aes, des, cbc, md-5, pkcs5, ssh-cipher, zeroize) | Apache-2.0 OR MIT |
| tokio | MIT |
| serde, serde_json, uuid, base64, getrandom, hex, thiserror, async-trait, libc | MIT OR Apache-2.0 |
| windows-sys, objc2*, gtk-rs (gtk) | MIT OR Apache-2.0 / MIT |
| React, React DOM, xterm.js and its addons | MIT |
| Fonts: Cascadia Mono, JetBrains Mono, Fira Code, Source Code Pro, Maple Mono (`@fontsource/*`) | SIL OFL 1.1 (bundled font files) |
| trash (move to the Recycle Bin / Trash) | MIT |
| resvg / usvg (native icons in the theme's colours) | Apache-2.0 OR MIT |
| tiny-skia (resvg's rasteriser) | BSD-3-Clause |
| Cernux brand kit (`brand/`) | project's own identity; Liberation Sans (SIL OFL 1.1) only renders the wordmark into the generated installer bitmaps, it is not bundled |
| Vite, Vitest, TypeScript | MIT / Apache-2.0 |

KeePassXC (GPL), KeePassNatMsg (GPL-3.0) and Bitwarden CLI (GPL-3.0) are **external programs**
communicated with over documented local protocols/process boundaries; no code was copied.
The licences and notices of everything compiled into the app (Rust crates and npm runtime
packages, including MPL-2.0, BSD, ISC, BSL-1.0 and Unicode-3.0 components) are collected into
`public/licenses/THIRD-PARTY.txt` by `scripts/gen-third-party-notices.sh` and shipped with the
app; release builds also publish an SBOM (`.github/workflows/release.yml`).
All of these licences are compatible with Cernux's GPL-3.0-or-later (D37).
