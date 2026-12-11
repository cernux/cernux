#!/usr/bin/env bash
# Demo GUI part (unprivileged user): KeePassXC with a demo database (browser integration on, no
# confirmation prompts), a 2880x1800 virtual screen at 2x scale (1440x900: five terminals fit
# side by side in "separate windows" mode), tauri-driver, then demo.mjs.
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
# Window frames as on a desktop (Openbox, a plain dark theme sized for 2x): in "separate windows"
# mode each terminal is visibly its own window.
mkdir -p "$HOME/.config/openbox" "$HOME/.themes/Demo/openbox-3"
cat > "$HOME/.themes/Demo/openbox-3/themerc" <<'THEME'
border.width: 2
padding.width: 12
padding.height: 8
window.handle.width: 0
window.client.padding.width: 0
window.client.padding.height: 0
window.label.text.justify: center
window.active.border.color: #2f4a3c
window.inactive.border.color: #1e2b25
window.active.title.separator.color: #2f4a3c
window.inactive.title.separator.color: #1e2b25
window.active.title.bg: flat solid
window.active.title.bg.color: #22352c
window.inactive.title.bg: flat solid
window.inactive.title.bg.color: #18231e
window.active.label.bg: parentrelative
window.inactive.label.bg: parentrelative
window.active.label.text.color: #e4efe6
window.inactive.label.text.color: #9fb3a7
window.active.button.unpressed.bg: parentrelative
window.active.button.unpressed.image.color: #c9d8ce
window.active.button.pressed.bg: flat solid
window.active.button.pressed.bg.color: #2f4a3c
window.active.button.hover.bg: flat solid
window.active.button.hover.bg.color: #2f4a3c
window.active.button.disabled.bg: parentrelative
window.active.button.disabled.image.color: #5c6f64
window.inactive.button.unpressed.bg: parentrelative
window.inactive.button.unpressed.image.color: #7b8f83
window.inactive.button.pressed.bg: parentrelative
window.inactive.button.hover.bg: parentrelative
window.inactive.button.disabled.bg: parentrelative
window.active.handle.bg: flat solid
window.active.handle.bg.color: #22352c
window.inactive.handle.bg: flat solid
window.inactive.handle.bg.color: #18231e
window.active.grip.bg: flat solid
window.active.grip.bg.color: #22352c
window.inactive.grip.bg: flat solid
window.inactive.grip.bg.color: #18231e
menu.border.color: #2f4a3c
menu.title.bg: flat solid
menu.title.bg.color: #22352c
menu.title.text.color: #e4efe6
menu.items.bg: flat solid
menu.items.bg.color: #18231e
menu.items.text.color: #e4efe6
menu.items.active.bg: flat solid
menu.items.active.bg.color: #2f4a3c
menu.items.active.text.color: #e4efe6
osd.border.color: #2f4a3c
osd.bg: flat solid
osd.bg.color: #18231e
osd.label.text.color: #e4efe6
THEME
cat > "$HOME/.config/openbox/rc.xml" <<'RC'
<?xml version="1.0" encoding="UTF-8"?>
<openbox_config xmlns="http://openbox.org/3.4/rc">
  <focus><focusNew>yes</focusNew><followMouse>no</followMouse></focus>
  <placement><policy>Smart</policy><center>yes</center></placement>
  <theme>
    <name>Demo</name>
    <titleLayout>LIMC</titleLayout>
    <keepBorder>yes</keepBorder>
    <animateIconify>no</animateIconify>
    <font place="ActiveWindow"><name>Inter</name><size>10</size><weight>bold</weight></font>
    <font place="InactiveWindow"><name>Inter</name><size>10</size><weight>normal</weight></font>
  </theme>
  <desktops><number>1</number></desktops>
  <margins><top>0</top><bottom>0</bottom><left>0</left><right>0</right></margins>
  <keyboard></keyboard>
  <mouse><dragThreshold>8</dragThreshold><doubleClickTime>300</doubleClickTime></mouse>
</openbox_config>
RC
Xvfb :99 -screen 0 2880x1800x24 -dpi 192 -nolisten tcp >/dev/null 2>&1 &
sleep 1
export DISPLAY=:99 WEBKIT_DISABLE_DMABUF_RENDERER=1 GDK_SCALE=2 XCURSOR_THEME=Adwaita XCURSOR_SIZE=48
eval "$(dbus-launch --sh-syntax)"
openbox >/tmp/openbox.log 2>&1 &
sleep 1
printf '%s\n' "$DBPW" | QT_SCALE_FACTOR=2 keepassxc --pw-stdin "$DB" >/tmp/keepassxc.log 2>&1 &
sleep 3
# The app where a user would have it (its path shows in Settings › AI assistants › Set up…).
install -D -m 755 /work/src-tauri/target/release/cernux "$HOME/.local/bin/cernux"
export DEMO_APP="$HOME/.local/bin/cernux"
/work/.cache/cargo/bin/tauri-driver --port 4444 >/tmp/driver.log 2>&1 &
sleep 2
node /work/tests/demo/demo.mjs || { echo "--- driver log"; tail -20 /tmp/driver.log; echo "--- keepassxc log"; tail -20 /tmp/keepassxc.log; exit 1; }
