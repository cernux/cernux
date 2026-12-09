# Threat model (0.2)

What Cernux has to protect, from whom, and how. This is the detailed, technical version; the
short one is in [SECURITY.md](../SECURITY.md). "Residual risk" is what remains even with the
mitigation, said plainly.

## Assets

| Asset | Where it lives |
|---|---|
| SSH / sudo passwords | Password managers; in Cernux memory only during a connection |
| Password-manager master passwords | Typed by the user, passed once to the provider (bw) and wiped; never stored, except the Bitwarden master password when the user switches on "Remember" (encrypted vault, see below) |
| Bitwarden personal API key | Encrypted vault; child-process environment during `bw login` |
| Zabbix / Proxmox VE API tokens (Cernux only reads; read-only tokens recommended) | Encrypted vault; memory during a sync; the `Authorization` header to the configured server only |
| Passbolt passphrase | Typed by the user; memory only until lock; the `passbolt` child's standard input |
| 1Password authorization | Held by the 1Password app and the `op` session; Cernux stores nothing |
| `BW_SESSION` | Cernux memory; child-process environment during `bw` calls |
| KeePass association (id + public id key) | Encrypted vault |
| Inventories, IPs, references, known host keys | Encrypted vault |
| Terminal output | Memory only (scrollback ≤ 2 MiB per session); sent to Claude only from sessions the user authorized (D43) |
| App master password / DEK | Never stored / memory while unlocked |

## Trust boundaries

1. **User ↔ WebView UI**: the UI is treated as less trusted than the backend.
2. **WebView ↔ Rust backend (IPC)**: strict command allow-list, lock check, window check.
3. **Backend ↔ password managers**: local socket/pipe (KeePass), child processes (`bw`, `op`,
   `passbolt`).
4. **Backend ↔ SSH server** (network, potentially hostile).
5. **Backend ↔ Zabbix / Proxmox VE** (network; HTTPS; the answers are untrusted data).
6. **Imported files** (untrusted data).
7. **Backend ↔ GitHub Releases** (update check and packages; only signed packages are installed).
8. **Backend ↔ Claude** (D43, off by default): the `cernux mcp` bridge started by Claude Code or
   Claude Desktop, over a user-only local socket / named pipe. Claude's requests are untrusted:
   Claude can be steered by what servers print.

## Threats and mitigations (STRIDE-style)

| Threat | Mitigation | Residual risk |
|---|---|---|
| Stolen disk / copied app data | Vault encrypted (Argon2id/XChaCha20-Poly1305); no plaintext WAL/temp files; atomic writes | Weak master password → offline brute force (Argon2id cost slows it) |
| Tampering with vault / KDF downgrade | AEAD over header & state; bounded KDF params; fail closed | Deleting the file (DoS) |
| Online guessing at unlock screen | Generic error, progressive delay (1→30 s), Argon2id cost; attempts run one at a time; the same delay applies to the master-password re-checks of backup export/restore and password change | Local attacker with file copy bypasses the delay |
| MITM on SSH | Host-key TOFU with explicit confirmation; change blocks before auth; per-context pinning | User accepting a wrong fingerprint on first use |
| Malicious server capturing sudo password | Opt-in only; one random prompt marker; sent once; never on generic "Password:" text (so `su -` is always typed by the user); only the login credential's password (already given to that server at login); only while the marker prompt is still the last line (not after Ctrl+C, a sudo timeout or a re-prompt); user keys held back meanwhile (Ctrl+C/Ctrl+D pass and cancel) | A compromised server can still capture it (inherent) |
| Server keeping the app unlocked | Terminal input is not counted as activity (xterm.js answers DSR/DA queries by itself); only real keys/clicks reported by the windows count; replayed scrollback never makes the terminal answer old queries | — |
| Server flooding the terminal | Flow control: reading from the server pauses while the view is more than 1 MiB behind; UTF-8 decoding is linear; input/close/resize waits are bounded so a server that stops reading cannot hang close, lock or exit | — |
| Remote output attacking the UI | xterm.js without clipboard/links addons; OSC 8 links ignored; no HTML rendering; CSP `script-src 'self'` | xterm.js parser bugs |
| Window positions file (D29) | Not encrypted by design (needed before unlock): only geometry and opaque ids (host UUIDs), no names/addresses/paths; private app folder; atomic writes; bounded size; invalid entries ignored | Someone with the file learns how many hosts had windows and where they were on screen |
| SFTP window changing local files (0.1.35) | Only SFTP windows can call the local delete/rename/new-folder commands; names validated (no separators, `..`, reserved names); Delete goes to the Recycle Bin / Trash; permanent deletion needs Shift+Delete and a confirmation that starts on Cancel; links are removed, never followed; rename never replaces an existing item | A compromised SFTP window could delete or rename files the user can (as it could already read them) |
| Privileged windows (D28) | Only `main` and the app's dialog windows (`dlg-*`: Settings, Import, editors — local UI, no remote content) may call data commands; checked in the backend by window label; dialog windows closed on lock; terminal/SFTP windows (which render remote content) keep session-scoped commands only | A WebView compromise in a dialog window equals one in the main window |
| Paste injection (clipboard text with escape sequences, e.g. `ESC[201~` ending the bracketed paste so the rest runs as typed) | Control characters removed from every paste into a terminal and from OSC 52 copies; tab/newline kept; GUI test reproduces the attack | A shell without bracketed paste runs pasted lines (inherent to such shells) |
| Saved SSH passwords (opt-in, D34) | Only when the user chooses (after a typed password worked, or in the editor); preferably in the user's password manager (entry created through its own protocol; never on a command line); otherwise inside the encrypted vault, never sent to the UI, wiped from memory when dropped, not in backups without credentials; pending answer kept ≤ 5 min and wiped on lock | Copy of the data file + master password ⇒ saved SSH passwords (accepted by the owner); memory-reading malware while unlocked |
| Server writing the local clipboard (OSC 52, D26) | Clipboard reads never answered; a write is only considered within 3 s of a click/key in that (visible, focused) terminal; asks each time unless "always allow" is set on this computer; a notice shows every accepted copy; 1 MiB limit | With "always allow", a malicious server can replace the clipboard right after you type in its terminal (e.g. `cat` of a crafted file) — visible through the notice |
| Imported file abuse (code exec, scanning) | Parsed as data only; no execution; no DNS/ping/port probes; binary formats rejected; size and host limits | Huge files limited by `max_import_mib` |
| Inventory injecting SSH options | Addresses normalized/validated; usernames validated; no shell or argv for SSH (in-process library) | — |
| Fake KeePass socket / pipe (other user) | Unix: socket must be owned by the current uid and the connected peer (SO_PEERCRED / getpeereid) must run as this user; Windows: the pipe's server process must run as the current user (token SID), and an endpoint override must be a local `\\.\pipe\` name (a UNC path would send NTLM credentials to another host) | Same-user malware can create the socket/pipe first |
| KeePass protocol spoofing/replay | NaCl box with per-session keys; response nonce verified | Same-user malware can talk to KeePassXC too |
| `bw` secrets on command line / logs | Env vars of the child only (`--passwordenv`, `BW_SESSION`, `BW_CLIENT*`); no shell; stdout parsed then wiped; started in its private folder (Windows: cmd.exe never runs a `node` from the current folder); process tree ended on timeout | Same-user processes/admins can read a child's environment while it runs |
| Stored credentials reaching another server/program | Bitwarden API key and remembered master password, and KeePassXC pairings, are forgotten when the server URL, `bw` executable, CA settings or socket change; saved SSH passwords when the connection's address/port/user change; a restore without credentials applies the same rules; plain `http://` only for a real loopback address | — |
| Remembered Bitwarden master password (opt-in, D18) | Off by default; only inside the encrypted vault; used on demand; forgotten when `bw` rejects it (not on network errors); deleted when the option is unticked or the server changes; no unlock can start once the app is locking | Copy of the data file + app master password ⇒ Bitwarden master password recovered ⇒ whole vault and account (with the API key) — accepted by the owner when enabled. Memory-reading malware while unlocked (same as when typed) |
| `bw` data at rest | Isolated dir 0700, `lock`+`logout`+delete on lock/exit/startup; a provider is closed at the start of the lock so a CLI call still running cannot log in again afterwards | Data present on disk while unlocked; crash leaves it until next start |
| Secrets in memory dumps | Core dumps disabled (RLIMIT_CORE 0; Linux: not dumpable); secrets in wiped-on-drop buffers, vault/JSON serialized into buffers allocated once; release builds unwind on panic so wiping still runs | Best effort (copies in OS buffers, WebView memory); memory-reading malware while unlocked |
| Malicious files / servers exhausting resources | Source files read through one handle with a hard limit; failing sources retried at most every 5 min; SFTP: names validated (Windows device names incl. COM¹, CONIN$), local links never written through, transfers to a temporary name then renamed, skipped-item events throttled; OpenSSH keys above 10 000 bcrypt rounds refused | — |
| Secrets crossing to the UI | Backend returns metadata only; candidate lists exclude secrets | Prompts typed in the UI transit the WebView once |
| Lock bypass via another window | Every command checks lock + window label; detached windows closed on lock | — |
| Running two instances concurrently | Single-instance plugin | — |
| MITM on Zabbix / Proxmox VE (D38) | HTTPS only (plain http only to a real loopback address); OS trust store, a user-selected CA file, or the exact server certificate the user confirmed after comparing its SHA-256 fingerprint (shown only after a failed verification); a changed certificate is refused with an explicit warning; even a confirmed certificate must sign the handshake; redirects never followed | A user confirming a fingerprint without comparing it (same as SSH TOFU) |
| API token reaching another server | Stored encrypted; sent only in the `Authorization` header (Proxmox) / header or request body (Zabbix < 6.4) of the configured server; dropped when the address, token id, CA file or confirmed certificate changes, and by a restore without credentials; never sent to the UI (only "a token is stored") | Memory-reading malware while unlocked |
| Malicious API answers (Zabbix / Proxmox) | Parsed as data; addresses validated like imported ones (no options, no shell, loopback/link-local dropped); names are display text only; at most 10 000 hosts per source and 32 MiB per answer; 10 s connect / 60 s request timeouts; a failing source retried at most every 5 minutes; hosts no longer listed are only flagged, never deleted | A compromised source can add fake hosts to a list (you still choose credentials and confirm their server keys) |
| `op` / `passbolt` secrets (D39) | No shell; clean environment; private working folder (deleted on lock) and private CLI configuration, so the user's own setup is never read or changed; the Passbolt passphrase on standard input only; no secret on the command line (tests record argv and check); search returns metadata only, the password is read only for the chosen entry; one `op` command at a time | 1Password: the approval granted in the 1Password app lasts as long as the app keeps it. Passbolt: same-user processes could read the child's standard input pipe while it runs |
| Malicious update (D40) | Packages checked against the built-in minisign public key before anything is installed; the signature names its version (no replay of an old signed package, only newer versions offered); HTTPS; the private key only in repository secrets used by the `sign` job (read-only token; it accepts exactly the build jobs' artifacts and checks them against their checksums; no dependency or third-party code runs while the key is present, and the third-party SBOM action only runs after signing; `publish` checks every file against checksums handed over as the `sign` job's output) and in the owner's backup; installing only on the user's click; deb/rpm through `pkexec` with absolute paths, never a password typed into Cernux; on macOS only a program inside an application bundle replaces itself | Theft of the signing key together with control of the releases; a same-user process swapping the verified package in Cernux's private folder before `pkexec` reads it (same-user malware is out of scope) |
| Withheld updates (freeze) | `latest.json` is not signed, only the packages it lists: it is protected by HTTPS, GitHub and the release's checksums and provenance; a manifest cannot offer an older version (only newer versions, and the signature names the version); the release workflow refuses a version that is not higher than the latest release | Whoever controls the GitHub releases, or a mirror set with `CERNUX_UPDATE_URL`, can withhold updates (keep announcing the current version, or remove `latest.json`) without the app noticing; an attacker on the network can block the check (it then retries hourly) |
| Update check revealing usage | One request shortly after unlocking and then once a day, counting time spent suspended (hourly while it fails) to github.com, redirected to GitHub's download host: the URL and the plugin's User-Agent, no identifier; can be switched off | GitHub sees the IP address and the time |
| Another local user driving the sessions through the Claude endpoint (D43) | Off by default (nothing listens); Unix socket in the private data folder (0700) with mode 0600, peer uid checked (SO_PEERCRED / getpeereid), the bridge also checks the socket's owner; Windows pipe named after the user's SID with a DACL for that user only, first instance only, remote clients refused, both ends check the other process's user SID | Any program running as the same user can connect like Claude does (it still needs the user's consent in Cernux for each session) |
| Claude acting without the user's knowledge (D43) | Per host: Forbidden hosts are never listed; per session: a consent bar the first time each Claude connection uses it (before that only tab names are shown); approval of each command unless the host is set to "without asking"; typing in the user's own tab always approved; consent ends with the session, the client, Revoke, or the lock (default); Stop refuses the pending request and sends Ctrl+C; every command runs visibly in a terminal tab (no hidden channel) | "Run without asking" allows any command for the session; Claude's other tools (local shell, computer use) are outside Cernux |
| Server output steering Claude (prompt injection, D43) | Output is always returned framed as untrusted data from the server; commands still need the user's approval; the bar shows the exact command (control, invisible and direction-changing characters refused) apart from Claude's reason, marked as not verified | With "without asking", an injected instruction can run commands with the session's account; data can leave through an approved command |
| Accidental or forced approval (D43) | Cancel is the default; the bar never takes the keyboard focus (Enter goes to the terminal); clicks are ignored for 1.5 s after it appears and the backend refuses an answer given within 1 s; one request at a time per tab; "as root" shown for root shells | Claude controlling the screen (computer use) could click it: the user must not allow that |
| Claude typing into the user's tab over the user (D43) | Only with "Read and type"; refused when the line has the user's text, a full-screen program is open or output is flowing, re-checked after the approval; the user's keys are held while it runs (Ctrl+C passes); marked `: claude;` in the history | — |
| Secrets reaching Claude (D43) | Cernux never gives Claude passwords; concealed text (SGR 8) removed from what it reads; the user's tab only from the consent on, and only with "Read" | Secrets printed by commands or shown in the terminal go to Claude (Anthropic) |
| Supply chain | Lockfiles, pinned versions, CI audit, SBOM, checksums; new crate versions proposed only after a week | Upstream compromise |

## Out of scope

Malware/root on the client, physical memory attacks while unlocked, Claude's own tools outside
Cernux (D43), compromised password
managers, compromised SSH servers (beyond host-key pinning), side channels.
