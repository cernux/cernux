# Changelog

## Unreleased

## 0.3.19 — 2026-12-30

**Added**
* **SSH tunnels** (local port forwarding, `ssh -L`): a window of their own lists them, to start, stop
  and edit. Each has its own connection (no terminal needed), listens on 127.0.0.1 only, connects
  again by itself when the connection is lost, and can start with Cernux once you unlock it. One that
  needs an answer from you waits in the list instead of opening dialogs.
* Settings › General: start Cernux when you sign in to this computer (off by default).

**Security**
* Linux: zbus 5.19.2 and zvariant 5.15.2 (fix RUSTSEC-2026-0740 and RUSTSEC-2026-0741: a message from
  another local program could cut Cernux off from D-Bus or use up its memory).

## 0.3.18 — 2026-12-29

**Changed**
* Dependencies updated: cipher 0.5.2 → 0.5.3, rustix 1.1.6 → 1.1.7, fearless_simd 1.3.0 → 1.4.0. No change in behaviour.

## 0.3.17 — 2026-12-28

**Security**
* russh 0.66 → 0.67: a server whose host key changes while connected (when the encryption keys are renewed) is now refused (GHSA-2g9f-8rqf-xc75), and channels a server opens on its own are rejected (GHSA-m769-ww2m-fh88). The SSH algorithms offered are unchanged.
* Linux: zbus 5.19.1 (fixes RUSTSEC-2026-0724, a message from another local program could cut Cernux off from D-Bus) and field-offset 0.3.8 (memory safety fix).
* curve25519-dalek 4.1.4 for the KeePassXC protocol (fixes RUSTSEC-2026-0620, which did not affect Cernux builds).

**Changed**
* Dependencies updated: Tauri 2.13.0 → 2.13.1, tokio 1.54 → 1.55, trash 5.4.2, ssh-key 0.7.1.
* Build: TypeScript 7.1, Vite 8.4.5, and Node.js 26.15.1 and cargo-xwin 0.25 in the build images.

## 0.3.16 — 2026-12-27

**Security**
* The Windows installers, the app and its uninstaller are now code-signed, so Windows can show who
  published them. SmartScreen may still warn at first, until the certificate is well known.

## 0.3.15 — 2026-12-26

**Fixed**
* When no password manager has an entry for the server, the connect dialog now has *Search again*:
  add or correct the entry in the manager, then search without starting over. A Bitwarden /
  Vaultwarden entry added a moment ago is found too.

## 0.3.14 — 2026-12-22

**Security: AI assistants**
* While Cernux becomes root in an assistant's terminal, or waits there for you to type sudo's
  password, the assistant can no longer press Ctrl+C or send anything: the password would have
  been typed into the shell, where it could read it.
* Keys you approved are not sent when the terminal changed meanwhile (another question): they
  answered what the bar showed.
* Access you revoked stays revoked (you are asked again) when a dropped terminal connects again,
  and after a lock with *Revoke on lock* on, also on hosts already decided. What a terminal showed
  while an assistant's access was revoked is not given to it afterwards.
* A read that started inside the sequence that hides text could show the hidden text.
* Duplicating a connection, or changing its address, port or context, no longer keeps what
  assistants were allowed on the old server: they are asked about again (*Forbidden* stays).
* Sessions of a deleted host are no longer offered to assistants.
* Server output is framed with a random number, so a server cannot fake the end of the frame.
* Limits on repeated calls, unread answers and output made to keep a processor busy.

**Security: terminals, logins and backups**
* A terminal that connects again by itself no longer takes the keyboard or comes to the front:
  what you were typing in another tab went to it. If it needs a password, its question waits
  until you click it.
* *Become root* in an open tab first checks, with the server, that the tab is still at its login
  shell. After an `ssh` to another server there, that server would have received the sudo
  password: now Cernux says which program is running and asks.
* Questions a server asks at login show which server asks, apart from the server's own text, which
  can no longer pass for a message from Cernux.
* A backup with two items of the same id is refused: a kept password could have gone to another
  server. Before restoring, *Check* lists what the backup would change here: programs, servers,
  files, server keys and assistants. Only the file that was checked is restored.

**Security: Proxmox VE**
* A guest that reports another guest's address no longer takes its place in the list: the guest
  that had the address keeps it, or the host shows both names. Only IP addresses are accepted.

## 0.3.13 — 2026-12-19

**Changed**
* Dependencies updated: russh 0.65 → 0.66 (fixes GHSA-x27v-4rm5-89m6, a host certificate accepted in place of a user certificate and the other way round, and GHSA-x28r-6p66-v6mv), ssh-key 0.7 and ssh-cipher 0.4, resvg 0.51, rustls 0.23.49, tokio 1.54.2, hyper 1.13.1, windows-sys 0.101. The SSH algorithms offered are unchanged.
* Build: TypeScript 7, Vite 8.4.2, Rust 1.100.1 and Node.js 26 LTS in the build images.

## 0.3.12 — 2026-12-18

**Fixed**
* A terminal in its own window (separate windows, or a tab dragged out) now also connects again
  by itself when its connection is lost, and Enter connects it again: in the same window, below
  its old output. In 0.3.11 only tabs did.

## 0.3.11 — 2026-12-18

**New: terminals connect again by themselves**
* A terminal whose connection is lost (the server rebooted, the network dropped) says so, as
  before, and below it that it is trying to connect every 30 s: it connects again by itself, in
  the same tab, once the server answers (Enter still connects at once). Meanwhile Cernux only
  checks whether an SSH server answers: no password manager is asked and no login is tried until
  it does. Settings › General turns it off.
* Connecting to a server that does not answer (switched off, still starting) tries every 30 s in
  the dialog and connects as soon as it answers, instead of failing.
* A terminal that connects again goes on below its old output, after the line saying how the
  connection ended: the earlier output is kept.
* A connection that drops now ends with "Connection lost." instead of "Connection closed.". A
  shell ended by a signal says which one, and a server name that does not resolve says why.

## 0.3.10 — 2026-12-18

**Changed: password managers**
* A password manager that does not answer is not waited for again: its server could not be
  reached, or its app hangs. Searches and connections skip it at once and go on with the others,
  until it answers. Cernux checks it every 5 minutes while it is unlocked; Retry tries it at once.
* Vaultwarden/Bitwarden: when the server does not answer, the entries come from the last sync
  that worked (the search says so), instead of the whole search failing.
* Shorter waits for a manager that does not answer: Vaultwarden/Bitwarden 30 s (10 s for a sync
  when an earlier one can be used), Passbolt 30 s, KeePassXC 5 s to connect. Questions that wait
  for you (KeePassXC, 1Password) keep their time.

## 0.3.9 — 2026-12-18

**Changed: AI assistants**
* Reading a terminal gives an assistant only what it has not received yet: commands, keys and the
  new "new output" read no longer repeat earlier output. Reading the last lines takes, by default,
  as many lines as the terminal shows (it was 60), and says how many of them are new.
* An output longer than about 30 KB keeps its beginning as well as its end (only the end was kept),
  and says where the part left out is: the assistant can read it while Cernux still keeps it.

## 0.3.8 — 2026-12-17

**New**
* Editing a host shows the password-manager entries found for it: choose the one it logs in with.
  The same list, where a locked manager is unlocked in place, is used for a manual connection's
  "Specific entry".
* Terminal: a short notice says when something was copied (selecting text is enough to copy it), or
  that it could not be.

**Fixed**
* With an entry already chosen for a host, connecting no longer brings up questions about others:
  * KeePassXC with several databases: it also asked about the entries the same address has in the
    other databases. Only the database of the chosen entry is asked now. For entries chosen
    before this version it may ask one last time. Other entries are searched only if the chosen one
    is not found or does not work.
  * Bitwarden, Passbolt or 1Password locked: Cernux asks for what that manager needs and connects
    with the chosen entry, instead of searching the other managers and asking you to choose again.
* KeePassXC: refusing access no longer makes it ask again for each way the address can be written.

**Changed: Linux**
* The AppImage carries the libraries with Ubuntu's latest updates, and the programs that make it are
  checked against known checksums (they were only downloaded over HTTPS).

## 0.3.7 — 2026-12-16

The result of a full review of Cernux 0.3.6.

**Fixed: SFTP**
* Downloads no longer fail on slow connections (below about 400 KB/s).
* A folder with a pipe, a socket, a device, a broken link or an unreadable file is copied: those
  items are skipped and listed. A folder that stops answering half-way is reported as an error, not
  taken as complete.
* Names that are not valid UTF-8 can be copied, opened, renamed and deleted.
* Copying over a link on the server writes to the file it points to; the link stays.
* Windows: network folders and mapped drives work, and files with long paths can be renamed.
* Windows and macOS: copying names that differ only in capitals asks first.
* × stops a transfer from its first moment, and a failed delete says so.
* A refresh or a finished transfer keeps the selection, and a slow folder you already left is no
  longer shown over the new one.

**Fixed: connecting**
* A server that accepts the connection and then says nothing, or an SSH agent that does not answer,
  no longer leaves Cernux connecting for ever.
* Servers that ask for a password and then a key are supported, and when only the second step fails
  Cernux says that, instead of calling the password or the key rejected.
* Become root: the root prompt stays visible on servers whose shell shows each command in the window
  title.
* A password saved both in a password manager and in Cernux keeps its copy in Cernux when you
  change something else in the connection, and saving a password also keeps its user name.
* Another connection can be opened while the first one is still becoming root.

**Fixed: lists and password managers**
* Proxmox VE: a new guest no longer gets the last address of a deleted one with the same number, nor
  a stopped guest an address another one has now.
* Zabbix: when one of the chosen host groups no longer exists, Cernux says which and changes nothing
  (its hosts looked removed).
* Bitwarden: a remembered master password that was rejected is also deleted from Cernux's data.
* KeePassXC: refusing a request late, after its connection was cancelled, no longer counts for the
  next server.
* Removing a password manager also clears what still pointed to it.
* An import can be stopped, and files dropped meanwhile wait for it.

**Fixed: terminal**
* After a lot of output, or after moving a tab to another window, the mouse and the arrow keys work
  again in tmux, vim, less and similar programs, which are drawn whole.
* Leaving vim or less after moving a tab to another window shows what was in the terminal before.
* Emoji take the room the server counts for them, so editing a command that has them no longer
  draws the cursor in the wrong place.
* Text is always readable over coloured backgrounds (mc, the tmux bar, some folders in `ls`), which
  was hard to read in the light themes.
* The server is always told the size of a terminal that opens at exactly 80 × 24.
* Esc in a dialog over the terminal only closes it: the key was also sent to the server.

**New: terminal**
* Pasting several lines into a shell that would run each one at once (older ones, without bracketed
  paste) asks first and shows them. Editors and current shells are not affected.
* What a session showed is wiped from memory when it closes.

**Changed: AI assistants**
* When an assistant's terminal is in a shell that one of its commands started (`ssh` to another
  server, for example), the approval bar says that the command may run elsewhere and shows the
  prompt.
* An assistant's terminal shows only the commands it runs, without Cernux's own code before them.
* Those commands now run as if typed by hand: `$?`, `declare`, `set --`, `return` and `exec` behave
  as usual, very long commands work in every supported shell, and a command is seen to end also
  when the prompt shows a clock or another shell takes over.

**Fixed: AI assistants**
* A command is not typed into a program that an assistant left open in its terminal: it is told to
  leave the program first.
* On a server still on "Ask me", an assistant is told the account only once you authorize it (the
  tab's name gave it away).
* Settings changed for a host apply at once, also after you refused an assistant there.
* A question is only shown if there is time left to answer it, and commands are always shown left to
  right.

**Fixed: windows and settings**
* Windows come back on the right monitor when monitors use different scales.
* Linux and macOS: signing out or shutting down ends transfers and deletes the password manager
  programs' data, as on Windows.
* Editors save only what you changed, so a window left open cannot bring back an older setting.
* The search also looks inside folded groups and in list names.
* Locking answers No to any question that was open.
* Windows: Ctrl+Shift+V pastes once. The main button is readable in the Dark and Mint themes.

## 0.3.6 — 2026-12-15

**Fixed**
* Windows: Cernux could hold back a shutdown, restart or sign-out ("This app is preventing
  shutdown") while it locked the password managers and closed the connections. It now finishes
  within about 2 seconds: keys are wiped and the Bitwarden, 1Password and Passbolt programs' data is
  deleted as before, without starting those programs.

## 0.3.5 — 2026-12-13

**Changed**
* A cleaner logo and app icon: the same stag, antlers and eyes, now drawn with one line weight,
  without the dots at the tips and with more room around it (DECISIONS D46). Installers and
  shortcuts use it too.
* A calmer interface: the active tab is marked with a line in the theme's colour, the buttons of
  the other tabs stay dimmed until the pointer is over them, the tab strip's scrollbar only shows
  on hover, scrollbars are rounded, and corners follow one small set of sizes.
* Connect dialog: KeePassXC's note that a refused request also finds nothing is only shown when
  nothing was found.

## 0.3.4 — 2026-12-12

**New**
* SFTP: double-click a file (or press Enter, or right-click › Open) to open it with its usual
  application. A server file is first copied to this computer as a read-only file in a private
  folder (changes are not sent back to the server) and deleted when Cernux closes; files that run
  programs (.exe, .bat, .ps1, .sh, .desktop…) ask first (DECISIONS D45).
* SFTP: right-click › Copy path (Ctrl+Shift+C) copies the full path of the selected items, or of
  the folder shown.

**Fixed**
* Become root: when sudo asked for no password (a NOPASSWD rule, or sudo still remembering the
  password), the root shell's prompt was hidden together with the exchange, so the terminal showed
  an empty line until a key was pressed (since 0.2.4).

**Also**
* Tauri 2.13 (with the GTK 0.19 and WebKitGTK bindings it now uses), Vite 8.4, sha2 0.11.3,
  rustls 0.23.48.

## 0.3.3 — 2026-12-10

**New**
* AI assistants on this computer (Claude Code, Claude Desktop, Cursor, VS Code, Gemini CLI, Codex
  or any MCP client) can work in your SSH sessions through Cernux. Each one runs commands in a tab
  of its own on the same connection and, only if you allow it, reads your tab or types in it
  (always with your approval). Nothing listens until you register an assistant in Settings › AI
  assistants: each one gets its own key and is shown how to set it up; unregistered programs are
  refused. Each host can be set, per assistant, to ask you, to allow it (each command approved by
  you, or without asking) or to forbid it. A host left on "Ask me" asks in a bar above the tab the
  first time; your answer is saved for that host. The tab's Stop and Revoke buttons end it at once
  (DECISIONS D43, docs/integrations/AI_ASSISTANTS.md).
* AI assistants can become root in their own tab, as "Connect as root" does (Cernux types the
  password; the assistant never sees it), always approved by you. They can list the servers saved
  in Cernux and open a connection, as if you had clicked it; on a server still on "Ask me" they see
  only its name, and you are asked before they connect.
* The window flashes in the taskbar when an assistant's bar, a connection's question or the sudo
  password bar waits for you.
* Right-click a list's name in the sidebar › Apply to all in this list: become root (and how),
  the SSH key for key-only servers and what each AI assistant may do, set once for all its hosts
  and manual connections.

**Easier**
* Quick connect: type `user@host:port` (or just the address) in the search and press Enter: the
  saved connection to that address, or a new manual connection filled in from it, connected once
  you save it. A name the search already finds stays an ordinary search.
* Keyboard in the host list: ↓ from the search, ↑/↓ Home/End, Enter connects (or folds a list),
  the menu key or Shift+F10 opens a row's menu, which works with the arrows and Esc.
* A dropped tab connects again in its place: press Enter in it, or right-click the tab › Connect
  again. Right-click a tab also offers Become root (the host's way, as Connect as root), SFTP and
  the connection details.
* A changed server key can be replaced from the warning itself: Cancel stays the default, and the
  saved key is replaced only if the next connection presents exactly the key the warning showed.
* The connect dialog selects the only entry found (still used only when you click Connect) and
  folds the other ways of logging in under "Other way".
* Settings: six tabs instead of nine (Lists holds contexts, lists, sources and known hosts;
  Security holds the master password and backups); a single context is not shown as such;
  General saves as you change it.
* First steps on the empty screen: a password manager (KeePassXC, bw, op or passbolt found on
  this computer is pointed out), your servers, a first connection. When KeePassXC finds no entry,
  the connect dialog shows the `ssh://<address>` to give it, with Copy.
* SFTP transfers still moving data finish before the inactivity lock (at most 8 hours; a stalled
  one does not count). Locking by hand still stops them.

**Faster**
* A terminal flooded with output no longer slows the others on the same connection: reading from
  the server never waits for a view; a view that falls behind skips to the end of the output once
  it caught up (the rest stays in its scrollback).
* Output is shown in fewer, larger pieces, and the memory of each terminal stays at its limit;
  reopening a tab replays only what the terminal keeps.
* Terminals are drawn with the graphics card (WebGL), falling back to the usual drawing when it
  is not available; Settings › General can turn it off.
* Fewer writes of the vault per connection; a big SFTP copy of small files sends fewer progress
  updates.

**Fixed** (two external read-only security reviews)
* sudo: the password saved in Cernux for a manual connection is typed only for that connection's
  own server and account.
* Proxmox VE / Zabbix: a confirmed certificate is the only one accepted for that server; another
  one is refused even when a trusted authority issued it. A Zabbix error message never shows or
  keeps the API token.
* A saved SSH password is forgotten when its connection moves to another context (the same
  address there can be another machine). A context still used by a manual connection can no
  longer be deleted.
* A manual connection that remembers the password-manager entry that worked keeps its list and
  its sudo setting.
* Locking hides everything at once; slow password managers or connections no longer keep the
  windows visible. SFTP sessions and transfers are all stopped, even when one is slow to close.
  Terminal and SFTP windows keep Cernux unlocked only while they have the focus.
* SFTP: replacing a file on a server without atomic rename could lose the original if the final
  rename failed; downloads stop if a local folder is swapped for a link during the transfer;
  "don't replace" is atomic on macOS too; a slow listing no longer replaces the folder you went to
  meanwhile.
* "Missing" hosts: only the host's own lists count (the same address in another client's list is
  another machine).
* Importing a huge file that repeats one address no longer uses gigabytes of memory.
* Secrets are serialized into buffers of exactly the right size (no unwiped copies freed).
* Settings changed in two windows no longer undo each other.
* Windows: the home folder is the user's profile (not a HOME set by Git); the first steps find the
  Bitwarden CLI where its connector does (npm's bw.cmd included).
* A terminal size the server did not get is sent again; a channel the server refuses says why
  (for example its MaxSessions limit).
* serde_json 1.0.157 (RUSTSEC-2026-0649, -0650, -0659: among them a stack overflow when parsing
  deeply nested JSON, which Zabbix, Proxmox VE or an assistant's client could send) and p521
  0.14.1 (RUSTSEC-2026-0662, signing APIs Cernux does not use); serde 1.0.230 and ecdsa 0.17.1
  (the previous versions were yanked).

## 0.2.4 — 2026-12-07

**New**
* "Become root": when sudo asks for a password that is not the login password (for example
  root's, with `Defaults rootpw`), a bar above the terminal says whose password sudo wants and
  offers "Choose an entry…" from your password managers. Once the root shell opens, Cernux offers
  to remember that entry for the host; next time it is typed once, automatically. The host editor
  shows it and can forget it (DECISIONS D42).
* The login password is typed into sudo's prompt only when sudo asks for the login user's own
  password, and never again on a host where sudo rejected it ("Try it again" in the host editor).
  A remembered entry that sudo rejects is forgotten.
* "Update and restart" says what it closes: SSH sessions, running SFTP transfers, other windows
  and open dialogs.

**Fixed**
* "No longer in …" after a sync is reported once per host, not after every sync.
* Deleting a list or a Zabbix / Proxmox VE source deletes its API token from the vault (tokens
  left behind by older versions are removed too).
* Updates on Windows: a failed check was retried every 10 seconds during the first hours after
  boot instead of every hour; an installer that cannot start (policy, antivirus) no longer leaves
  an invisible Cernux: it starts again and says why.
* Updates on macOS: a copy that does not run from an application bundle (built from source) no
  longer replaces its folder; it only shows the link.
* Update notes cover every version since the last published one; deb/rpm failures say what went
  wrong and how to install by hand.
* "Become root" inside tmux or screen no longer claims a root shell it cannot confirm, and login
  messages printed late are no longer hidden.
* Proxmox VE: a guest that is still listed but shows no address now (stopped with DHCP, agent
  not answering) keeps its last known address; guests of offline nodes are not asked; one failing
  guest no longer fails the whole sync; a sync stops after 10 minutes.
* Zabbix and Proxmox VE: a server that suddenly lists no hosts changes nothing and reports a
  problem; a running sync stops when Cernux locks; names from the server are cleaned; after
  changing the address, token ID or certificate, the editor asks for the token again; tokens
  with spaces or invisible characters are refused when saved.
* Passbolt: a CA certificate file in DER format works (the CLI only reads PEM).
* Host names typed in the host editor are kept as typed.

**Security**
* The main window gets only the Tauri permissions it uses instead of `core:default`.
* Release workflow: the signing job accepts exactly the four build artifacts and hands the
  checksums of every published file to the publishing job; the third-party SBOM step runs only
  after signing; a version that is not higher than the latest release is refused; a re-run
  replaces all files of the draft. `SHA256SUMS.txt` lines no longer carry the `*` marker.
* SECURITY.md and the threat model say that `latest.json` itself is not signed (the packages
  are), and what that allows: withholding updates, not installing anything.

## 0.2.3 — 2026-12-02

**Changed**
* "Connect as root" uses the remembered credential and the method saved for the host, like
  "Connect": the dialog only opens the first time.
* No password choice for "become root" any more: if sudo asks, the login password is typed once
  into sudo's own prompt; if there is none, or sudo rejects it, you type it in the terminal.
  "Ask me" and "no password" (0.2.2) now work like this, and a vault that 0.2.2 saved with them
  opens again in 0.2.1 or older once this version has saved it (DECISIONS D41).

## 0.2.2 — 2026-12-02

**Fixed**
* "Become root" failed on servers where sudo needs no password only for a shell or for `su`
  (rules such as `NOPASSWD: /bin/bash` or `NOPASSWD: /usr/bin/su -`): Cernux first ran
  `sudo true`, which asked for a password and sent it. It now types exactly the command you
  chose. Also tested with sudo-rs (Ubuntu 25.10 and later).

**New**
* Choose how to become root, per host, connection or in the connect dialog: `sudo -i`,
  `sudo -s`, `sudo su -` or `su -` (root's password, typed by you), and the password: automatic
  (the login credential's), ask me, or no password (nothing is ever sent). A password is still
  sent only to sudo's own one-time prompt, once (DECISIONS D41).
* The ROOT badge disappears when you leave the root shell, and appears when you open it by
  typing the password yourself. When sudo refuses, the reason is shown.

**Changed**
* Fewer hints in the interface: obvious tips (arrow keys in confirmations, Esc, drag to resize,
  mouse buttons, the long SFTP shortcut list) are gone; tooltips of icon-only buttons are
  shorter.

## 0.2.1 — 2026-12-02

**Fixed**
* "Separate windows" could open the same terminal in two windows when it was turned on right
  after a window had been re-attached as a tab. A terminal now always has at most one window.

## 0.2.0 — 2026-12-01
The first public release, at https://github.com/cernux/cernux and https://cernux.github.io.

**New: your servers from Zabbix and Proxmox VE** (Settings › Sources, DECISIONS D38)
* Zabbix (5.4 or later): monitored hosts with the address of their main interface, optionally
  only some host groups. Tested against real Zabbix 7.0 and 6.0 servers.
* Proxmox VE: virtual machines and containers with their IP address (QEMU guest agent, container
  interfaces, or the static address in their configuration), optionally only some tags or a pool.
* Each source feeds a sidebar list and stays in sync on the schedule you choose. Hosts get their
  name from the source; hosts that disappear are marked for review, never deleted.
* Read-only API tokens, encrypted with everything else, sent only to their server. Self-signed
  certificates (a fresh Proxmox install) are trusted only after you compare and confirm their
  fingerprint, like an SSH server key; a certificate that changes is refused.

**New password managers** (DECISIONS D39)
* 1Password, through the official `op` CLI and the 1Password app, which asks you to approve
  Cernux. Cernux never sees your 1Password password.
* Passbolt, through the official `passbolt` CLI: your passphrase is asked when needed, kept in
  memory until Cernux locks, and never stored. Accounts with MFA are not supported yet.

**New: updates from inside the app** (DECISIONS D40)
* Shortly after you unlock it, and then once a day, Cernux asks GitHub whether there is a newer
  version (Settings › General, on by default; nothing about you is sent). A card at the bottom of the list shows it, with the
  release notes.
* "Update and restart" downloads it, checks its signature, closes the SSH sessions and opens the
  new version: Windows (setup.exe or MSI), macOS, Linux AppImage, and .deb/.rpm through your
  system's administrator prompt (pkexec). Nothing is installed without your click.
* Releases are no longer marked as pre-releases (the update check reads the latest release).

**Everything else**
* Settings › "Source files" is now "Sources" (files and servers together).
* A host's name from its source shows before the title of its password-manager entry.
* New terminal windows open with the terminal's background colour (no white flash while they
  load, also on Windows).
* Documentation rewritten to be easier to read, with a guide per integration.
* **Licence: GPL-3.0-or-later** (was Apache-2.0, never published; DECISIONS D37). Settings →
  About shows the copyright, licence and source location, and the full licence text.
* Outside code contributions are not accepted for now; issues are welcome (`CONTRIBUTING.md`).
* curve25519-dalek 5.1.0 (RUSTSEC-2026-0620, AVX-512 backend bug: Cernux builds never enable
  that backend, but builds from source with `-C target-cpu=native` on an AVX-512 CPU could). The
  4.1.3 copy used by crypto_box (KeePassXC) has no fix and is not affected (stable toolchain,
  X25519 only): accepted in `src-tauri/.cargo/audit.toml`;
  sha2 back to 0.11.1 (0.11.2 was yanked).
* CI on GitHub for the first time: Windows unit tests now start (the Common Controls manifest is
  embedded by the linker into every Windows binary, tests included); the SSH integration tests
  build one public key without `ssh-keygen` (OpenSSH 8.9 cannot read ed25519 PKCS#8); the GUI
  tests use a 1280x800 virtual screen as locally.
* Demo recorder (`scripts/record-demo.sh`, `tests/demo/`): drives the app against fictitious
  hosts and a real KeePassXC 2.7.4 in disposable containers without network, and makes the
  website's screenshots and video. It is also the first validation of the KeePassXC connector
  against the real application (Linux).

## 0.1.40 — 2026-11-29
* Terminal search no longer copies the match to the clipboard when the terminal was clicked just
  before opening it (found by the GUI tests of 0.1.39; no 0.1.39 installer was handed out).

## 0.1.39 — 2026-11-29
Full security, bug and performance audit; everything found was fixed (D36).

**Security and passwords**
* Restoring a backup *without credentials* no longer deletes the passwords saved in Cernux, and
  never attaches the current Bitwarden API key / master password to a different server or `bw`
  program named in the backup.
* Stored credentials stay with what they belong to: changing a Bitwarden server, CA certificate
  setting or `bw` executable (or a KeePass socket) forgets the API key, remembered master
  password or pairing (the editor says so before saving); changing a connection's address, port
  or user — or switching it to an auth that never sends a password — forgets its saved password.
  A password typed in the editor is only saved when the chosen auth uses it.
* A server can no longer keep Cernux unlocked: terminal input does not count as activity (the
  terminal answers some server queries by itself); real keys and clicks do.
* sudo: your keys are held back while Cernux answers the sudo prompt (Ctrl+C still cancels), and
  the password is only sent if that prompt is still waiting — never typed into the shell after a
  cancel or timeout.
* Re-attaching a terminal no longer re-sends the terminal's answers to old queries in the
  scrollback (they could reach the program now running, e.g. vim).
* Bitwarden: plain `http://` only for real loopback addresses (`127.x.example` was accepted); the
  remembered master password is only forgotten when Bitwarden rejects it (not when offline);
  Windows: `bw` runs in its private folder and the whole process tree is ended on timeout.
* Locking stops password managers at once (no new unlock from work still running), waits for
  them in parallel and can no longer hang on a stalled server; lock and unlock can no longer
  interleave.
* KeePassXC: the process behind the socket / named pipe must run as you; Windows endpoint
  overrides must be local pipes. Entries without a password are refused.
* Master-password checks for backups and password changes get the same increasing delay as the
  unlock screen. Inactivity lock limits from a crafted file are clamped.
* No core dumps (they would contain decrypted data); fewer plaintext copies left in memory.
* Reset really overwrites the vault file before deleting it.

**Bugs**
* An empty Bitvise `.tlp` source file crashed the app (again after every unlock).
* Terminal search (Ctrl+Shift+F) failed whenever it found something; it now shows "n of m" and
  no longer overwrites the clipboard.
* Closing a session, locking or quitting could hang forever on a server that stopped reading.
* SFTP: a cancelled or failed "Replace" no longer destroys the original file (copies go to a
  temporary name first); partial files are always removed; downloads never write through local
  links; local rename never replaces a different file (e.g. `a.txt` → `A.txt`); more Windows
  device names refused (COM¹, CONIN$...); the overwrite question says what happens to folders.
* Cancelling while credentials are searched no longer connects anyway.
* The "Save the password?" question could not be closed after it expired.
* Host keys: a server that adds a newer key type no longer looks "changed"; two first
  connections to the same new server can no longer silently replace each other's key.
* Source files in error were re-read (and an error shown) every 15 s.
* Many smaller fixes: Esc closes only the top dialog, Enter in keyboard-interactive prompts goes
  to the next field, queued dialogs keep what you typed, retrying a failed save no longer
  duplicates a connection, Ctrl+PageUp/PageDown reach programs in detached windows, pastes over
  1 MiB are sent in parts, IPv6 sorting, window positions for many hosts.

**Performance**
* Terminal output has flow control (a huge `cat` no longer fills memory and freezes the window);
  binary output is decoded in linear time.
* The host list and SFTP lists only recompute what changed; xterm.js loads only in windows with a
  terminal (smaller, faster dialog and SFTP windows).
* Interface-only changes (collapsed groups, SFTP folders) are written together a few seconds
  later instead of re-encrypting the vault on every click; vault writes, key decryption and file
  walks no longer block other work.

**Dependencies and build**
* One generation of the RustCrypto crates, `getrandom` instead of `rand`, only the tokio
  features used, no SSH compression code, Tauri without dynamic capabilities (14 fewer crates).
  Vault and backup files of 0.1.38 are pinned by tests.
* Release builds unwind on panic: one failing task no longer closes every session.
* CI/release hardening (pinned actions, least-privilege release job, no caches in releases,
  `--locked` builds, Dependabot, weekly audits) and third-party licence notices shipped with the
  app.

## 0.1.38 — 2026-11-29
* The name in the empty terminal area is written in capitals, like the CERNUX wordmark.

## 0.1.37 — 2026-11-29
* **SSH Client is now Cernux** — *Where hosts meet credentials.* The name comes from Cernunnos,
  the antlered figure of Celtic mythology, and Unix. New logo (a geometric deer: the left antler
  stands for your host sources, the right one for your password managers, meeting in the head)
  and the official "Celtic green" palette (D35).
* Your data moves with you: on the first start, Cernux copies the encrypted data and window
  positions of SSH Client (same master password). SSH Client's folder is left unchanged and can
  be removed after uninstalling it. Interface preferences (theme, scale, terminal font, OSC 52)
  start from their defaults once. Cernux installs next to SSH Client: uninstall SSH Client
  yourself (its "delete application data" option does not touch Cernux's data).
* The logo and the app icon follow the theme: on the setup/unlock screens, the empty terminal
  area and Settings → About inside the app, and the window, taskbar and tray icons on Windows and
  Linux (X11) and the Dock icon on macOS — changed immediately, without restarting. Small icons
  (16-32 px) use slightly thicker strokes so both antlers stay visible. Installers, shortcuts
  and the macOS menu bar (monochrome) keep the official icon.
* New theme **Cernux (official, Celtic green)**, the default when the system prefers dark.
* Installers in the official identity: new icons, NSIS installer side and header images (and
  for the MSI built in CI). New backups are saved as `.cernuxbak`; `.sshcbak` backups made by
  SSH Client can still be restored.

## 0.1.36 — 2026-11-29
* Manual connections can save a password (D34, owner decision — deviation from spec 7.2):
  after a typed password works, SSH Client asks where to save it: in a password manager (a new
  entry is created in KeePassXC / KeePass / Bitwarden and the connection uses it), in SSH Client
  (encrypted with the master password), in both (SSH Client's copy is used when the manager is
  not available), "Not now", or "Never for this connection". Without a password manager the choice
  is SSH Client. New authentication "Password saved in SSH Client" in the connection editor (set
  or forget it there). Saved passwords are left out of backups made without credentials.
* Servers that require a key AND a password (`AuthenticationMethods publickey,password`): after
  the key is accepted, the password comes from the entry chosen with the key, else the password
  saved in SSH Client, else it is asked. Integration test with such a server.
* SFTP rename in place selects the whole name, extension included.

## 0.1.35 — 2026-11-29
* Fix: in the "separate windows" mode, windows opened one after another could land exactly on top
  of the previous one (the fallback position restarted at the same corner every time, and windows
  the app had arranged were treated as if you had placed them, so there was never free space).
  Now windows placed by the app make room when a new one opens (windows you moved or resized
  yourself keep their place); more free space is searched (denser grid, other monitors); a
  window never starts where another one starts; one arrangement at a time.
* SFTP: Delete on the server asks and deletes (there is no recycle bin there); on this computer
  Delete moves to the Recycle Bin / Trash and Shift+Delete deletes permanently (after asking).
* SFTP: rename in place with F2 or Ctrl+R (Windows style: the name before the extension is
  selected; Enter or leaving the field saves, Esc cancels), on both sides.
* SFTP: right-click menu (Open, Copy to the other side, Rename, Delete, New folder, Refresh) on an
  item or the empty area, on both sides (new folders on this computer too); the New folder /
  Rename / Delete buttons are gone.
* SFTP: back / forward through the folders visited on each side: the mouse's side buttons (on the
  side under the pointer) or ◀ ▶ at the top of each side.
* SFTP: × on each recent folder to remove it (or Delete in the list).
* SFTP in a narrow window: the sides shrink (fields narrow, titles cut with "…") and below 720 px
  they stack; no more horizontal scroll cutting off the left side.
* Confirmations: ← → ↑ ↓ or Tab choose the button, Enter confirms the selected one, Esc cancels;
  irreversible actions (delete on the server, delete permanently, remove…) start on Cancel.
* Settings: "Security" and "About" are separate tabs; the fonts credit left About (the font
  licences are still included in the application).

## 0.1.34 — 2026-11-29
* "Separate windows" mode arranges the windows over the screen(s) (D33): windows with a
  remembered place keep it; the others (and windows on top of another, e.g. the same host twice)
  go to free places of a grid next to the list, which sits at the left of its monitor at full
  height. The grid depends on the number of windows and on each monitor's size and shape (side by
  side on wide and ultrawide monitors, rows on portrait ones, never below about 80 × 20
  characters); with several monitors the main window's monitor is filled first up to a
  comfortable number for its size, then the others from left to right, then all get denser;
  beyond that, cascade. New "Organize windows" button (only in that mode) re-tiles everything.
  On Windows the invisible window borders are compensated so the windows touch.
* Narrow sidebar window: notifications appear above the bottom buttons instead of covering them;
  the buttons share the width.

## 0.1.33 — 2026-11-29
* SFTP keyboard: ↑/↓ move through the files (Shift extends the selection), Home/End/PgUp/PgDn,
  ←/→ or Tab change side, Enter opens a folder, Backspace goes up, Ctrl+A selects all, and
  Shift+→ / Shift+← copy the selection to the other side (in the arrow's direction; asks only
  before replacing). The shortcuts are shown at the bottom of the window.
* SFTP recent folders (max 10 per side and host, encrypted vault): Ctrl+↓ / Ctrl+↑ — hold Ctrl,
  press the arrow to choose, release to open (or the clock button next to the path). Only folders
  worked in are kept (a file selected, files copied from/to it, its path typed, something
  created/renamed/deleted in it), not every folder passed through.
* SFTP transfers: all listed at the bottom with progress; up to 2 run at the same time and the
  others wait in the queue; × cancels a running transfer (the file being copied is deleted, never
  left half done), removes a waiting one, or clears a finished one.
* SFTP filter: besides plain text, `*` and `?` wildcards (`*cli*`, `*.log`, `cli?.txt`) and
  regular expressions between slashes (`/^cli.*\.log$/`); an invalid expression is shown.

## 0.1.32 — 2026-11-28
* Tabs of the same host keep their number: with (1) (2) (3) (4) open, closing (3) leaves
  (1) (2) (4); the next one opened takes the lowest free number.
* Reordering tabs is animated: the dragged tab is lifted and follows the mouse, the others slide
  to their new place.
* Scrollbars: the terminal's was 14 px wide, nearly invisible (light themes) and faded out when
  the mouse stopped. All scrollbars in the app (terminals, lists, dialogs, SFTP) are now the same:
  8 px, rounded, a subtle track and a lighter bar in the theme's colours, no arrows, lighter on
  hover; the terminal's stays visible while there is scrollback (it also shows search matches).
* Detached terminal windows: on Windows and Linux (X11), drag the window by its own title bar
  onto the main window's tabs to put it back as a tab at that place (the tab bar is highlighted
  while you are over it); the floating re-attach handle is gone there. Where this cannot be
  detected (Wayland, macOS) the handle stays. New SFTP button in detached windows (files over the
  same connection, no new login).

## 0.1.31 — 2026-11-28
* Terminal fonts (Settings > General, with a preview): Cascadia Mono (default), JetBrains Mono,
  Fira Code, Source Code Pro, Maple Mono, or the system font. Chosen from usage data (Google
  Fonts popularity, GitHub stars, editor/terminal defaults; D30) and checked for the characters
  terminals draw borders with; bundled with the app (544 KB, SIL OFL 1.1), so they look the same
  on every computer. Applies to open terminals in every window. Fira Code, JetBrains Mono and
  Maple Mono show ligatures (e.g. `=>` as one symbol); Cascadia Mono and Source Code Pro do not.

## 0.1.30 — 2026-11-28
* Window positions and sizes are remembered between sessions (D29): the main window in each
  layout (tabs / "separate windows" sidebar), terminal windows per host and per mode, Settings,
  Import, the editors and SFTP windows (per host). A second window of the same host opens a little
  offset; a remembered place on a screen that is no longer connected is not used. The main window
  appears where it was already on the lock screen.
* SFTP window: the folders shown on each side are remembered per host (encrypted vault); a filter
  per side (typing letters while a side is selected starts it, Enter opens the first folder, Esc
  clears; hidden items are unselected so actions never touch them); column header with
  resizable Size / Modified columns (drag the separators, double-click resets; remembered on this
  computer).
* The right-click menu always fits inside the window (in the narrow "separate windows" layout it
  was cut off at the window's edge); notifications fit narrow windows too.
* Two new themes: Mint (light green) and Ember (dark red) — 11 themes.
* GUI tests (24 steps): SFTP filter / columns / remembered folders, context menu in the narrow
  window, window positions and SFTP folders after a restart.

## 0.1.29 — 2026-11-28
* Security: pasted text can no longer run hidden commands. The terminal engine passed escape
  sequences in clipboard text through, so text ending the "bracketed paste" early
  (`ESC[201~`) made the shell run the rest as if typed (e.g. text swapped by a web page, or put
  in the clipboard by a server through OSC 52). Control characters are now removed from every
  paste (Ctrl+Shift+V, right click, Shift+Insert / middle click) and from OSC 52 copies; text,
  tabs and line breaks are kept. GUI test reproduces the attack (it ran on 0.1.28).
* The OSC 52 bar ("Copy / Always allow") shows the text that would be copied.
* Smoother tab dragging with large host lists: the window is no longer redrawn on every mouse
  move while a tab is dragged out (3000 hosts: 22 → 17 ms per frame in the test environment).
* GUI tests: paste injection, optional measurements (`E2E_PERF=1`: memory per window, window
  opening times, frame time while dragging with 3000 hosts).

## 0.1.28 — 2026-11-28
* "Separate windows" mode (new button at the bottom of the sidebar): every open tab becomes its
  own window and the main window shrinks to the sidebar; new terminals always open in a window.
  Clicking the button again brings the windows back as tabs. Remembered across restarts (D28).
  The lock screen keeps the normal size.
* Settings, Import hosts, Edit host and New/Edit manual connection open as normal windows
  instead of overlays in the main window (one window per item; opening it again brings it to the
  front; files dropped on the main window go to the Import window). Connection prompts (server
  key, password, choose entry), confirmations and connection details stay in the window where
  they were triggered (D28).
* Sidebar dots also show connections open in separate windows.
* Terminal fits its frame: no more dark border and uncovered strip around the terminal (a CSS
  class clash with xterm.js added padding and showed xterm's black background); the active tab
  now flows into the terminal.
* Five new themes: Sepia (warm light), Graphite (neutral grey), Ocean (dark teal), Forest (dark
  green) and Plum (dark purple), each with matching terminal colours (9 themes in total).
* Tabs can be dragged: along the tab bar to reorder; away from it (below the tab bar or out of
  the window) to open the tab in its own window where it is dropped. In a detached window, drag
  the re-attach handle onto the main window to put the tab back at that place (a click still
  re-attaches). "web01 (2)" keeps its number when tabs are reordered.
* Copy in programs that handle the mouse themselves (e.g. tmux, vim, mc): their copy
  request (OSC 52) now asks "Copy / Always allow" (D26); "Always allow" can be changed in
  Settings > General. Reading the clipboard is never allowed. Holding Shift (Option on macOS)
  while selecting uses the terminal's own selection.
* Inventories can be renamed by clicking their pill in Settings > Contexts (Enter saves, Esc
  cancels).
* Collapsed sidebar groups are saved in the encrypted vault (immediately written, part of
  backups) instead of the WebView's storage, which may not be written when the app quits right
  after a change (D27). Checked by a GUI test that restarts the app.
* GUI tests (21 steps): terminal frame, OSC 52 permission, tab reorder and drag-out/re-attach,
  separate windows mode (also after a restart), dialog windows (single instance), inventory
  rename, collapsed groups after a restart; screenshots in every theme (`E2E_SHOTS=1`).
* Fix (found by the GUI tests): the terminal font size changed in the Settings window now also
  applies to terminals in other windows.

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
