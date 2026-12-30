# Plan and status

Where Cernux stands against its original specification (an internal document, not published),
phase by phase. The project started from that document alone, with no earlier code.

Legend: ✅ done and tested for real · 🧪 done, tested against a simulation only · ⏳ not started ·
— out of scope

## Phase 0 — Discovery and decisions ✅

| Item | Status |
|---|---|
| Stack choice after PoC (Tauri/Rust/React, russh) | ✅ `DECISIONS.md` D01–D02, PoC = SSH integration tests |
| `DECISIONS.md`, `SECURITY.md`, threat model, support matrix | ✅ |
| Validate protocols against official sources (KeePassXC, KeePassNatMsg, Bitwarden CLI, Tauri) | ✅ sources listed in `docs/integrations/` |
| Storage model | ✅ `docs/VAULT_FORMAT.md` |
| User's current KeePass plugin | ⏳ unknown — KeePassXC and KeePassNatMsg supported; KeePassRPC not |

## Phase 1 — MVP

| Item | Status | Tests |
|---|---|---|
| Master password, encrypted vault, lock/auto-lock/suspend detection, change password, destructive reset | ✅ | `vault.rs` tests (A01, A03, A04, A28 for vault file, A32) |
| Text import (any extension), IPv4/IPv6, CIDR/netmask/special detection, dedupe, limits | ✅ | `discovery.rs` tests (A06, A07) |
| Contexts, inventories, re-import with "missing hosts" confirmation | ✅ | `commands/mod.rs` tests (A08 via context-scoped identity) |
| Search/filter, sidebar, tabs, detachable windows, context menu, states | ✅ | `logic.test.ts`; manual |
| Manual profiles (ask password / provider ref / key file / agent), duplicate, edit | ✅ | integration tests (A21) |
| SSH: host-key TOFU/change blocking, password, key (+passphrase), agent, keyboard-interactive, PTY, resize, keepalive | ✅ password/key/hostkey on Linux · agent/KI implemented, not yet integration-tested | `it_tests.rs` (A21, A22) |
| Sudo opt-in with controlled prompt, NOPASSWD, rejection; methods `sudo -i`/`-s`/`su -`, `su -`, NOPASSWD only for a shell or `su` (D41) | ✅ | `it_tests.rs` (A23, A24, A25 unit; `ssh_it_sudo_*`), `ssh/sudo.rs` unit |
| On-demand credential resolution algorithm (§4.1), scope per context, skip/cancel, incomplete flags, associations kept | ✅ | backend logic + `autoPick` tests (A09–A11, A18–A20) |
| KeePassXC connector | ✅ real KeePassXC 2.7.4 on Linux (demo recorder) · mock server over a real socket | `keepass.rs` tests (A12, A13 behaviour), `tests/demo/` |
| KeePass 2 (KeePassNatMsg) connector | 🧪 experimental | same protocol tests |
| Bitwarden/Vaultwarden connector (API key + external master password) | ✅ Vaultwarden on Windows (daily use) · fake `bw` CLI in the tests | `bitwarden.rs` tests (A14–A17, A30) |
| Multi-instance providers | ✅ | — |
| Builds: Linux (deb/rpm/AppImage), Windows (NSIS, cross-compiled), macOS (CI only) | see `docs/BUILDING.md` | — |

## Phase 2 — More password managers ✅ (0.2)

| Item | Status | Tests |
|---|---|---|
| 1Password (`op` CLI with the desktop app integration) | 🧪 | `onepassword.rs` (fake `op`: approval, search, resolve, sign-out, no secret in argv) |
| Passbolt (`passbolt` CLI, passphrase on stdin, private config) | 🧪 · MFA not supported yet | `passbolt.rs` (fake CLI) |

## Host sources beyond files (0.2, owner request, D38)

| Item | Status | Tests |
|---|---|---|
| HTTPS client: OS store, CA file, confirmed certificate (fingerprint) | ✅ | `net.rs` (local TLS server: untrusted, pinned, changed, CA, limits) |
| Zabbix (6.0+) | ✅ real 7.0 and 6.0 | `scripts/test-sources-integration.sh`, `zabbix.rs` |
| Proxmox VE (VMs + containers) | 🧪 | `proxmox.rs` (simulated API), GUI step "Settings > Lists: Proxmox VE" |

## Phase 3 — Cloud/enterprise ⏳
HashiCorp Vault, Azure Key Vault, AWS Secrets Manager — not started.

## Phase 4 — Optional evolution —
SSH certificates/OTP via Vault. RDP/VNC/mass execution remain out of scope. (Added on the way at
the owner's request: a simple SFTP window, D22, an encrypted backup, D23, and tunnels, D52.)

Features that could come next are listed in [`IDEAS.md`](IDEAS.md).

## Acceptance criteria status (spec §11)

| ID | Status | Evidence |
|---|---|---|
| A01 | ✅ | `vault::tests::create_unlock_roundtrip_and_no_plaintext_on_disk` |
| A02 | ✅ | Lock screen before any state load; backend `require_unlocked` on every command |
| A03 | ✅ | `wrong_password_fails_generically`, `tampered_*_fail_closed` |
| A04 | ✅ | `change_password_old_no_longer_works` |
| A05 | ✅ manual/suspend best effort | `AppState::lock`, `spawn_auto_lock`; SSH IT checks lock keeps session |
| A06/A07 | ✅ | `discovery::tests::*` |
| A08 | ✅ | identity = context + address + port; known hosts per context |
| A09/A10/A11 | ✅ logic | `credentials_search` (associated-only scope, all refs kept) |
| A12/A13 | 🧪 | KeePass error mapping; association never deleted; no master password prompt |
| A14/A15/A16/A17 | 🧪 | `bitwarden::tests::full_flow_with_fake_cli` |
| A18 | ✅ | incomplete flags; skipped providers; timeouts ≠ not found |
| A19/A20 | ✅ | picker; no automatic attempts; `autoPick` tests |
| A21 | ✅ password/key · ⏳ agent on real agent | `it_tests` |
| A22 | ✅ | `it_tests::ssh_it_password_hostkey_and_sudo` |
| A23/A24 | ✅ | `it_tests` (same password, rejected password then typed by the user, NOPASSWD) |
| A25 | ✅ | `sudo_watch_split_markers_and_echo_safety` |
| A26 | ✅ Linux GUI end-to-end · ⏳ Windows/macOS | detach → type → re-attach without reconnect |
| A27 | ✅ by design | sessions independent of providers |
| A28 | ✅ vault file + Linux home/tmp scan after a GUI session · ⏳ crash dumps, Windows/macOS | `create_unlock_roundtrip…`; GUI E2E grep found no plaintext |
| A29 | ✅ | window/lock checks, CSP, no OSC 52/links |
| A30 | 🧪 | isolated `BITWARDENCLI_APPDATA_DIR`; fake CLI test asserts no secrets in argv |
| A31 | — | phase 3 |
| A32 | ✅ | `destroy_removes_vault`, reset flow |
| A33 | ✅ by design | no network except SSH, password managers, the Zabbix / Proxmox VE servers you add, and the update check to GitHub (can be switched off) |
