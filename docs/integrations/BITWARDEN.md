# Bitwarden / Vaultwarden integration

## Requirements
* Official Bitwarden CLI (`bw`) installed (native binary or `npm i -g @bitwarden/cli`), or its
  path set in the provider settings.
* A **personal** API key (Bitwarden web vault → Account settings → Security → Keys → View API
  key). `client_id` starts with `user.`. Organization keys are rejected.
* Vaultwarden: set the server URL (e.g. `https://vault.example.test`).

## How it works
1. API key (`client_id`/`client_secret`) is stored only inside the encrypted vault.
2. On first need, SSH Client creates an isolated CLI directory
   `<app data>/runtime/bw-<instance>/` (0700) and runs, without a shell:
   `bw config server <url>` → `bw login --apikey` (env `BW_CLIENTID`, `BW_CLIENTSECRET`).
   This authenticates but does **not** decrypt the vault.
3. You type your Bitwarden master password in SSH Client when the vault must be unlocked:
   `bw unlock --passwordenv SSHC_BW_MASTER --raw` → session key kept in memory only.
4. Search: `bw sync` (at most every 30 s) → `bw list items --search <ip>` → the app keeps only
   items whose URI/name/notes/text fields contain the exact IP (boundary-checked) and discards
   the rest of the output (including secrets) immediately.
5. Connect: `bw sync` if needed → `bw get item <id>` → current password (never cached).
6. Lock / exit / next start after crash: `bw lock`, `bw logout`, directory deleted.

Your personal `bw` login/config (default data dir) is never read or changed.

## Not equivalent to 2FA
Logging in with the API key does not go through the interactive two-step login. Bitwarden
documents the API key as the recommended CLI method for accounts using FIDO2/Duo; SSH Client does
not claim it provides MFA.

## Sources consulted (2026-11-27)
* https://bitwarden.com/help/cli/
* https://bitwarden.com/help/personal-api-key/
* https://bitwarden.com/help/cli-auth-challenges/

Not documented by Bitwarden and therefore handled defensively: exact output of `unlock --raw`
(bare key or `BW_SESSION="…"` both accepted), fields searched by `--search`, exit codes
(we classify stderr: "Not found." ⇒ authoritative absence only for `get item` on an unlocked,
synced vault).

## Manual validation checklist
- [ ] Bitwarden cloud (US/EU) and Vaultwarden (self-hosted, custom CA via `NODE_EXTRA_CA_CERTS`)
- [ ] Wrong master password; unlock after app lock (A15)
- [ ] Password changed in vault → next connection uses new value (A16)
- [ ] Item deleted → "no longer exists" + new search offered (A17)
- [ ] Personal CLI session untouched (A30)
- [ ] Inspect runtime dir and process list during use (A28)
