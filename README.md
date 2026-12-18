<p align="center">
  <img src="brand/cernux-logo.svg" width="300" alt="Cernux - Where hosts meet credentials.">
</p>

# Cernux

**Where hosts meet credentials.** Cernux is a desktop SSH client for people who look after a lot
of servers. It finds your servers in the places you already keep them (infrastructure as code
such as Ansible inventories and Terraform files, Zabbix, Proxmox VE) and takes their
passwords from the password manager you already use
(KeePassXC, Bitwarden, Vaultwarden, 1Password, Passbolt). Nothing is copied into Cernux, and
nothing goes to a cloud.

<p align="center">
  <img src="docs/media/cernux-demo.gif" width="720" alt="Connecting to web01: KeePassXC and Vaultwarden both have a credential for it; pick one, Cernux remembers the choice, trust the server key: connected">
</p>

Website, video and downloads: **https://cernux.github.io**

## How it works

1. **Your servers appear on the left.** Drop an Ansible inventory, Terraform files, a YAML, JSON
   or CSV file, anything with IP addresses. Or connect Cernux to Zabbix or Proxmox VE, and the list
   stays up to date by itself.
2. **Click one.** Cernux asks your password managers which entries belong to that server and shows
   them. You choose; nothing is tried behind your back.
3. **You are in.** The server's key is checked before any password is sent. If you want, Cernux
   becomes root (`sudo -i`, `sudo -s`, `sudo su -` or `su -`) using the same credential.

Cernux remembers *where* it found the credential (which entry, in which manager), never the
password itself.

The name joins **Cernunnos**, the antlered figure of Celtic mythology, and **Unix**. In the logo,
the left antler is where your servers come from, the right one is where their passwords live,
and the head is Cernux, where they meet.

## What you get

* **Hosts from what you already have:** text files of any kind (kept in sync when they change),
  pasted text, Zabbix and Proxmox VE (synced on a schedule; Cernux only reads, so a read-only
  API token is enough).
* **Infrastructure as code stays the source of truth:** import the Ansible inventories, Terraform
  files or `terraform output -json` from your IaC repository, and the host list follows them as
  the code changes (new hosts appear; removed ones are marked for review, never deleted). Cernux
  only reads the IP addresses; nothing in the files is ever run.
* **Credentials from your password manager:** KeePassXC, KeePass 2 (through KeePassNatMsg),
  Bitwarden and Vaultwarden, 1Password, Passbolt. Several at once, limited per context if you
  like (only the client's vault for the client's servers).
* **A terminal you can live in:** tabs you can drag and detach into their own windows (the session
  keeps running), tabs that connect again by themselves when their server comes back from a
  reboot, below their old output, a "separate windows" mode, search in the scrollback, 12 colour
  themes and 5 bundled terminal fonts.
* **SFTP on the same connection:** two panes, driven from the keyboard, with filters and a
  transfer queue; double-click a file to open it with its usual application.
* **AI assistants in your terminals, on your terms** (off by default): Claude Code, Cursor, Codex
  or any MCP client you register runs commands in a tab of its own on the same connection; you
  choose per host and per assistant whether it asks, runs freely or never sees the host, approve
  its commands and when it becomes root (Cernux types the password, never the assistant), and it
  can open the servers you saved ([how](docs/integrations/AI_ASSISTANTS.md)).
* **Careful by default:** your own master password protects everything Cernux stores
  (Argon2id + XChaCha20-Poly1305). Server keys are checked first, pasted text cannot carry hidden
  commands, and the server cannot touch your clipboard without asking.
* **Locks itself when you step away:** after the minutes you choose without using it (15 by
  default, set in Settings › General), Cernux locks and asks for your master password again.
  Your password managers are locked with it; your SSH sessions keep running in the background,
  or close, if you prefer.
* **Updates when you say so:** shortly after you unlock it, and then once a day, Cernux checks
  GitHub for a new version and shows a notice. Updates are signed, and "Update and restart" waits
  for your click.
* **Private:** no account, no telemetry, no cloud. Apart from the servers you set up (SSH, your
  password managers, Zabbix, Proxmox VE), the only thing Cernux asks the internet by itself is
  whether there is a new version (nothing about you is sent; switch it off in Settings ›
  General). Free and open source.

Windows and Linux are used every day. macOS builds are made by the CI but have not been tried on a
real Mac yet.

## What works, and how well it was tested

| Integration | Status |
|---|---|
| KeePassXC | Tested against a real KeePassXC 2.7 (Linux) |
| Bitwarden / Vaultwarden | Used every day with Vaultwarden on Windows; automated tests with a simulated `bw` |
| Zabbix | Tested against real Zabbix 7.0 and 6.0 servers |
| Proxmox VE | Tested against a simulated API only, please report how it works for you |
| 1Password | Tested against a simulated `op` CLI only, please report how it works for you |
| Passbolt | Tested against a simulated `passbolt` CLI only; accounts with MFA not supported yet |
| KeePass 2 + KeePassNatMsg | Experimental, tested against a simulated plugin |

> ⚠️ **Cernux is alpha software.** It has not been independently audited yet. Please read
> [what it does not do yet](docs/LIMITATIONS.md) before you rely on it.

## Getting started

1. **Install it** from the [Releases page](https://github.com/cernux/cernux/releases). Check the
   download with `SHA256SUMS.txt` (see [Verifying a release](SECURITY.md#verifying-a-release)),
   or [build it yourself](docs/BUILDING.md).
2. **Choose a master password.** It is Cernux's own password, not your KeePass or Bitwarden one,
   and it is asked every time Cernux starts. If you lose it, Cernux's data cannot be recovered
   (your password managers are not affected).
3. **Add your password manager** in Settings › Password managers. Each one has a short guide:
   [KeePassXC and KeePass 2](docs/integrations/KEEPASS.md) ·
   [Bitwarden and Vaultwarden](docs/integrations/BITWARDEN.md) ·
   [1Password](docs/integrations/ONEPASSWORD.md) · [Passbolt](docs/integrations/PASSBOLT.md).
4. **Add your servers.** Drop files on the window or use *Import*. Or add
   [Zabbix](docs/integrations/ZABBIX.md) or [Proxmox VE](docs/integrations/PROXMOX.md) in
   Settings › Lists. From files Cernux keeps only IP addresses: nothing in them is run, and
   CIDR ranges are listed but never expanded.
5. **Click a server.** The first time, choose which credential to use. Next time Cernux connects
   straight away.

Tip: in your password manager, put `ssh://<ip>` in the entry's URL or website field. That is
how Cernux finds it.

Coming from "SSH Client" (Cernux's earlier name)? Your data is copied on the first start: unlock
with the same master password, then uninstall SSH Client.

## What Cernux stores

Everything below is kept on your computer, encrypted with your master password.

| Stored (encrypted) | Never stored |
|---|---|
| your lists of hosts, contexts and settings | server and sudo passwords (unless you ask, see below) |
| *references* to password-manager entries | your password managers' master passwords and passphrases |
| Bitwarden API key, KeePassXC pairing | private keys and their passphrases |
| Zabbix and Proxmox API tokens | 1Password sign-ins (the 1Password app handles them) |
| server keys you trusted, the *paths* of key files | terminal output |

Two things are stored only if you choose them: the Bitwarden master password ("Remember"), and
the password of a manual connection after it worked. Cernux offers to save that one in your
password manager first.

## Keyboard

`Ctrl+Shift+C` copy · `Ctrl+Shift+V` paste · `Ctrl+Shift+F` search the terminal ·
`Ctrl+PageUp/PageDown` switch tabs · right-click a host for more.

## Documentation

* [Limitations](docs/LIMITATIONS.md) · [Support matrix](docs/SUPPORT_MATRIX.md) ·
  [Security policy](SECURITY.md) · [Threat model](docs/THREAT_MODEL.md)
* Integrations: [KeePass](docs/integrations/KEEPASS.md) · [Bitwarden](docs/integrations/BITWARDEN.md) ·
  [1Password](docs/integrations/ONEPASSWORD.md) · [Passbolt](docs/integrations/PASSBOLT.md) ·
  [Zabbix](docs/integrations/ZABBIX.md) · [Proxmox VE](docs/integrations/PROXMOX.md)
* For developers: [Building](docs/BUILDING.md) · [Contributing](CONTRIBUTING.md) ·
  [Plan and status](docs/PLAN.md) · [Ideas](docs/IDEAS.md) · [Technical decisions](DECISIONS.md) ·
  [Vault format](docs/VAULT_FORMAT.md) · [Changelog](CHANGELOG.md)
* Brand: [`brand/`](brand/), the official logo, icons and palette.

## Licence

Copyright (C) 2026 The Cernux authors.

Cernux is free software: you can redistribute it and/or modify it under the terms of the GNU
General Public License as published by the Free Software Foundation, either version 3 of the
License, or (at your option) any later version. It is distributed in the hope that it will be
useful, but **without any warranty**; see [`LICENSE`](LICENSE).

Other licensing terms (for example, to include Cernux in a closed-source product) can be agreed
with the authors: get in touch through an issue on GitHub.

The licence does not cover the name "Cernux" or its logo (`brand/`): modified versions
distributed by others must use a different name and logo.

Not affiliated with KeePass, KeePassXC, Bitwarden, Vaultwarden, 1Password, Passbolt, Zabbix or
Proxmox.
