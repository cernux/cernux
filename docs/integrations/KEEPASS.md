# KeePassXC and KeePass 2

Cernux talks to KeePassXC the same way its browser extension does: through KeePassXC's own
browser-integration channel, on your computer. You approve Cernux once in KeePassXC, and from then
on Cernux can ask for the entries that belong to a server. KeePassXC stays in charge: it can ask
you before giving anything, and you can revoke Cernux at any time.

**Tested with:** a real KeePassXC 2.7.4 on Linux (pairing, search, several matches, connecting,
sudo). Windows and macOS: tested against a simulation only. KeePass 2 with KeePassNatMsg:
experimental, simulation only.

## Setup — KeePassXC
1. KeePassXC ≥ 2.7 running, database unlocked.
2. KeePassXC → Settings → Browser Integration → **Enable browser integration** (this starts
   the local socket/pipe server; no browser needs to be selected).
3. Cernux → Settings → Password managers → **+ KeePassXC** → **Pair**. KeePassXC shows a
   dialog: approve it and give the connection a name (e.g. "Cernux laptop").
4. In each entry used for SSH, put the IP in the **URL** field (or an additional URL), e.g.
   `ssh://<ip>`. Also found: `ssh://<ip>:<port>`, `<ip>:<port>`, `https://<ip>`, `http://<ip>`,
   bare `<ip>`. The browser protocol only searches URLs: an IP written only in the title,
   username or notes cannot be found. Entries in a database that is not paired are not
   returned (pair each open database). Entries marked "never" for the browser integration are
   hidden by KeePassXC.

KeePassXC may ask you to allow access to matching entries ("Remember" is handled by KeePassXC).
With several databases open, a search may bring up one question for each; once you chose an entry
for a server, connecting asks its database only. If that database has several entries for the
server, KeePassXC can ask about all of them: tick "Remember" and allow only the one you use.
To revoke: KeePassXC → Database → Database settings → Browser Integration → remove the key;
Cernux will then ask to pair again. Cernux never bypasses this.

## Setup — KeePass 2 (experimental)
Install the KeePassNatMsg plugin in KeePass 2.x, unlock the database, then add
"KeePass 2 + KeePassNatMsg" in Cernux and pair. Endpoint: Windows
`\\.\pipe\keepassxc\<USERNAME>\kpxc_server`; Linux/Mono `$XDG_RUNTIME_DIR/kpxc_server` or
`/tmp/kpxc_server`.

## Protocol (as implemented)
* Transport: Unix socket (owner must be the current user) or Windows named pipe; one JSON
  message per write; responses parsed as a JSON stream; unsolicited notifications ignored.
* `change-public-keys` (plain) → per-session NaCl key exchange. KeePassXC answers it at once:
  if it takes the connection but does not answer within 5 s (hanging), it is skipped from then
  on, without waiting, until it answers again (checked every 5 minutes; Retry, Pair or "Check
  status" try it at once; DECISIONS D49). Not running at all is said at once and never skipped.
* Encrypted messages: `crypto_box` (X25519 + XSalsa20-Poly1305), libsodium layout
  `MAC‖ciphertext`, base64. Response nonce must equal request nonce incremented (LE).
* `test-associate` with stored `{id, key}` before any `get-logins`.
* `associate` with our session key and a separate identification public key.
* `get-logins` with `url = ssh://<ip>` (then the other forms above) and the key of **one** paired
  database (KeePassXC searches the databases whose keys it gets): the one of the chosen entry, or
  each in turn in a search (DECISIONS D48). KeePassNatMsg: all the keys in one request.
* Error mapping: 1 → database locked; 8 → pairing required; 6 → denied; 15 → no logins (also
  a refusal in 2.7.4; newer versions answer it with an empty list).
* `set-login`: only when the user chooses to save a typed SSH password in KeePassXC (D34); the
  password is wiped from memory after the request.
* Never used: `lock-database`, `generate-password`.
* The socket (Linux/macOS) must belong to the current user and the process listening on it must
  run as the current user; on Windows the named pipe's server process must run as the current
  user, and an endpoint override must be a local `\\.\pipe\` name.

## Sources consulted (2026-11-27)
* keepassxc-browser `keepassxc-protocol.md`
* KeePassXC `src/browser/BrowserShared.cpp`, `BrowserHost.cpp`, `BrowserAction.cpp`,
  `BrowserMessageBuilder.cpp`, `BrowserService.cpp` (partial), `src/proxy/NativeMessagingProxy.cpp`
* KeePassNatMsg `KeePassNatMsgExt.cs`, `Protocol/Actions.cs`, `Protocol/Listener/*.cs` (GPL-3.0,
  maintenance mode — read for interoperability only, no code copied)
* KeePassRPC README and `KeePassRPCExt.cs` (evaluated, not implemented)

## Validation checklist
- [x] Linux, real KeePassXC 2.7.4: pair, approve, search by `ssh://ip`, several matches, connect,
  sudo (`scripts/record-demo.sh`)
- [ ] Windows and macOS: pair, approve, search by `ssh://ip`, connect
- [ ] Locked database → "unlock in KeePassXC" state, association kept (A12)
- [ ] Deny access → no secret, no stale marking (A13)
- [ ] Revoke key in KeePassXC → re-pair requested
- [x] Two databases open, two associations: a chosen entry never asks about the other database;
  access refused (Linux, real KeePassXC 2.7.4, `scripts/test-keepassxc.sh`)
- [ ] Entry with bare IP in URL / additional URL
- [ ] KeePass 2 + KeePassNatMsg on Windows
