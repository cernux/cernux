#!/usr/bin/env bash
# What goes into the Linux AppImage besides Cernux: programs that the Tauri bundler would download
# without checking them, and libraries of the computer that builds it.
#   scripts/appimage.sh libraries   -> (Ubuntu/Debian, root) update the libraries it will carry
#   scripts/appimage.sh tools       -> before the build: download the programs, each with the
#                                      SHA-256 below, to where the bundler looks for them. Prints the
#                                      path of the AppImage runtime, for LDAI_RUNTIME_FILE
#   scripts/appimage.sh check FILE  -> after the build: nothing else was downloaded, and FILE (the
#                                      AppImage) starts with that runtime
# The bundler checks by itself what it downloads for the other installers (NSIS, WiX, GStreamer).
set -euo pipefail

# SHA-256, path in the bundler's folder, address. When Tauri changes the versions it uses, `check`
# stops the build and names the new files. The runtime has no fixed address with its fix of
# 2026-09-28 (private folders for extracted files): when that address has another file, `tools`
# stops. Look at what changed upstream before changing a checksum.
FILES="
f30140a43a0a59e46db21bdefdf749b9e9f2c6946e92afabbacf98b8ae73fb4f AppRun-x86_64 https://github.com/tauri-apps/binary-releases/releases/download/apprun-old/AppRun-x86_64
36a2d7e274d12e1050d0e9ecfe11d339ed54720b2bec464c286d53f8b07f5c62 linuxdeploy-07333c6-x86_64/linuxdeploy-07333c6-x86_64.AppImage https://github.com/tauri-apps/binary-releases/releases/download/linuxdeploy-07333c6/linuxdeploy-x86_64.AppImage
992d502a248e14ab185448ddf6f6e7d25558cb84d4623c354c3af350c25fccb3 linuxdeploy-plugin-appimage-x86_64/linuxdeploy-plugin-appimage.AppImage https://github.com/linuxdeploy/linuxdeploy-plugin-appimage/releases/download/1-alpha-20250213-1/linuxdeploy-plugin-appimage-x86_64.AppImage
617aa77314d57c8b8e4fae9c3f0b35af7b30d5529cb69e98f64f92510ed98a46 cernux/runtime-x86_64 https://github.com/AppImage/type2-runtime/releases/download/continuous/runtime-x86_64
"
DIR="${XDG_CACHE_HOME:-$HOME/.cache}/tauri"
RUNTIME="$DIR/cernux/runtime-x86_64"
STAMP="$DIR/cernux/ready"
# The packages of the build (release.yml): the libraries come from them and what they depend on.
PACKAGES="libwebkit2gtk-4.1-dev libappindicator3-dev librsvg2-dev"

fail() { echo "appimage.sh: $*" >&2; if [ -n "${GITHUB_ACTIONS:-}" ]; then echo "::error::appimage.sh: $*" >&2; fi; exit 1; }
sum() { sha256sum -- "$1" | cut -d' ' -f1; }
each() { while read -r want path url; do [ -z "$want" ] || "$1" "$want" "$path" "$url"; done <<<"$FILES"; }

get() {
  local want="$1" file="$DIR/$2" url="$3" got
  if [ ! -f "$file" ] || [ "$(sum "$file")" != "$want" ]; then
    mkdir -p "$(dirname "$file")"
    curl -fsSL --proto '=https' --proto-redir '=https' --retry 3 -o "$file.new" "$url" || fail "cannot download $url"
    got="$(sum "$file.new")"
    if [ "$got" != "$want" ]; then rm -f "$file.new"; fail "$url is not the file that was checked (SHA-256 $got, expected $want)"; fi
    mv -f "$file.new" "$file"
  fi
  chmod 755 "$file"
}
same() { [ "$(sum "$DIR/$2")" = "$1" ] || fail "$2 changed during the build"; }

case "${1:-}" in
  libraries)
    # shellcheck disable=SC2086
    names="$(apt-cache depends --recurse --installed --no-suggests --no-conflicts --no-breaks --no-replaces --no-enhances $PACKAGES | sed -n 's/^\([a-z0-9][^ ]*\)$/\1/p' | sort -u)"
    [ -n "$names" ] || fail "no packages found"
    # Only those installed, also if held (the list has virtual names too).
    # shellcheck disable=SC2086
    installed="$(dpkg-query -W -f '${db:Status-Abbrev} ${binary:Package}\n' $names 2>/dev/null | sed -n 's/^.i *//p' | sort -u)" || true
    [ -n "$installed" ] || fail "the packages are not installed: $PACKAGES"
    # shellcheck disable=SC2086
    DEBIAN_FRONTEND=noninteractive apt-get install -y --only-upgrade --allow-change-held-packages $installed
    ;;
  tools)
    each get
    touch "$STAMP"
    echo "$RUNTIME"
    ;;
  check)
    app="${2:?usage: $0 check FILE.AppImage}"
    [ -f "$STAMP" ] || fail "run '$0 tools' before the build"
    each same
    # Folders whose files the bundler checks itself.
    new="$(find "$DIR" \( -path "$DIR/gstreamer-1.0" -o -path "$DIR/NSIS" -o -path "$DIR/WixTools*" \) -prune -o -type f -newer "$STAMP" -print)"
    [ -z "$new" ] || fail "the bundler downloaded files that nobody checked: $new"
    # appimagetool only fills in the runtime's field for the AppImage's MD5 (16 bytes).
    size="$(stat -c %s "$RUNTIME")"
    [ "$(stat -c %s "$app")" -gt "$size" ] || fail "$app is not an AppImage"
    differ="$(head -c "$size" "$app" | cmp -l - "$RUNTIME" | wc -l)" || true
    [ "$differ" -le 16 ] || fail "$app starts with another runtime ($differ bytes differ)"
    echo "AppImage: programs and runtime are the ones checked"
    ;;
  *) echo "usage: $0 libraries|tools|check FILE" >&2; exit 2 ;;
esac
