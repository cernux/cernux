# Changelog

## Unreleased

## 0.1.27 — 2026-11-27
* New theme: Taupe (dark grey-brown), with matching terminal colours.
* Settings: consistent spacing in every tab (e.g. "Change password" no longer touches the field
  above); context rows aligned; checkboxes follow the theme colour.
* GUI tests: optional screenshots of every Settings tab in every theme (`E2E_SHOTS=1`).

## 0.1.26 — 2026-11-27
* Closing the main window keeps SSH Client running in the system tray / menu bar (sessions and
  terminal/SFTP windows stay open). Tray menu (right click): Open SSH Client, Lock now, Quit
  (closes all sessions). Left click (Windows/macOS) or launching the app again opens the window.
* Closing a tab or a detached terminal window disconnects immediately (no confirmation).
* Contexts can be renamed with an explicit Rename button (Settings > Contexts).
* GUI tests: tab close without confirmation, create + rename a context (12 steps).
* Windows build image: libayatana-appindicator3-dev added (tray icon support check).

## 0.1.25 — 2026-11-27
* Linux build only; the Windows cross-build failed (tauri-cli looks for the appindicator library
  on the build host). Not released: see 0.1.26.

## 0.1.24 — 2026-11-27
* Terminal: search the scrollback with Ctrl+Shift+F (Enter / Shift+Enter, Esc); terminal font
  size in Settings > General > Appearance.
* Tabs: Ctrl+PageUp / Ctrl+PageDown switch tabs; the same host open twice is numbered
  ("web01 (2)").
* Sidebar: "Recent" section (last connections, stored in the encrypted vault as references);
  every list, including "Manual connections", can be collapsed and the choice is remembered.
* Encrypted backup / restore (Settings > Backup, D23): separate backup password, master password
  required, password-manager credentials optional; restore previews and replaces all data.
* Automated GUI tests (tauri-driver + WebKitWebDriver, `scripts/test-e2e.sh`, CI job `gui-e2e`).
* Build: smaller and faster builds (library built only as `rlib`, lighter debug info),
  `scripts/prune-build-cache.sh` run after every build; Vite 8.3.8 (dev-server advisories).

## 0.1.23 — 2026-11-27
* Intermediate Linux test build of 0.1.24's changes (not released).

## 0.1.22 — 2026-11-27
* Build of 0.1.21 for all platforms (Linux packages and Windows installer); no code changes.

## 0.1.21 — 2026-11-27
Security fixes from an independent audit (#3):
* **Inactivity auto-lock never fired since 0.1.17**: the source-file watcher's periodic reads
  counted as user activity. Only real input (keys/clicks in any app window, typing in a terminal)
  counts now. Test added.
* Bitwarden/Vaultwarden: plain `http://` server URLs refused (except a server on this computer),
  so the API key never crosses the network in cleartext; changing the server URL forgets the
  stored API key and remembered master password (they are never sent to another server).
* Ctrl+Shift+P: never types after the app was locked while the password manager answered; the
  chooser shows the detected prompt line so you see where the password goes.
* Detached terminal and SFTP windows lost all window permissions (they could close other windows
  or send app events); they now close themselves through the backend.
* Changing the master password now generates a new data key (old password + old file copy can no
  longer decrypt newer files).
* SFTP downloads on Windows refuse server file names the file system would reinterpret
  (`name:stream`, reserved names like CON/NUL, trailing dots/spaces, `<>"|?*`).
* Lock races: an SFTP session or detached window being opened while the app locks is closed.

## 0.1.20 — 2026-11-27
* Fix: after unlocking (or re-attaching a detached terminal) the sidebar dot of a connected host
  was no longer green.

## 0.1.19 — 2026-11-27
* Fix: confirmations (remove host / connection / inventory / password manager, forget server key,
  disconnect, ...) used the browser engine's native `confirm()`, which on Linux (WebKitGTK) could
  return "yes" **without showing anything**. All confirmations and the "new context" name now use
  the app's own dialogs (nothing is confirmed by default).

## 0.1.18 — 2026-11-27
* SFTP (D22): "SFTP (files)" in the host / connection menu (same credential flow: remembered
  entry or the normal choice) and a folder button on each terminal tab (reuses that connection).
  Own window with this computer on the left and the server on the right; drag between them or
  drop files from the system to upload; new folder, rename, delete with confirmation; overwrite
  only after confirmation; progress. Remote links are not followed; names from the server are
  validated.
* Ctrl+Shift+P in a terminal: pick an entry (the login entry first) and its password is typed
  into the `sudo` / `su` password prompt. Refused when no password prompt is shown.

## 0.1.17 — 2026-11-27
* Source files: files imported by path (drag & drop on the window or picker) are kept in sync
  automatically while unlocked; Settings > Source files lists path, IP count, last sync, errors,
  with Sync and Remove per file. New addresses are added; hosts no longer in any file are marked
  with a purple dot and reviewed (Remove / Keep), never deleted silently.
* Manual connections can be shown in a list: "Manual connections" (default), a new list, or an
  existing list (including lists from files; the connection takes that list's context).
* Manual connections show the green dot when connected; selects and placeholders follow the theme;
  "Remember this choice" only shown when entries were found; accurate text about stored master passwords.

## 0.1.16 — 2026-11-27
* Themes: Light, Dark and Midnight (Settings > General > Appearance), including terminal colours.
* Interface scale with Ctrl + / Ctrl - / Ctrl 0 (also in Settings), in every window.
* Resizable sidebar (drag its edge; double-click resets).
* Sidebar actions are icons with tooltips; tab buttons are icons; context name only shown when
  there is more than one context; general visual clean-up.
* Middle click on a tab closes it immediately.
* Detached terminal window: no toolbar, a small floating re-attach button; the window's X asks and
  then disconnects.

## 0.1.15 — 2026-11-27
* The browser engine's default context menu (Share, Print, Save as, Reload...) is disabled
  everywhere; the app's own menus, the terminal right-click paste and the edit menu in text fields
  remain. Browser shortcuts F5/Ctrl+R/Ctrl+P/Ctrl+S/Ctrl+U/Alt+arrows are blocked outside the
  terminal (Ctrl+R still reaches the shell).

## 0.1.14 — 2026-11-27
* Fix: OpenSSH-format keys encrypted with the legacy `3des-cbc` cipher (accepted by ssh-keygen)
  were reported as "wrong passphrase". Read support enabled (ssh-cipher `tdes`). Real-SSH test with
  an ed25519 / 3des-cbc / bcrypt-100 key and a passphrase containing $ @ ,.

## 0.1.13 — 2026-11-27
* Fix: encrypted PKCS#8 keys (`BEGIN ENCRYPTED PRIVATE KEY`) using PBKDF2-HMAC-SHA1 and/or 3DES —
  a common legacy format that ssh-keygen accepts — were reported as "wrong passphrase". Now
  decrypted (read-only support via pkcs5 `sha1-insecure`/`3des`). PKCS#12-PBE/PBES1-encrypted keys
  are reported as unsupported (convert with `ssh-keygen -p -f <key>`).

## 0.1.12 — 2026-11-27
* Key passphrases with accents typed in a Windows console may have been stored in the console code
  page: the passphrase is now also tried in Windows-1252 and CP850/858 (locally). Key files with a
  UTF-8 BOM are accepted. When rejected, the error shows the key format (cipher, KDF).
* "Key file..." with an entry selected (or the only one found): username, first passphrase
  candidate and sudo password come from that entry, so no username prompt; the key is remembered
  for the host and used for login on the next clicks.

## 0.1.11 — 2026-11-27
* Remembered credential: after the first choice ("Remember this choice", on by default), clicking a
  host connects directly with that entry, without searching (faster). If it is gone, no longer
  matches, the manager is locked/unavailable or the server rejects it, the normal search and choice
  open automatically (never an automatic retry with another credential). Same for manual connections.

## 0.1.10 — 2026-11-27
* Terminal: selecting text copies it automatically; right-click pastes (bracketed paste when the
  shell supports it). Ctrl+Shift+C / Ctrl+Shift+V still work.

## 0.1.9 — 2026-11-27
* sudo elevation is now invisible on success: the shell is first allowed to settle (MOTD), the
  exchange (typed command, sudo prompt, confirmation marker) is held back and removed from the
  display and scrollback; on failure everything is shown unchanged. Works with sudo-rs.
* Connection details (i button on each tab): user@host:port, how you logged in and where the
  credential came from (manager + entry title, key file, passphrase source), server identity,
  sudo result, time. No secrets.

## 0.1.8 — 2026-11-27
* Clearer, accurate risk warning for "Remember the master password".

## 0.1.7 — 2026-11-27
* Optional (off by default) "Remember the Bitwarden/Vaultwarden master password": stored encrypted in
  the app vault after a successful unlock, used to unlock on demand after each start; forgotten if
  rejected; deleted when unticked. Deviation from the spec by owner decision (DECISIONS D18).

## 0.1.6 — 2026-11-27
* Sidebar shows the name (your label, else the title of the password-manager entry used, else the
  hostname) with the IP smaller below; the entry title is stored when a credential is used and is
  searchable.
* Experimental import of Bitvise `.tlp` profiles (undocumented binary format): readable strings are
  scanned for IP addresses only; ports, usernames, hostnames and stored passwords are not read.

## 0.1.5 — 2026-11-27
* Key-only servers: when the chosen password-manager entry cannot be used for login because the
  server only accepts keys, the app logs in with the host's SSH key (remembered; first time:
  default ~/.ssh key or agent key, asked once if several) and keeps the entry's password for
  sudo. The key passphrase is looked up in the password managers too. Fully automatic afterwards.
* "Remember for this host" for the sudo choice in the connection dialog; per-host/per-connection
  "SSH key for key-only servers" setting in the editors.

## 0.1.4 — 2026-11-27
* A certificate saved in "Path to the bw executable" is moved automatically to "CA certificate
  file" (when empty), for existing configurations and when saving.

## 0.1.3 — 2026-11-27
* Fix (Windows): paths pasted with quotes ("Copy as path") are cleaned in every path field.
* A certificate placed in "Path to the bw executable" is rejected with a hint (also for
  configurations already saved); Browse button for bw.exe.
* CA certificate file may be PEM or DER (.crt/.cer); DER is converted to PEM for the CLI.

## 0.1.2 — 2026-11-27
* KeePassXC/KeePassNatMsg: entries are now also found when their URL is `ssh://ip:port`,
  `ip:port`, `http://ip` or the bare IP (KeePassXC requires the port and, with "match URL
  scheme", the scheme to be equal).
* Bitwarden CLI: the real reason is shown when `bw` cannot be started (e.g. not executable,
  folder selected); `bw` is also looked for in ~/.local/bin, npm-global, nvm, Volta, snap,
  Homebrew and %APPDATA%\npm; a folder can be given as CLI path; `node` next to an
  npm-installed `bw` is found.
* Private keys: "wrong passphrase" vs "unsupported key/cipher" are now distinguished for OpenSSH
  keys; authentication failures say what was rejected, for which user, and which methods the
  server accepts.

## 0.1.1 — 2026-11-27
* Fix: legacy OpenSSL encrypted PEM keys (`Proc-Type: 4,ENCRYPTED`, DEK-Info AES-192/256-CBC,
  DES-EDE3-CBC, RSA and EC) failed even with the correct passphrase; now decrypted with
  RustCrypto primitives before use. Clear message for unsupported ciphers.
* Encrypted keys: the passphrase is first looked up in the password managers allowed for the
  context (entries for the host, tried locally); the working entry is remembered as a reference.
  The user is asked only if none works.
* Builds bump the patch version automatically (`scripts/bump-version.sh`).
* Fix: encrypted PKCS#8 private keys (`BEGIN ENCRYPTED PRIVATE KEY`) were reported as unsupported
  instead of asking for the passphrase; PEM/PuTTY encrypted keys detected too; up to 3 local
  passphrase attempts.
* Manual connections can find their credential in the password managers by address (new default);
  the chosen entry is remembered as a reference. "Search all allowed managers" for manual connections.
* Bitwarden/Vaultwarden: trust OS certificates and/or a CA PEM file for self-hosted servers;
  explicit "certificate not trusted" error.

## 0.1.0 — 2026-11-27 (alpha)
First implementation of the MVP (spec phase 1):
* Own master password, encrypted local vault (Argon2id + XChaCha20-Poly1305), lock, auto-lock,
  suspend detection, password change, destructive reset.
* Host discovery from arbitrary text files (IPv4/IPv6, CIDR/netmask detection without expansion).
* Contexts and inventories, re-import with missing-host confirmation.
* SSH (russh): host-key TOFU with change blocking, password, encrypted key files, SSH agent,
  keyboard-interactive, PTY, keepalive; tabs and detachable windows.
* Opt-in controlled `sudo -i` elevation.
* Connectors: KeePassXC (beta), KeePass 2 + KeePassNatMsg (experimental), Bitwarden/Vaultwarden
  via official CLI (beta). Tested with mocks only — see docs/LIMITATIONS.md.
