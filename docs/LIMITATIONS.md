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
| **In-app updates** | Before the first public release they could only be tried against a simulated Releases page: the check and the notice (automated GUI test), and one real AppImage update signed with a test key. The first real updates on Windows, macOS, .deb and .rpm will be 0.2.0 → 0.2.1. |
| **SSH on Windows and macOS** | The automated SSH tests (against a real OpenSSH server) run on Linux; the CI runs the unit tests on Windows at every change and on macOS every week and before each release. Windows is used every day against real servers. |

What *was* tested for real: KeePassXC 2.7 on Linux, Vaultwarden on Windows (daily use), Zabbix
7.0 and 6.0 servers, OpenSSH servers, and the whole app through 31 automated GUI steps on Linux.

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
  static cloud-init address can be read.

## Security

* Wiping secrets from memory is best effort: Rust libraries, the operating system and the WebView
  may keep copies Cernux cannot erase. The SSH password is handed to the SSH library as a string
  it does not wipe.
* While a password manager's program runs (`bw`, `op`, `passbolt`), other programs of the same user
  (or an administrator) could read what is in its environment, for example Bitwarden's session
  key. That is why Cernux gives secrets on standard input whenever the program allows it.
* `bw` keeps its tokens and an encrypted copy of the vault in Cernux's private folder while Cernux
  is unlocked. After a crash they stay there until the next start, when they are deleted.
* Cernux locks after inactivity, measured by your keys and clicks in its windows. Background work
  (syncing sources, terminal output, an SFTP transfer) does not keep it unlocked, so a long
  transfer with nobody at the keyboard is stopped by the inactivity lock.
* Detecting that the computer went to sleep relies on the system clock (reliable on Linux and
  macOS, best effort on Windows). Cernux does not follow the system's screen lock yet.
* The installers are **not code-signed yet**: Windows SmartScreen and macOS Gatekeeper warn the
  first time.
* Ctrl+Shift+P types a password into the prompt shown on the last terminal line. Cernux shows you
  which prompt it detected: check it (for example a nested `ssh` asking for another server's
  password).
* Files downloaded with SFTP do not get Windows' "downloaded from the Internet" mark.
* Updating a .deb or .rpm installation from inside Cernux needs `pkexec` (polkit, present on the
  usual desktops). Without it, install the new version with your package manager.

## SSH and the terminal

* Not supported: agent forwarding, port forwarding, X11 forwarding, SSH certificates (host
  certificates are trusted by their key, not checked against a CA), hardware/FIDO keys (`sk-*`),
  and PKCS#8 keys encrypted with old schemes (PKCS#12 PBE, PBES1). Convert such keys with
  `ssh-keygen -p -f <key>`.
* "Become root" types the chosen command (`sudo -i`, `sudo -s`, `sudo su -` or `su -`) followed
  by `; printf …` in the shell (D41). It needs a shell where `;` and `printf` work (bash, zsh, sh,
  dash, fish, tcsh). The root shell is recognised by its prompt: inside tmux/screen, or with a
  root prompt that ends with `:` or `?`, the ROOT badge may be missing or not cleared on exit.
* `su -` asks for root's password with a generic prompt that Cernux never answers: you type it
  (Ctrl+Shift+P types it from a password manager).
* Ctrl+Shift+P only recognises prompts that end with `:`; anything else is refused (nothing is
  typed).
* SFTP is deliberately simple: no resuming interrupted transfers, no permission editing, one
  transfer at a time per window, no server-to-server copy. Remote symbolic links are not
  followed (they are skipped and listed).

## Everything else

* English only for now (the translation support is in place).
* On Linux the tray icon uses AppIndicator. GNOME shows it only with the "AppIndicator and
  KStatusNotifierItem Support" extension (installed by default on Ubuntu); without it, open the
  hidden window by starting Cernux again.
* macOS installers can only be built on macOS (the CI does it).
* Not on the roadmap yet but possible later: HashiCorp Vault, Azure Key Vault, AWS Secrets
  Manager, KeePassRPC, SSH certificates.
