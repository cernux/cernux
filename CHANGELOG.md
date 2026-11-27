# Changelog

## 0.1.0 — unreleased (alpha)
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
