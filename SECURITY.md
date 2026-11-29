# Security policy

## Reporting a vulnerability

Please **do not open a public issue**. Use GitHub's private vulnerability reporting
("Security" tab → "Report a vulnerability") on the project repository. Include a description,
affected version/OS, and reproduction steps with fictitious data only. We aim to acknowledge
reports within 7 days.

## Status

This project has **not been independently audited**. Being open source does not make it
secure by itself. A security review is planned before the first public 1.0 release.

## What Cernux protects

* Local data at rest while the app is locked: inventories, hosts, credential references,
  provider API keys, pairings and known host keys are encrypted with a key derived from your
  master password (Argon2id + XChaCha20-Poly1305, see `docs/VAULT_FORMAT.md`).
* SSH passwords, sudo passwords and password-manager master passwords are **not stored** unless
  you choose so: the Bitwarden/Vaultwarden master password if you enable "Remember the master
  password" (DECISIONS D18), and the password of a manual connection if you choose to save it in
  Cernux (DECISIONS D34; saving it in your password manager is offered first). Those are kept
  encrypted in the app vault. Otherwise they are fetched or typed at connection time and wiped
  from memory on a best-effort basis.
* Server identity is verified before any credential is sent; unexpected key changes block.
* The UI (WebView) never receives secrets; it has no generic file/shell access, a strict CSP,
  and every backend command checks the lock state and the calling window.

## What it does NOT protect against (see `docs/THREAT_MODEL.md`)

* Malware, keyloggers, or an administrator/root on your machine.
* A compromised process while the app is unlocked (memory can be read).
* A malicious or compromised SSH server: it can capture any password you send to it,
  including sudo passwords.
* Compromise of your password managers or their servers.
* It is not a second factor (MFA).

## Secure development rules

* No hand-written cryptography; maintained libraries only.
* Never disable host-key verification; never pass secrets on command lines, in logs, events,
  URLs, environment of the app itself or files.
* Secrets in memory use zeroizing types where possible (best effort in Rust; copies made by
  libraries or the OS cannot always be erased).
* Secrets are serialized into buffers allocated once and wiped; no core dumps; release builds
  unwind on panic so the wiping still runs.
* Stored credentials are bound to what they were given for (server, program, CA, socket, SSH
  account) and forgotten when that changes.
* Run `cargo test`, `npm test` and the SSH integration tests before every release; `cargo audit`
  (accepted advisories with reasons in `src-tauri/.cargo/audit.toml`) and `npm audit` run in CI
  on every push and weekly.

## Verifying a release

Every release lists `SHA256SUMS.txt` and has a build provenance attestation made by the release
workflow. Check a downloaded file with `sha256sum --check SHA256SUMS.txt --ignore-missing`, and
its provenance with `gh attestation verify <file> --repo <owner>/<repo>`. Installers are not
code-signed yet.
