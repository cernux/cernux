# Contributing

Thanks for wanting to help! Please read `DECISIONS.md` and `SECURITY.md` first, and follow the
[code of conduct](CODE_OF_CONDUCT.md) in issues and discussions.

## What we accept (for now)
* **Issues** (bugs, ideas, questions) and discussion of proposals are very welcome.
* **Code contributions (pull requests) from outside the project are not accepted for now.**
  Cernux is GPL-3.0-or-later and its single copyright holder may also offer it under other
  terms (DECISIONS D37); code written by others would end that. A contributor licence agreement
  may open contributions later.
* Security problems: never in a public issue, see `SECURITY.md`.

## Ground rules
* Stay within the scope in `docs/PLAN.md`. New connectors follow the `CredentialProvider`
  contract (`src-tauri/src/providers/mod.rs`) and must not be simulated: a connector is only
  "supported" after testing against the real product (document the checklist).
* No hand-written crypto, no disabling of host-key checks, no secrets in argv/logs/events/files.
* Third-party plugins are not loaded at runtime; contributions are reviewed as source.
* Only fictitious data in tests, screenshots and issues (RFC 5737 IPs: 192.0.2.0/24,
  198.51.100.0/24, 203.0.113.0/24; `*.example.test`).
* Do not copy code from other projects, whatever their licence (D37: the project must own all of
  its code). KeePassXC, KeePassNatMsg and Bitwarden CLI are external programs.

## Workflow
```sh
npm ci
npm run typecheck && npm test
(cd src-tauri && cargo test --lib)
bash scripts/test-ssh-integration.sh       # real SSH server, requires docker
bash scripts/test-sources-integration.sh   # real Zabbix servers, requires docker
bash scripts/test-e2e.sh                   # the GUI tests, requires docker and a release build
```
CI runs on Linux and Windows for every push and pull request, and on macOS every week (or when
started by hand). Add tests for new behaviour.

Maintainer: André Guerra ([@guerraffandre](https://github.com/guerraffandre))
