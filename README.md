<p align="center">
  <img src="brand/cernux-logo.svg" width="300" alt="Cernux - Where hosts meet credentials.">
</p>

# Cernux

> **Where hosts meet credentials.** An open-source SSH client that discovers hosts from text
> files and retrieves credentials from your existing password managers, without duplicating your
> secrets.

<p align="center">
  <img src="docs/media/cernux-demo.gif" width="720" alt="Click a host, choose the credential found in KeePassXC, trust the server key: connected">
</p>

Website, video and downloads: **https://cernux.github.io**

*Cernux* = **Cernunnos** (the antlered figure of Celtic mythology) + **Unix**. In the logo, the
left antler stands for your host sources and inventories, the right one for your password
managers; they meet in the head: the app. Formerly "SSH Client" (provisional name).

Drop an inventory, a YAML/JSON/CSV file or a log → the IP addresses appear on the left →
click one → choose the credential found in **KeePassXC**, **KeePass 2** (KeePassNatMsg) or
**Bitwarden/Vaultwarden** → you are in an SSH terminal, optionally already `sudo -i`.
Cernux remembers *where* it found a credential, never the server password.

* Desktop app for **Linux, Windows** (macOS builds via CI, not yet verified)
* Free and open source (GPL-3.0-or-later); no account, no telemetry, no cloud, local-first
* Own master password, required at every start; local data encrypted with Argon2id +
  XChaCha20-Poly1305
* Host-key verification before any credential is sent; changed keys block the connection
* Tabs (drag to reorder, or out of the window to detach) and detachable terminal windows
  (sessions survive moving between windows); "separate windows" mode (every terminal in its own
  window, main window = sidebar); window positions remembered; 12 colour themes; 5 bundled terminal fonts
* Logo and app icon (window, taskbar, tray, Dock) in the colours of the chosen theme

> ⚠️ **Status: alpha (0.1.x).** Not security-audited. KeePassXC was verified against a real
> KeePassXC 2.7 on Linux; the other password-manager connectors only against protocol mocks.
> Read [`docs/LIMITATIONS.md`](docs/LIMITATIONS.md) first.

## Quick start
1. Install from the [Releases page](https://github.com/cernux/cernux/releases) (verify
   `SHA256SUMS.txt`), or build from source (`docs/BUILDING.md`).
2. First start: create Cernux's **own** master password (not your KeePass/Bitwarden one).
   Coming from SSH Client? Your data is copied on the first start: unlock with the same master
   password, then uninstall SSH Client.
3. Settings → Password managers: add KeePassXC (enable Browser Integration in KeePassXC, then
   *Pair*) and/or Bitwarden/Vaultwarden (personal API key + `bw` CLI installed).
4. Drag text files onto the window (or *Import*). Only IP addresses are kept; nothing is executed
   or sent anywhere; CIDR ranges are shown but never expanded.
5. Click an IP. The first time, choose which credential to use; next time it connects directly
   if exactly one confirmed credential matches.

Tip: in KeePassXC put `ssh://<ip>` in the entry URL.

## What is stored
| Stored (encrypted) | Never stored |
|---|---|
| hosts, inventories, contexts, settings | SSH and sudo passwords |
| references to password-manager entries | your password managers' master passwords |
| Bitwarden personal API key, KeePass pairing id | private keys, key passphrases |
| Bitwarden master password **only if you opt in** | KeePass master passwords |
| trusted host keys, key-file *paths* | session keys (`BW_SESSION`), terminal output |

## Documentation
* [`docs/PLAN.md`](docs/PLAN.md) – phases, status and acceptance criteria
* [`DECISIONS.md`](DECISIONS.md) – technical decisions and deviations from the spec
* [`SECURITY.md`](SECURITY.md) · [`docs/THREAT_MODEL.md`](docs/THREAT_MODEL.md) · [`docs/VAULT_FORMAT.md`](docs/VAULT_FORMAT.md)
* [`docs/SUPPORT_MATRIX.md`](docs/SUPPORT_MATRIX.md) · [`docs/LIMITATIONS.md`](docs/LIMITATIONS.md)
* Integrations: [`KeePass`](docs/integrations/KEEPASS.md) · [`Bitwarden/Vaultwarden`](docs/integrations/BITWARDEN.md)
* [`docs/BUILDING.md`](docs/BUILDING.md) · [`CONTRIBUTING.md`](CONTRIBUTING.md) · [`CHANGELOG.md`](CHANGELOG.md)
* Brand: [`brand/`](brand/) – official logo, icons, palette and usage rules (DECISIONS D35)

## Keyboard
`Ctrl+Shift+C` copy selection · `Ctrl+Shift+V` paste · right-click a host for more actions.

## Licence
Copyright (C) 2026 The Cernux authors.

Cernux is free software: you can redistribute it and/or modify it under the terms of the GNU
General Public License as published by the Free Software Foundation, either version 3 of the
License, or (at your option) any later version. It is distributed in the hope that it will be
useful, but **without any warranty**; see [`LICENSE`](LICENSE).

Other licensing terms (for example, to include Cernux in a closed-source product) can be agreed
with the copyright holder.

The licence does not cover the name "Cernux" or its logo (`brand/`): modified versions
distributed by others must use a different name and logo.

Not affiliated with KeePass, KeePassXC, Bitwarden or Vaultwarden.
