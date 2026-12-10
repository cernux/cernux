# Ideas

Features that could come next. Nothing here is promised or scheduled: each one is picked (or
dropped) when its turn comes, and gets its line in `DECISIONS.md` then.

## Terminal and connections

* **Local terminal**: a tab with a shell on this computer (PowerShell on Windows, the account's
  shell elsewhere), with the same themes, search and separate windows; AI assistants get no access
  to it. As root or administrator: `sudo -i` on Linux and macOS (you type your password in the
  tab); on Windows only through Windows' own `sudo` (Windows 11 24H2 or later, "inline" mode) or an
  elevated window outside Cernux, never a helper running as administrator that Cernux drives.
* **Jump host (ProxyJump)**: reach internal servers through a bastion; each hop's server key is
  checked and its credential chosen as for any other host.
* **Local port forwarding (`-L`)**: on 127.0.0.1 only, shown on the tab with a Stop button.
* **Snippets**: saved commands, kept in the vault, pasted into the current tab with the usual
  safe-paste checks.
* **Host names from inventories and `~/.ssh/config`**: shown next to the address (display only).

## Security and credentials

* **Quick unlock with the system** after the inactivity lock: Windows Hello, Touch ID or the
  Linux keyring (the master password is still asked after a restart).
* **SSH certificates**: host certificates checked against a CA, logging in with user
  certificates.
* **Hardware keys** (FIDO, `sk-*` keys).
* **Passbolt accounts with MFA.**
* **More secret stores**: HashiCorp Vault, Azure Key Vault, AWS Secrets Manager, KeePassRPC.

## Distribution

* **Code-signed installers** (a Windows certificate, an Apple Developer ID), so SmartScreen and
  Gatekeeper stop warning; both cost money every year.

## Out of scope

* RDP, VNC, serial connections and X11 forwarding.
* Typing the same commands on many servers at once (mass execution).
* Accounts or cloud sync: everything stays on your computer (an encrypted backup moves it).
* Agent forwarding and dynamic (SOCKS) forwarding: they let a server use your keys or reach your
  network.
