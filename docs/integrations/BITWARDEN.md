# Bitwarden and Vaultwarden

Cernux uses the official Bitwarden command-line tool (`bw`), in its own private folder, so your
own `bw` login is never touched. Your personal API key lets the tool log in; your master password
is asked when the vault must be opened, and it is not stored unless you switch on "Remember".
Everything works the same with a self-hosted Vaultwarden.

**Tested with:** Vaultwarden on Windows, in daily use (self-signed certificate, `bw` CLI); the
automated tests use a simulated `bw`. The Bitwarden cloud itself was not tried yet.

## Requirements
* Official Bitwarden CLI (`bw`) installed (native binary or `npm i -g @bitwarden/cli`), or its
  path set in the provider settings.
* A **personal** API key (Bitwarden web vault → Account settings → Security → Keys → View API
  key). `client_id` starts with `user.`. Organization keys are rejected.
* Vaultwarden: set the server URL (e.g. `https://vault.example.test`).

## How it works
1. API key (`client_id`/`client_secret`) is stored only inside the encrypted vault.
2. On first need, Cernux creates an isolated CLI directory
   `<app data>/runtime/bw-<instance>/` (0700) and runs, without a shell:
   `bw config server <url>` → `bw login --apikey` (env `BW_CLIENTID`, `BW_CLIENTSECRET`).
   This authenticates but does **not** decrypt the vault.
3. You type your Bitwarden master password in Cernux when the vault must be unlocked:
   `bw unlock --passwordenv SSHC_BW_MASTER --raw` → session key kept in memory only.
4. Search: `bw sync` (at most every 30 s) → `bw list items --search <ip>` → the app keeps only
   items whose URI/name/notes/text fields contain the exact IP (boundary-checked) and discards
   the rest of the output (including secrets) immediately.
5. Connect: `bw sync` if needed → `bw get item <id>` → current password (never cached).
   * **Server not answering** (DECISIONS D49): signing in and the first sync wait at most 30 s; a
     later sync at most 10 s. Then the CLI's copy of the last sync that worked is used (the
     search says so), or, without one, this manager is skipped. Neither is tried again until the
     server answers: Cernux asks it (`GET /alive`, nothing secret) every 5 minutes while it is
     unlocked; Retry, the master password or "Check status" try it at once.
6. Lock / exit / next start after crash: `bw lock`, `bw logout`, directory deleted. When the
   computer is shutting down or you sign out, the directory is deleted without running `bw` (it
   would hold the shutdown back).

Your personal `bw` login/config (default data dir) is never read or changed.

## Self-hosted server with a self-signed / private-CA certificate
The CLI is a Node.js program and does not always use the OS certificate store. Bitwarden
documents `NODE_EXTRA_CA_CERTS` for this case (CLI help, "Using self-signed certificates"). Per
instance, Cernux offers:
* **Trust the certificates installed in the operating system** (default on):
  * Linux: `NODE_EXTRA_CA_CERTS` = system bundle (`/etc/ssl/certs/ca-certificates.crt`,
    `/etc/pki/tls/certs/ca-bundle.crt`, …). Install your CA first (`update-ca-certificates` /
    `update-ca-trust`).
  * all OSes: `NODE_USE_SYSTEM_CA=1` (Node.js ≥ 22.19 / 24.6). The Node version embedded in the
    standalone `bw` binary is not documented, so on Windows/macOS this may have no effect.
* **CA certificate file (PEM)**: the reliable option everywhere. On Windows export the CA from
  `certmgr.msc` as "Base-64 encoded X.509 (.CER)".

If TLS verification fails, the provider shows a specific "certificate not trusted" message.
Verification is never disabled (`NODE_TLS_REJECT_UNAUTHORIZED=0` is not used).

## Remembering the master password (opt-in, not recommended)
Settings → Password managers → Edit → "Remember the Bitwarden/Vaultwarden master password". Off by
default. When enabled, the password is saved inside Cernux's encrypted vault after the next
successful unlock, and used to unlock on demand after each app start. If it is rejected (changed in
Vaultwarden) it is forgotten and asked again. Unticking deletes it. This deviates from the original
specification by decision of the product owner (DECISIONS D18).

## Not equivalent to 2FA
Logging in with the API key does not go through the interactive two-step login. Bitwarden
documents the API key as the recommended CLI method for accounts using FIDO2/Duo; Cernux does
not claim it provides MFA.

## Sources consulted (2026-11-27)
* https://bitwarden.com/help/cli/
* https://bitwarden.com/help/personal-api-key/
* https://bitwarden.com/help/cli-auth-challenges/

Not documented by Bitwarden and therefore handled defensively: exact output of `unlock --raw`
(bare key or `BW_SESSION="…"` both accepted), fields searched by `--search`, exit codes
(we classify stderr: "Not found." ⇒ authoritative absence only for `get item` on an unlocked,
synced vault).

## Validation checklist
- [x] Vaultwarden (self-hosted, self-signed CA) on Windows: daily use by the maintainer
- [ ] Bitwarden cloud (US/EU)
- [ ] Wrong master password; unlock after app lock (A15)
- [ ] Password changed in vault → next connection uses new value (A16)
- [ ] Item deleted → "no longer exists" + new search offered (A17)
- [ ] Personal CLI session untouched (A30)
- [ ] Inspect runtime dir and process list during use (A28)
