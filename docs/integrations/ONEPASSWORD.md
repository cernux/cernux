# 1Password

Cernux can take your servers' passwords from 1Password. It uses the official 1Password CLI
(`op`) together with the 1Password app: when Cernux needs a password, the 1Password app asks you
to approve it, with Touch ID, Windows Hello or your 1Password password. **Cernux never sees your
1Password password**, and it never stores anything that would let it sign in on its own.

**Tested with:** a simulated `op` CLI that behaves like the documented one. Please tell us how it
works with your 1Password.

## Setting it up

1. **Install the 1Password CLI** (`op`), version 2: see
   <https://developer.1password.com/docs/cli/get-started/>.
2. **Turn on the app integration:** in the 1Password app, open *Settings › Developer* and enable
   **Integrate with 1Password CLI**.
3. **Add 1Password in Cernux:** *Settings › Password managers › + 1Password*.
   * **Account** (optional): if you have several 1Password accounts, the sign-in address
     (`my.1password.com`), email or account ID of the one to use.
   * **Only this vault** (optional): to search a single vault, for example `Servers`.
   * **Path to the op program** (optional): only if Cernux cannot find `op` by itself.
4. Click **Sign in** and approve Cernux in the 1Password app.

## Making your items easy to find

Cernux looks at your Login, Password, Server and Database items, and picks the ones whose
**title**, **website** or **username** mention the server's address. The easiest way:

* put `ssh://10.20.0.11` in the item's website field, or
* include the IP in the item's title, for example `web01 (10.20.0.11)`.

Addresses are matched exactly: an item for `10.20.0.11` is not offered for `10.20.0.110`.

The password itself is read only at the moment you connect, never in advance, and never kept.

## How Cernux talks to 1Password

* `op` runs as a separate program, without a shell, with only the environment it needs.
* It uses its own, empty configuration folder inside Cernux's data (`OP_CONFIG_DIR`), so your
  own `op` setup is never touched. The folder is deleted when Cernux locks.
* No secret is ever passed on the command line.
* When Cernux locks, it runs `op signout` for its own session (not when the computer is shutting
  down or you sign out: the folder is deleted, without starting `op`). Your 1Password app is not locked by
  Cernux; it follows its own settings (it usually asks again after 10 minutes without use).

Commands used: `op whoami`, `op vault list` (to trigger the approval), `op item list` (metadata
only) and `op item get <id> --reveal` (only for the item you connect with).

## When something goes wrong

| What you see | What to do |
|---|---|
| "Sign in to 1Password" | Click Sign in and approve in the 1Password app. Check that *Integrate with 1Password CLI* is on. |
| "The request was not approved" | You (or a timeout) dismissed the prompt in 1Password. Try again. |
| "The 1Password CLI (op) was not found" | Install `op`, or set its path in the password manager's settings. |
| Nothing is found for a server | Put `ssh://<ip>` in the item's website field, or the IP in its title. Check the vault filter. |

## Validation

- [x] Simulated `op`: sign-in approved and dismissed, search (exact address match), password
  read at connection time, deleted item, sign-out on lock, nothing secret on the command line
- [ ] Real 1Password on Windows (please report)
- [ ] Real 1Password on Linux (please report)
- [ ] Real 1Password on macOS (please report)
