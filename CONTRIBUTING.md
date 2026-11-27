# Contributing

Thanks for helping! Please read `SSH_CLIENT_SPEC.md`, `DECISIONS.md` and `SECURITY.md` first.

## Ground rules
* Stay within the scope in `docs/PLAN.md`. New connectors follow the `CredentialProvider`
  contract (`src-tauri/src/providers/mod.rs`) and must not be simulated: a connector is only
  "supported" after testing against the real product (document the checklist).
* No hand-written crypto, no disabling of host-key checks, no secrets in argv/logs/events/files.
* Third-party plugins are not loaded at runtime; contributions are reviewed as source.
* Only fictitious data in tests, screenshots and issues (RFC 5737 IPs: 192.0.2.0/24,
  198.51.100.0/24, 203.0.113.0/24; `*.example.test`).
* Do not copy GPL code (KeePassXC, KeePassNatMsg, Bitwarden CLI are external programs).

## Workflow
```sh
npm ci
npm run typecheck && npm test
(cd src-tauri && cargo test --lib)
bash scripts/test-ssh-integration.sh   # requires docker
```
Every PR runs CI on Linux, Windows and macOS. Add tests for new behaviour.
