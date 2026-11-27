# SSH Client (provisional name)

> An open-source SSH client that discovers hosts from text files and retrieves credentials
> from your existing password managers, without duplicating your secrets.

Drop an inventory, a YAML/JSON/CSV file or a log → the IP addresses appear on the left →
click one → choose the credential found in **KeePassXC**, **KeePass 2** (KeePassNatMsg) or
**Bitwarden/Vaultwarden** → you are in an SSH terminal, optionally already `sudo -i`.
SSH Client remembers *where* it found a credential, never the server password.

* Desktop app for **Linux, Windows** (macOS builds via CI, not yet verified)
* Free and open source (Apache-2.0); no account, no telemetry, no cloud, local-first
* Own master password, required at every start; local data encrypted with Argon2id +
  XChaCha20-Poly1305
* Host-key verification before any credential is sent; changed keys block the connection
* Tabs and detachable terminal windows (sessions survive moving between windows)

> ⚠️ **Status: v0.1.0 alpha.** Not security-audited. The password-manager connectors were tested
> against protocol mocks only. Read [`docs/LIMITATIONS.md`](docs/LIMITATIONS.md) first.

## Quick start
1. Install from the GitHub Releases page (verify `SHA256SUMS.txt`), or build from source
   (`docs/BUILDING.md`).
2. First start: create SSH Client's **own** master password (not your KeePass/Bitwarden one).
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

## Keyboard
`Ctrl+Shift+C` copy selection · `Ctrl+Shift+V` paste · right-click a host for more actions.

## Licence
Apache-2.0. Not affiliated with KeePass, KeePassXC, Bitwarden or Vaultwarden.
