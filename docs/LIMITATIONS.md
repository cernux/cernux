# What Cernux does not do (yet)

An honest list of what is missing, what was not tested for real, and what you should know
before relying on Cernux. If something here bothers you, please open an issue.

## Not tested against the real thing yet

| | How far it was tested |
|---|---|
| **Proxmox VE** | Only against a simulated API. The real API is well documented, but please report how it works. |
| **1Password** | Only against a simulated `op` CLI. |
| **Passbolt** | Only against a simulated `passbolt` CLI. Accounts with MFA are not supported. |
| **KeePass 2 + KeePassNatMsg** | Only against a simulated plugin. Experimental. |
| **KeePassXC on Windows and macOS** | Tested for real on Linux only. On Windows the name of KeePassXC's named pipe comes from its source code; three variants are tried, and you can set it yourself. |
| **Bitwarden cloud** | Vaultwarden is used every day on Windows; the Bitwarden cloud itself was not tried. |
| **macOS** | Installers are built by the CI, but nobody has run Cernux on a real Mac yet. |
| **In-app updates** | Tried for real on Windows (setup.exe, update to 0.2.3). The AppImage was only tried with an update signed with a test key; macOS, the MSI, .deb and .rpm not yet. When the Windows installer cannot start, Cernux starts again and says why: that path was not tried for real. |
| **AI assistants** | The automated tests drive the whole path (an MCP client's side → `cernux mcp` → Cernux → OpenSSH) on Linux, with three registered assistants (also becoming root), and the GUI test clicks the bars in the real app (Linux); on Windows the named pipe and `cernux mcp`'s standard input/output (it is a windowed program there) are only compiled; not tried yet with the real Claude Code, Claude Desktop, Cursor, VS Code, Gemini CLI or Codex (the setup lines follow their documented MCP configuration). The Claude Desktop extension (`.mcpb`) was not tried at all; on macOS, Gatekeeper may refuse the unsigned program inside it (the configuration file works without it). |
| **SSH on Windows and macOS** | The automated SSH tests (against a real OpenSSH server) run on Linux; the CI runs the unit tests on Windows at every change and on macOS every week and before each release. Windows is used every day against real servers. |

What *was* tested for real: KeePassXC 2.7 on Linux, Vaultwarden on Windows (daily use), Zabbix
7.0 and 6.0 servers, OpenSSH servers, and the whole app through 37 automated GUI steps on Linux.

## Finding the right password

* **KeePassXC only searches URLs.** Put `ssh://<ip>` in the entry's URL (or an extra URL). An IP
  written only in the title or notes cannot be found, and KeePassXC's rules for a bare IP in the
  URL were not checked.
* KeePassXC answers "nothing found" both when there is no match and when you denied access, so
  Cernux never marks such an entry as gone.
* The Bitwarden CLI does not document which fields `--search` looks at. Cernux filters the results
  itself, but an entry whose IP is only in a field the CLI does not search may be missed.

## Hosts

* From files, Cernux keeps **IP addresses only**: no host names from Ansible or SSH config files
  (you can give hosts a name yourself, or use Zabbix or Proxmox VE, which bring their names).
* Files are read into memory as a whole (20 MiB by default, adjustable). An import can be stopped
  between files, not in the middle of one.
* Bitvise `.tlp` files: experimental (the format is not documented); only IP addresses written in
  the profile are found.
* Zabbix and Proxmox VE are reached **directly**: a proxy (`HTTPS_PROXY`) is not used.
* Proxmox VE: a virtual machine's address comes from the QEMU guest agent; without it, only a
  static cloud-init address can be read, or the last address seen while the guest ran.

## Security

* Wiping secrets from memory is best effort: Rust libraries, the operating system and the WebView
  may keep copies Cernux cannot erase. The SSH password is handed to the SSH library as a string
  it does not wipe. The same goes for Zabbix and Proxmox VE API tokens: a sync stopped by the
  lock drops Cernux's copies, not those the HTTP and TLS libraries may have made.
* While a password manager's program runs (`bw`, `op`, `passbolt`), other programs of the same user
  (or an administrator) could read what is in its environment, for example Bitwarden's session
  key. That is why Cernux gives secrets on standard input whenever the program allows it.
* `bw` keeps its tokens and an encrypted copy of the vault in Cernux's private folder while Cernux
  is unlocked. After a crash they stay there until the next start, when they are deleted.
* Cernux locks after inactivity, measured by your keys and clicks in its windows. Background work
  (syncing sources, terminal output) does not keep it unlocked. SFTP transfers that still move data
  are let finish first, for at most 8 hours (Cernux stays unlocked meanwhile); then it locks.
* Detecting that the computer went to sleep relies on the system clock (reliable on Linux and
  macOS, best effort on Windows). Cernux does not follow the system's screen lock yet.
* The macOS app is **not code-signed yet**: Gatekeeper warns the first time. The Windows installers
  are signed since 0.3.16, but SmartScreen may still warn until the certificate is well known.
* Ctrl+Shift+P types a password into the prompt shown on the last terminal line. Cernux shows you
  which prompt it detected: check it (for example a nested `ssh` asking for another server's
  password).
* Files downloaded with SFTP do not get Windows' "downloaded from the Internet" mark (copies of
  server files opened with a double-click do).
* Updating a .deb or .rpm installation from inside Cernux needs `pkexec` (polkit, present on the
  usual desktops). Without it, install the new version with your package manager.

## SSH and the terminal

* Not supported: agent forwarding, remote and dynamic port forwarding (`-R`, `-D`), X11 forwarding, SSH certificates (host
  certificates are trusted by their key, not checked against a CA), hardware/FIDO keys (`sk-*`),
  and PKCS#8 keys encrypted with old schemes (PKCS#12 PBE, PBES1). Convert such keys with
  `ssh-keygen -p -f <key>`.
* Servers that want a password **and** a key work in both orders, except one case: a manual
  connection set to "Private key file" on a server that asks for the password first.
* "Become root" types the chosen command (`sudo -i`, `sudo -s`, `sudo su -` or `su -`) followed
  by `; printf …` in the shell (D41, D42). It needs a shell where `;` and `printf` work (bash,
  zsh, sh, dash, fish, tcsh). Inside tmux or screen started by the login profile, Cernux cannot
  confirm the root shell: it says so and shows no ROOT badge. A root prompt that ends with `:` or
  `?` may not be recognised.
* If a server's login profile opens another SSH session at once (a jump host), "Become root" runs
  on the inner server, and Cernux types the login password there if its sudo asks for a user with
  the same name. Leave "Become root" off for such hosts.
* `su -` asks for root's password with a generic prompt that Cernux never answers: you type it
  (Ctrl+Shift+P types it from a password manager).
* Ctrl+Shift+P only recognises prompts that end with `:`; anything else is refused (nothing is
  typed).
* Tunnels (D52) are local ones only (`ssh -L`), over TCP. A local port is open to every program and
  user of this computer while its tunnel runs, also while Cernux is locked (unless it disconnects on
  lock). A tunnel that starts by itself uses the remembered entry, the saved password or the key; if
  KeePassXC is set to ask for each access, it still asks in its own window.
* "Start Cernux when I sign in" (D52) was tried on Linux only. If you move the program or the AppImage
  afterwards, turn it off and on again.
* An AI assistant's terminal (D43) needs a POSIX shell (bash, zsh, sh, dash, ksh) on the server,
  with nothing such as tmux or screen started at login; otherwise the assistant can only type keys
  and read the screen. Assistants read plain text, not a terminal emulator's screen: full-screen
  programs are approximate. A command's answer waits up to about 45 seconds (longer ones keep running).
* A terminal that connects again by itself (D50) is a new login: what ran in the old one (an
  editor, a long command) ended with it, unless it ran inside tmux or screen on the server.
* SFTP is deliberately simple: no resuming interrupted transfers, no permission editing, at
  most two transfers at once per window (the others wait in a queue), no server-to-server copy. Remote symbolic links are not
  followed, and pipes, sockets and devices have nothing to copy: inside a folder they are skipped
  and listed. Opening a server file opens a read-only copy: changes
  are not sent back to the server (download the file, edit it, upload it again).

## Everything else

* English only for now (the translation support is in place).
* On Linux the tray icon uses AppIndicator. GNOME shows it only with the "AppIndicator and
  KStatusNotifierItem Support" extension (installed by default on Ubuntu); without it, open the
  hidden window by starting Cernux again.
* macOS installers can only be built on macOS (the CI does it).
* Not on the roadmap yet but possible later: HashiCorp Vault, Azure Key Vault, AWS Secrets
  Manager, KeePassRPC, SSH certificates.
