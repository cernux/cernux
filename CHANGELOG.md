# Changelog

## 0.1.1 — unreleased
* Fix: encrypted PKCS#8 private keys (`BEGIN ENCRYPTED PRIVATE KEY`) were reported as unsupported
  instead of asking for the passphrase; PEM/PuTTY encrypted keys detected too; up to 3 local
  passphrase attempts.
* Manual connections can find their credential in the password managers by address (new default);
  the chosen entry is remembered as a reference. "Search all allowed managers" for manual connections.
* Bitwarden/Vaultwarden: trust OS certificates and/or a CA PEM file for self-hosted servers;
  explicit "certificate not trusted" error.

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
