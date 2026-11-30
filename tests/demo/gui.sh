#!/usr/bin/env bash
# Demo GUI part (unprivileged user): KeePassXC with a demo database (browser integration on, no
# confirmation prompts), a 2560x1600 virtual screen at 2x scale, tauri-driver, then demo.mjs.
set -euo pipefail
cd "$HOME"
export XDG_RUNTIME_DIR="/tmp/xdg-$(id -u)" && mkdir -p -m 700 "$XDG_RUNTIME_DIR"
DB="$HOME/Demo.kdbx" DBPW="demo-db-pass"
printf '%s\n%s\n' "$DBPW" "$DBPW" | keepassxc-cli db-create -p "$DB" >/dev/null 2>&1
printf '%s\n' "$DBPW" | keepassxc-cli mkdir "$DB" Servers >/dev/null 2>&1
add() { printf '%s\n%s\n' "$DBPW" "$4" | keepassxc-cli add -q -u "$2" --url "$3" -p "$DB" "Servers/$1" >/dev/null 2>&1; }
add "web01 - deploy" deploy ssh://10.20.0.11 Dem0-deploy-Pass
add "web02 - deploy" deploy ssh://10.20.0.12 Dem0-deploy-Pass
add "web03 - deploy" deploy ssh://10.20.0.13 Dem0-deploy-Pass
add "web01 - admin" admin ssh://10.20.0.11 Dem0-admin-Pass
add "db01 - admin" admin ssh://10.20.0.21 Dem0-admin-Pass
add "cache01 - deploy" deploy ssh://10.20.0.31 Dem0-deploy-Pass
mkdir -p "$HOME/.config/keepassxc"
cat > "$HOME/.config/keepassxc/keepassxc.ini" <<'INI'
[General]
ConfigVersion=2
UpdateCheckMessageShown=true

[Browser]
Enabled=true
AlwaysAllowAccess=true
UpdateBinaryPath=false
ShowNotification=false

[GUI]
CheckForUpdates=false
ShowTrayIcon=false
ApplicationTheme=dark

[Security]
LockDatabaseIdle=false
INI
# Local "inventory" files the demo imports (fictitious hosts).
mkdir -p "$HOME/inventories" "$HOME/Documents" "$HOME/Downloads" "$HOME/Projects"
cp /work/tests/demo/inventory-production.ini "$HOME/inventories/production.ini"
# Look of a typical desktop: Inter as the interface font, dark preference (the app then starts in
# its official Cernux theme), Adwaita cursors at 2x.
mkdir -p "$HOME/.config/gtk-3.0" "$HOME/.config/fontconfig"
printf '[Settings]\ngtk-font-name=Inter 10\ngtk-application-prefer-dark-theme=1\ngtk-cursor-theme-name=Adwaita\ngtk-cursor-theme-size=48\n' > "$HOME/.config/gtk-3.0/settings.ini"
cat > "$HOME/.config/fontconfig/fonts.conf" <<'FC'
<?xml version="1.0"?>
<!DOCTYPE fontconfig SYSTEM "fonts.dtd">
<fontconfig>
  <alias><family>sans-serif</family><prefer><family>Inter</family></prefer></alias>
  <alias><family>system-ui</family><prefer><family>Inter</family></prefer></alias>
</fontconfig>
FC
# The simulated Proxmox VE node, with its own self-signed certificate (confirmed in the video).
openssl req -x509 -newkey rsa:2048 -nodes -days 2 -subj "/CN=pve1" -addext "subjectAltName=DNS:pve1,IP:10.20.0.8" \
  -keyout "$HOME/pve.key" -out "$HOME/pve.crt" 2>/dev/null
PVE_CERT="$HOME/pve.crt" PVE_KEY="$HOME/pve.key" node /work/tests/demo/mock-proxmox.mjs >/tmp/pve.log 2>&1 &
Xvfb :99 -screen 0 2560x1600x24 -dpi 192 -nolisten tcp >/dev/null 2>&1 &
sleep 1
export DISPLAY=:99 WEBKIT_DISABLE_DMABUF_RENDERER=1 GDK_SCALE=2 XCURSOR_THEME=Adwaita XCURSOR_SIZE=48
eval "$(dbus-launch --sh-syntax)"
printf '%s\n' "$DBPW" | QT_SCALE_FACTOR=2 keepassxc --pw-stdin "$DB" >/tmp/keepassxc.log 2>&1 &
sleep 3
/work/.cache/cargo/bin/tauri-driver --port 4444 >/tmp/driver.log 2>&1 &
sleep 2
node /work/tests/demo/demo.mjs || { echo "--- driver log"; tail -20 /tmp/driver.log; echo "--- keepassxc log"; tail -20 /tmp/keepassxc.log; exit 1; }
