# Known limitations (0.1.x)

Honest list of what is not done or not verified. Please read before relying on the app.

## Validation
* **KeePassXC** was verified on Linux against a real KeePassXC 2.7.4 (pairing approved in
  KeePassXC, search by the `ssh://<ip>` entry URL, several matches, connect, sudo) by the demo
  recorder (`scripts/record-demo.sh`, `tests/demo/`); on Windows and macOS it is unverified.
  **KeePass 2 (KeePassNatMsg) and Bitwarden/Vaultwarden were tested only against mocks** (a
  protocol-level mock server and a fake `bw` executable). Treat them as beta until the manual
  test checklist in `docs/integrations/` is completed.
* The SSH integration tests (real OpenSSH 9.2 server) run on Linux only; on Windows and macOS
  CI runs the unit tests.
* The KeePassXC **Windows named-pipe name** is inferred from KeePassXC's source; three candidates
  are tried and an override exists, but it is unverified.
* KeePassXC returns "no logins found" both for "no match" and for "access denied"; the app
  cannot distinguish them and therefore never marks such references as stale.
* Bare-IP URL matching rules in KeePassXC were not verified; use `ssh://<ip>` in the entry URL.
* `bw list items --search` behaviour (which fields are searched) is not documented by Bitwarden;
  the app filters results itself, but entries where the IP is only in a field the CLI does not
  search may be missed.
* Bitwarden CLI and OS certificate store: on Windows/macOS, `NODE_USE_SYSTEM_CA` only works if the
  `bw` binary embeds Node.js ≥ 22.19 (undocumented); select the CA PEM file if needed.

* Private keys: PKCS#8 keys encrypted with PKCS#12 PBE or PBES1 (e.g. `openssl pkcs8 -v1 PBE-SHA1-3DES`) and
  hardware/FIDO keys (`sk-*`) are not supported. Convert with `ssh-keygen -p -f <key>`.

* Bitvise `.tlp` import is experimental (format undocumented, not validated with a real file):
  only IP addresses written in the profile are found; hostnames, ports and usernames are not.

## Security
* Memory wiping is best effort (Rust/serde/OS copies, WebView input fields, child processes).
* The SSH password is passed to `russh` as a `String` that the library does not zeroize.
* `bw` keeps tokens and an encrypted vault cache in its isolated data directory while the app is
  unlocked; after a crash it stays on disk until the next start (then deleted).
* Child-process environment variables (`BW_SESSION`, master password during `bw unlock`) are
  readable by the same user/administrators while the child runs.
* Suspend detection relies on the monotonic clock not advancing during sleep (true on Linux and
  macOS; best effort on Windows). There is no OS screen-lock hook yet.
* No code signing / notarization yet: Windows SmartScreen and macOS Gatekeeper will warn.
* Inactivity is measured by keyboard/mouse in the app windows and typing in terminals only.
  Background work (source-file sync, terminal output, an SFTP transfer in progress) does not keep
  the app unlocked: a long transfer without user input is stopped by the inactivity lock.
  (Before 0.1.21 the source-file watcher wrongly kept resetting the timer, so the inactivity lock
  never fired.)
* Ctrl+Shift+P trusts what the server shows as the last terminal line; the detected prompt is
  displayed in the chooser — check it (e.g. a nested `ssh` asking for another server's password).
* Files downloaded with SFTP do not get the Windows "downloaded from the Internet" mark
  (Mark-of-the-Web).
* Tray icon on Linux uses AppIndicator (libayatana-appindicator, a package dependency). GNOME
  shows it only with the "AppIndicator and KStatusNotifierItem Support" extension (installed by
  default on Ubuntu); without it, open the hidden window by launching Cernux again.
* Bitwarden/Vaultwarden must use https:// (plain http only for a server on the same computer).

## Functionality
* Not implemented (roadmap): 1Password, Passbolt, HashiCorp Vault, Azure Key Vault, AWS Secrets
  Manager, KeePassRPC, SSH certificates, encrypted export/backup.
* No hostname parsing from Ansible/SSH config files (IPs only; hostnames can be added manually
  as display names or in manual connections).
* Imports are read fully in memory (size limit configurable, default 20 MiB) and can be
  cancelled between files, not in the middle of one file.
* Host certificates (`*-cert-v01`) are pinned by the host key, not validated against a CA.
* Agent forwarding, port forwarding, X11: not supported (by design for the MVP).
* SFTP is deliberately simple (D22): no resume of interrupted transfers, no permission editing,
  one transfer at a time per window, no remote-to-remote copy. Remote symbolic links are not
  followed (skipped and listed); local folders reached through a link are not uploaded.
* Ctrl+Shift+P relies on recognising the password prompt from the last terminal line; prompts
  that do not end with `:` or use other wording are refused (nothing is typed) — answer them
  manually.
* The sudo flow types `sudo -p … true && … && sudo -i` in the shell; it assumes a POSIX-like
  shell (bash, zsh, sh, fish ≥ 3) and that sudo caches credentials per TTY. With
  `timestamp_timeout=0` the final `sudo -i` prompts again and must be answered manually.
* Translation: English only for now (infrastructure ready).
* macOS bundles can only be built on macOS (GitHub Actions workflow provided).
