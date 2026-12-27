# Building

## Requirements (native build)
* Rust stable ≥ 1.94 (`rustup`), Node.js LTS ≥ 22.12 (tested with 26.15.0)
* Linux: `libwebkit2gtk-4.1-dev build-essential curl wget file libxdo-dev libssl-dev libayatana-appindicator3-dev librsvg2-dev`
  (official list: https://v2.tauri.app/start/prerequisites/)
* Windows: Microsoft C++ Build Tools + WebView2 (preinstalled on Windows 10/11)
* macOS: Xcode Command Line Tools

```sh
npm ci
npm run tauri dev          # development
npm test                   # frontend unit tests
(cd src-tauri && cargo test --lib)          # backend unit tests
bash scripts/test-ssh-integration.sh        # real SSH tests (needs docker)
bash scripts/test-keepassxc.sh              # a real KeePassXC with two databases (needs docker)
bash scripts/test-sources-integration.sh    # real Zabbix 7.0 and 6.0 servers (needs docker)
npm run tauri build        # installers for the current OS
```

Outputs: `src-tauri/target/release/bundle/{deb,rpm,appimage,nsis,msi,dmg,macos}/`.

### Disk space
* `scripts/prune-build-cache.sh [--dry-run]` removes stale copies of this crate under
  `target/*/build/cernux/` (keeps the latest build) and packages of older versions under
  `target/*/bundle/`. Dependencies are kept, so nothing is fully rebuilt. `build-in-docker.sh`
  runs it after every build (`NO_PRUNE=1` to skip). `cargo clean` remains the full reset.
* The library is built only as `rlib` (desktop); `staticlib`/`cdylib` (Tauri mobile) are not
  produced. Development builds keep only line tables for our code and no debug info for
  dependencies (`[profile.dev]` in `src-tauri/Cargo.toml`).

### Brand assets (DECISIONS D35)
The bundle icons (`src-tauri/icons/`: PNG, ICO, ICNS), the installer bitmaps
(`src-tauri/installer/`: NSIS sidebar/header, WiX banner/dialog) and
`brand/cernux-social-preview.png` are generated from the official kit in `brand/`; never edit
them by hand:

```sh
scripts/gen-brand-assets.sh   # build image (resvg) + a throwaway Debian container (librsvg, Liberation Sans)
```

They always use the official palette: only the running app recolours its icons with the theme.

## Reproducible container (Linux + Windows cross-compile)
`build/docker/Dockerfile` (Debian 12: Rust, Node checksum-verified, Tauri Linux dependencies) builds
the Linux bundles against an older glibc for wider compatibility. `build/docker/Dockerfile.windows`
(Debian 13: NSIS ≥ 3.09 required by Tauri's installer template, LLVM/LLD/clang, `cargo-xwin`) builds
the Windows installer.

```sh
# (the image tags keep the project's former name; they are local build tools only)
docker build --network host -t ssh-client-build:local build/docker
docker build --network host -t ssh-client-build-win:local -f build/docker/Dockerfile.windows build/docker
scripts/build-in-docker.sh            # bump version, Linux + Windows, release/ + SHA256SUMS.txt
scripts/build-in-docker.sh linux      # deb, rpm, AppImage (bumps the version)
scripts/build-in-docker.sh windows    # NSIS setup.exe (bumps the version)
NO_BUMP=1 scripts/build-in-docker.sh  # rebuild the current version
```

Windows cross-compilation follows Tauri's documented, "less tested" path
(https://v2.tauri.app/distribute/windows-installer/): only the NSIS installer can be produced
(MSI requires WiX on Windows), and `cargo-xwin` downloads the Microsoft CRT/SDK headers
(Microsoft licence terms apply). For release builds prefer the Windows runner in CI.

## macOS
Apple's SDK and tooling only run on macOS, so `.app`/`.dmg` bundles cannot be produced from
Linux or Windows. Use the `release` GitHub Actions workflow (macOS runners for arm64 and x64)
or build on a Mac with `npm run tauri build -- --target aarch64-apple-darwin`.

## Releases
Push a tag `vX.Y.Z` → `.github/workflows/release.yml` builds Windows, Linux and macOS installers
into a draft GitHub release, adds build-provenance attestations, `SHA256SUMS.txt` and a CycloneDX
SBOM. The Windows installers are code-signed (below); the macOS ones are **not yet** (Apple
notarization has costs and requirements; see `docs/LIMITATIONS.md`). Never ask users to disable OS security globally.

**The AppImage.** Tauri's bundler downloads the programs that make it (and one of those, the runtime
that starts every AppImage) without checking them. `scripts/appimage.sh tools` downloads them first,
by SHA-256, and `check` stops the build if anything else was used. When an address has another file,
or a new Tauri uses other versions, the build (or the weekly CI) fails and names it: look at what
changed upstream, then update the list in the script. `libraries` installs Ubuntu's updates of the
libraries the AppImage carries. NSIS, WiX and the GStreamer plugin are checked by the bundler.

Verify a download:
```sh
sha256sum -c SHA256SUMS.txt --ignore-missing
gh attestation verify <file> --repo cernux/cernux
```

### Windows code signing (DECISIONS D51)
The `windows-installers` job signs with a Certum certificate kept in their cloud (SimplySign), using
[Jsign](https://ebourg.github.io/jsign/). It needs the secret `CERTUM_STOREPASS` in the `release`
**environment** (not a repository secret): `<SimplySign e-mail>|<secret>`, where the secret is the
one in the `otpauth://` link of the QR code that activates the SimplySign app. Whoever has it can
sign as the project: keep a copy in a password manager only. The release stops when anything is
unsigned, has no timestamp or is refused by Windows. Local builds are not signed.

### Update signing key (DECISIONS D40)
The workflow's `sign` job signs every installer for the in-app updater and writes `latest.json`,
which the app reads from the latest published release. It needs two repository secrets:
`TAURI_SIGNING_PRIVATE_KEY` (the content of the private key file) and
`TAURI_SIGNING_PRIVATE_KEY_PASSWORD`. The public key is `plugins.updater.pubkey` in
`src-tauri/tauri.conf.json`.

* Published releases are immutable and `v*` tags cannot be moved or deleted: a release that goes
  wrong gets a new version.
* Keep a copy of the private key and its password outside GitHub (a password manager). Without
  them, installed copies can no longer update themselves; users would have to reinstall once.
* To replace the key: publish one release, signed with the old key, whose `tauri.conf.json`
  carries the new public key; sign the following releases with the new key.
* Local builds never need the key (only the release workflow signs).
* The app reads another manifest when `CERNUX_UPDATE_URL=https://…/latest.json` is set (tests,
  private mirrors); packages must still be signed with the release key.
* Signatures name their version (`tauri signer sign --app-version`, required by
  `requireSignedVersion`).

## Automated GUI tests (Linux)
`scripts/test-e2e.sh` drives the real app through `tauri-driver` + WebKitWebDriver (W3C
WebDriver; `tests/e2e/run.mjs`, no npm dependencies) under Xvfb, against the disposable OpenSSH
container: 35 steps, from creating the vault and connecting (server key, password, sudo) to
tabs and detached windows, SFTP, fonts, backups, a simulated Proxmox VE source with a self-signed
certificate (`tests/e2e/mock-proxmox.mjs`), lock/unlock, restarts, the update check against a
simulated Releases page (`tests/e2e/update-cert.sh`) and, last, becoming root on a server whose
sudo asks for root's password, with the entry chosen from a simulated Bitwarden CLI
(`tests/e2e/fake-bw`) and remembered. Elements are found by
selectors and text, not screen coordinates. The tests make no assumption about the home folder
(CI starts with an empty one) and use a 1280x800 virtual screen. Requires the release binary
(`scripts/build-in-docker.sh linux`, or `npx tauri build --no-bundle`) and `tauri-driver`
(`cargo install tauri-driver --locked --version 2.2.0` in the build container). CI runs the same tests (job
`gui-e2e`). Native file dialogs (import picker, backup save/open) and dropping files from the
system cannot be driven by WebDriver and remain manual checks.

## Integration tests of the host sources
`scripts/test-sources-integration.sh` starts real Zabbix servers (7.0 LTS and 6.0 LTS: database,
server and web interface, official images pinned by digest) in containers that share one private
network with no outside access, fills them with fictitious hosts through the API
(`tests/sources/zabbix-provision.mjs`), and runs `zabbix_it` against them over HTTPS with a
self-signed certificate. `ZBX_VERSIONS=7.0` runs a single version.

## Demo video and website screenshots
`scripts/record-demo.sh` records the demo shown on the website and in the README: two disposable
containers (fictitious SSH servers on 10.20.0.x, and the app with a real KeePassXC and a demo
database) drive Cernux like a person would and record each scene with ffmpeg
(`tests/demo/`). The AI assistant in it is simulated: a small MCP client on the real `cernux mcp`
bridge, with the key Cernux gives it. `DEMO_MODE=setup` only takes screenshots, to check the flow.
Outputs go to `.cache/demo-out/`: one short video per feature in `final/clips/` (`hero.mp4` and
`ai.mp4` are each joined from several), the whole tour `final/cernux-tour.mp4`, the README GIF
`final/cernux-demo.gif`, and screenshots. `tests/demo/site-media.sh` copies them into the website:

```
docker run --rm --network none -v "$PWD:/work:ro" -v "$PWD/.cache/demo-out:/out:ro" \
  -v "$PWD/website:/site" --user "$(id -u)" cernux-demo bash /work/tests/demo/site-media.sh
```

## Third-party notices
`scripts/gen-third-party-notices.sh` writes `public/licenses/THIRD-PARTY.txt` (licences of every
crate and npm package compiled into the app, shown in Settings → About). Re-run it after any
dependency change; CI warns and the release build fails when it is stale. Never edit the file by hand.

## Manual GUI smoke test (Linux)
Performed once for v0.1.0 (the automated GUI tests now cover the same ground) in a clean `debian:bookworm-slim` container with Xvfb and `xdotool`:
install the `.deb` → create master password → import pasted inventory (3 hosts, 3 special
candidates, embedded password ignored) → manual connection to the disposable OpenSSH container →
host-key prompt (fingerprint matched `ssh-keygen -lf` on the server) → password → `sudo -i`
(uid 0) → lock → unlock (session and scrollback preserved) → detach to window → type →
re-attach → scan of `$HOME` and `/tmp` for plaintext secrets/IPs/names: none found.
Note: WebKitGTK under Xvfb may need `WEBKIT_DISABLE_DMABUF_RENDERER=1`.
