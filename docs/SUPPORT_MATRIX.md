# Support matrix (v0.1.0)

✅ verified · 🔨 builds, not run-tested · 🧪 mock-tested · ❔ unverified · ✖ not supported

| Feature | Linux x64 | Windows x64 | macOS (arm64/x64) |
|---|---|---|---|
| Build / installer | ✅ deb, rpm, AppImage | 🔨 NSIS (cross-compiled from Linux; CI on Windows) | ❔ CI workflow only (`.github/workflows/release.yml`) |
| Vault, lock, import | ✅ unit tests | 🔨 | ❔ |
| SSH password / key / host key / sudo | ✅ integration tests | 🔨 | ❔ |
| SSH agent | 🔨 `SSH_AUTH_SOCK` | 🔨 OpenSSH agent pipe, Pageant fallback | 🔨 `SSH_AUTH_SOCK` |
| Keyboard-interactive / MFA | 🔨 | 🔨 | 🔨 |
| KeePassXC | 🧪 socket `$XDG_RUNTIME_DIR/app/org.keepassxc.KeePassXC/…` (+ legacy, snap) | 🧪 named pipe ❔ name | 🧪 `confstr(_CS_DARWIN_USER_TEMP_DIR)` |
| KeePass 2 + KeePassNatMsg | 🧪 `$XDG_RUNTIME_DIR/kpxc_server` (Mono) | 🧪 `\\.\pipe\keepassxc\<user>\kpxc_server` | ❔ |
| Bitwarden/Vaultwarden (`bw`) | 🧪 | 🧪 (`bw.exe` / `bw.cmd`) | 🧪 |
| Detachable windows | ✅ GUI end-to-end test | 🔨 | 🔨 |
| GUI end-to-end (install .deb, create vault, import, host key, password, sudo, lock/unlock, detach) | ✅ Debian 12 + Xvfb | ❔ | ❔ |
| Flatpak / Snap packaging | ✖ (sandbox blocks sockets/agents/CLIs; not attempted) | — | — |

Requirements: Linux with WebKitGTK 4.1 (Ubuntu 22.04+, Debian 12+, Fedora 38+); Windows 10/11
with WebView2 (installer downloads it if missing); macOS 10.15+.
