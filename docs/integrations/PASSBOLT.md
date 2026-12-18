# Passbolt

Cernux can take your servers' passwords from Passbolt, the open-source password manager many
teams host themselves. It uses Passbolt's official command-line tool, `passbolt` (from the
go-passbolt-cli project).

**Tested with:** a simulated `passbolt` CLI that behaves like the real one. Please tell us how it
works with your Passbolt server.

## What you need

* Your Passbolt **server address**.
* Your **private key file**: the `.asc` file from your account recovery kit (often called
  `passbolt_private.asc`). Cernux only reads its path; the key stays in its file.
* Your **passphrase** (the one that opens that key). Cernux asks for it when it needs Passbolt.
* The **passbolt CLI**: download it from
  <https://github.com/passbolt/go-passbolt-cli/releases>.

## Setting it up

1. *Settings › Password managers › + Passbolt*.
2. Fill in the **server address** and select your **private key file**.
3. If your server uses a certificate from your company's own authority: on Linux, select the CA
   certificate file (PEM or DER); on Windows and macOS, install the CA in the system.
4. Save, then type your passphrase and click **Unlock**.

## Your passphrase

Cernux asks for the passphrase the first time it needs Passbolt after starting, and keeps it
**only in memory** until Cernux locks. It is never written to disk, never stored in Cernux's
data, and never passed on the command line or in an environment variable: Cernux gives it to the
`passbolt` program on its standard input, which is private to that program.

## Making your passwords easy to find

Cernux offers the passwords whose **name**, **URI** or **username** mention the server's address.
The easiest way is to put `ssh://10.20.0.11` in the URI, or the IP in the name. Addresses are
matched exactly: a password for `10.20.0.11` is not offered for `10.20.0.110`.

When searching, Cernux only asks Passbolt for names, usernames and URIs. The password itself is
decrypted only when you connect, for the one password you chose.

## How Cernux talks to Passbolt

* `passbolt` runs as a separate program, without a shell, with only the environment it needs.
* It uses its own configuration file inside a private folder of Cernux (`--config`), so your own
  passbolt setup is never read or changed. The folder is deleted when Cernux locks.
* Nothing secret is passed on the command line: only the server address and the *path* of your
  key file.

Commands used: `passbolt list folder` (to check the passphrase), `passbolt list resource` with
the ID, Name, Username and URI columns, and `passbolt get resource --id <id>`.

## Not supported yet

* **Accounts with a second factor (MFA).** Cernux runs the CLI with `--mfaMode none`, so an
  account that asks for a TOTP code gets a clear message instead of hanging.
* Saving a new password in Passbolt from Cernux.

## When something goes wrong

| What you see | What to do |
|---|---|
| "That passphrase does not open your Passbolt private key" | Check the passphrase, and that the key file is the right one. |
| "This Passbolt account asks for a second factor" | Not supported yet (see above). |
| "The Passbolt CLI does not trust the server's certificate" | Select the CA certificate file (Linux) or install the CA in the system. |
| "The Passbolt CLI (passbolt) was not found" | Install it, or set its path in the password manager's settings. |
| "The Passbolt server did not answer (…): skipped until it answers again" | It could not be reached (Cernux waits 30 s for it). It is not asked again, and does not hold up a connection, until it answers: Cernux checks every 5 minutes while it is unlocked; Retry or your passphrase try it at once. |

## Validation

- [x] Simulated `passbolt`: wrong and right passphrase, search (exact address match), password
  decrypted at connection time, deleted resource, nothing secret on the command line, private
  configuration
- [ ] A real Passbolt CE / Pro server (please report)
