# Support matrix

What runs where, and how sure we are.

✅ tested for real (automated, or used every day) · 🧪 tested against a simulation only ·
🔨 built, not tried · ❔ not checked · ✖ not supported

## Systems

| | Linux x64 | Windows x64 | macOS (Apple silicon / Intel) |
|---|---|---|---|
| Installer | ✅ .deb, .rpm, AppImage | ✅ setup.exe; 🔨 .msi (built by the CI, not tried yet) | 🔨 .dmg, built by the CI, not run on a Mac |
| Master password, lock, import, sources | ✅ unit tests | ✅ unit tests (CI) | ✅ unit tests (CI, weekly and before each release) |
| SSH: password, key, server key, sudo | ✅ automated, against a real OpenSSH | ✅ daily use | ❔ |
| SSH agent | 🔨 `SSH_AUTH_SOCK` | 🔨 OpenSSH agent pipe, then Pageant | 🔨 `SSH_AUTH_SOCK` |
| Keyboard-interactive / MFA prompts | 🔨 | 🔨 | 🔨 |
| Tabs, detached windows, SFTP | ✅ 37 automated GUI steps | ✅ daily use | ❔ |
| Tunnels, start with the computer (D52) | ✅ automated, against a real OpenSSH and in the GUI | 🔨 | 🔨 |
| In-app updates (D40) | 🧪 AppImage: a real update signed with a test key; .deb/.rpm (pkexec) 🔨 | ✅ setup.exe (a real update to 0.2.3); 🔨 MSI | 🔨 .app |

Requirements: Linux with WebKitGTK 4.1 (Ubuntu 22.04+, Debian 12+, Fedora 38+); Windows 10 or 11
with WebView2 (the installer downloads it if missing); macOS 10.15 or later.

## Password managers

| | Linux | Windows | macOS |
|---|---|---|---|
| KeePassXC | ✅ real KeePassXC 2.7.4 | 🧪 named pipe (name from KeePassXC's source) | 🧪 |
| KeePass 2 + KeePassNatMsg | 🧪 | 🧪 | ❔ |
| Bitwarden / Vaultwarden (`bw`) | 🧪 | ✅ Vaultwarden, daily use | 🧪 |
| 1Password (`op`) | 🧪 | 🧪 | 🧪 |
| Passbolt (`passbolt`) | 🧪 | 🧪 | 🧪 |

## Host sources

| | Status |
|---|---|
| Text files and pasted text | ✅ |
| Zabbix 6.0 and 7.0 | ✅ real servers (`scripts/test-sources-integration.sh`) |
| Zabbix 5.4–6.4, 7.2+ | ❔ should work (API tokens exist since 5.4) |
| Proxmox VE 8 / 9 | 🧪 simulated API (unit tests and a GUI test) |

## Not supported

Flatpak and Snap packages (their sandbox blocks the sockets, agents and command-line tools Cernux
talks to).
