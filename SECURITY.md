# Security policy

## Reporting a vulnerability

Please **do not open a public issue**. Report it privately on GitHub: open the
[Security tab](https://github.com/cernux/cernux/security) and click **Report a vulnerability**.
Tell us what you found, which version and system, and how to reproduce it, using made-up data
only. We aim to answer within 7 days.

## Where Cernux stands

Cernux has **not been independently audited yet**. Being open source does not make it secure by
itself; it only lets anyone check. A security review is planned before version 1.0. Please read
[the limitations](docs/LIMITATIONS.md), and for the details [the threat model](docs/THREAT_MODEL.md).

## What Cernux protects

* **Your data at rest, while Cernux is locked.** Your lists of hosts, the references to your
  password-manager entries, API keys and tokens, pairings and trusted server keys are encrypted
  with a key derived from your master password (Argon2id + XChaCha20-Poly1305, see the
  [vault format](docs/VAULT_FORMAT.md)).
* **Server passwords.** They stay in your password manager. Cernux fetches one when you connect and
  wipes it from memory afterwards (as far as the system allows). It stores a server password only
  if you explicitly ask for it, and then preferably in your password manager.
* **Your password managers' own passwords.** Cernux never stores them, with one exception you have
  to switch on yourself: "Remember the Bitwarden master password". 1Password approvals happen in
  the 1Password app; the Passbolt passphrase stays in memory only until Cernux locks.
* **The server's identity.** Cernux checks the server's key before sending anything. A key that
  changed blocks the connection.
* **Connections to Zabbix and Proxmox VE.** HTTPS only, with the operating system's certificates,
  your CA file, or a server certificate you confirmed after comparing its fingerprint. A changed
  certificate is refused with a warning. Cernux only reads with the API tokens (give it read-only
  ones); they are sent only to the server they were entered for, and forgotten if you point the
  source at another server or change its certificate settings.
* **Updates.** Every update is signed with a key that only the release workflow uses; Cernux
  installs nothing whose signature does not match, and the signature names the version, so an
  old package cannot be passed off as a new one. Installing always waits for your click. The
  check (after unlocking, then once a day) sends only the request itself (switch it off in Settings
  › General).
* **The interface.** The window (WebView) never receives secrets (one exception: an AI
  assistant's key, shown in its setup instructions for you to copy), has no access to your files
  or to a shell, and runs under a strict content policy. Every action is checked in the backend:
  is Cernux unlocked, and is the window allowed to do this?

## What Cernux cannot protect against

* Malware, a keylogger, or an administrator on your computer, especially while Cernux is unlocked.
* A malicious or compromised SSH server: it sees any password you send it, sudo passwords
  included.
* A compromised password manager, or its server.
* Cernux is not a second factor (MFA).

## How Cernux is built

* No home-made cryptography: only maintained libraries.
* Server-key checks are never switched off; TLS certificate checks are never switched off either.
* Secrets never go on a command line, in logs, events, URLs, Cernux's own environment, or files.
  Password-manager programs get them on standard input, or in their own environment when they
  have no other way. The exception is an AI assistant's key, which has to reach the assistant:
  it is in that assistant's configuration (its file, the `.mcpb` you save, or the setup command
  for Claude Code, which you run yourself) and is passed to `cernux mcp` in its environment.
* Secrets in memory live in buffers that are wiped when no longer needed (best effort); core dumps
  are disabled; release builds unwind on panic so the wiping still happens.
* Stored credentials belong to what they were given for (a server, a program, a certificate, an
  SSH account) and are forgotten when that changes.
* Backups are encrypted with their own password. A backup made with *Include credentials* holds
  every stored secret: password-manager credentials, SSH passwords saved in Cernux, source API
  tokens and the AI assistants' keys. Without it, none of these are in the file.
* Every change runs the unit tests (Linux and Windows; macOS every week and before each release),
  the SSH integration tests and the GUI tests in the CI;
  `cargo audit` and `npm audit` run on every push and every week, with any accepted advisory
  explained in `src-tauri/.cargo/audit.toml`. Dependabot proposes updates, waiting a week before
  suggesting a new version (to give the community time to spot a compromised release).

## Verifying a release

Each release comes with `SHA256SUMS.txt`, an SBOM (the list of everything inside), a signed
build provenance made by GitHub Actions, and `latest.json`, the list the app's update check
reads. `latest.json` itself is not signed: it is covered by `SHA256SUMS.txt` and the provenance,
and every package it lists carries its own signature, which the app checks before installing.
Whoever controlled the releases could therefore withhold updates, but not install anything the
release key did not sign.

Check that a download is intact (put `SHA256SUMS.txt` next to it):

```sh
sha256sum --check SHA256SUMS.txt --ignore-missing
```

Check that it was built by this repository's release workflow, from its source:

```sh
gh attestation verify Cernux_0.2.0_x64-setup.exe --repo cernux/cernux
```

The Windows installers are code-signed since 0.3.16 (file Properties › Digital Signatures);
SmartScreen may still warn until the certificate is well known. The macOS app is not signed yet, so
macOS warns the first time you open it.
