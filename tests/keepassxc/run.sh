#!/usr/bin/env bash
# Inside the container (unprivileged): KeePassXC with two open databases that both have an entry
# for 10.0.0.11, already paired. "work": access allowed and remembered; "home": KeePassXC asks
# each time, and it is refused here. Every question is counted in $ASKED.
set -euo pipefail
cd "$HOME"
XDG_RUNTIME_DIR="/tmp/xdg-$(id -u)"; export XDG_RUNTIME_DIR; mkdir -p -m 700 "$XDG_RUNTIME_DIR"
export ASKED="$HOME/asked.log"; : > "$ASKED"
b64uuid() { printf '%s' "$1" | base64; } # 16 characters = 16 bytes
# name, entry uuid, user, password, custom data of the entry
database() {
  local allowed=""
  [ -n "$5" ] && allowed="<CustomData><Item><Key>KeePassXC-Browser Settings</Key><Value>$5</Value></Item></CustomData>"
  cat > "$1.xml" <<XML
<?xml version="1.0" encoding="UTF-8"?>
<KeePassFile><Meta><Generator>test</Generator><DatabaseName>$1</DatabaseName>
<CustomData><Item><Key>KPXC_BROWSER_cernux</Key><Value>key-$1</Value></Item></CustomData></Meta>
<Root><Group><UUID>$(b64uuid "group-$1-0000000" | cut -c1-24)</UUID><Name>$1</Name>
<Entry><UUID>$(b64uuid "$2")</UUID>
<String><Key>Title</Key><Value>web ($1)</Value></String><String><Key>UserName</Key><Value>$3</Value></String>
<String><Key>Password</Key><Value>$4</Value></String><String><Key>URL</Key><Value>ssh://10.0.0.11</Value></String>
$allowed</Entry></Group></Root></KeePassFile>
XML
  printf 'db-pass\ndb-pass\n' | keepassxc-cli import -p "$1.xml" "$1.kdbx" >/dev/null
}
database work "entry-work-00000" root pw-work '{"Allow":["10.0.0.11"],"Deny":[],"Realm":""}'
database home "entry-home-00000" admin pw-home ""
mkdir -p "$HOME/.config/keepassxc"
cat > "$HOME/.config/keepassxc/keepassxc.ini" <<'INI'
[General]
ConfigVersion=2
UpdateCheckMessageShown=true

[Browser]
Enabled=true
AlwaysAllowAccess=false
SearchInAllDatabases=true
UpdateBinaryPath=false
ShowNotification=false

[GUI]
CheckForUpdates=false
ShowTrayIcon=false

[Security]
LockDatabaseIdle=false
INI
openbox >/dev/null 2>&1 &
printf 'db-pass\ndb-pass\n' | keepassxc --pw-stdin work.kdbx home.kdbx >kpxc.log 2>&1 &
# Refuse every access question, like the user who wants the other entry.
(
  while sleep 0.1; do
    for w in $(xdotool search --onlyvisible --name 'Browser Access Request' 2>/dev/null); do
      echo "$w" >> "$ASKED"
      sleep 1
      xdotool windowactivate --sync "$w" key Escape 2>/dev/null || true
      sleep 0.3
    done
  done
) &
SOCK=""
for _ in $(seq 100); do
  SOCK="$(find "$XDG_RUNTIME_DIR" /tmp -type s -name '*BrowserServer' 2>/dev/null | head -1)"
  [ -n "$SOCK" ] && break
  sleep 0.2
done
[ -n "$SOCK" ] || { echo "KeePassXC did not start:"; cat kpxc.log; exit 1; }
sleep 3
keepassxc --version || true
KPXC_IT_SOCKET="$SOCK" KPXC_IT_ASKED="$ASKED" "$TEST_BIN" --ignored --nocapture --test-threads=1 kpxc_real
