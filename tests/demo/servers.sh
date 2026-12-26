#!/usr/bin/env bash
# Demo "servers" container (root): fictitious hosts on the loopback interface of this container's
# own network namespace (--network none --cap-add NET_ADMIN), some files on them, and the demo
# SSH server in the foreground. The GUI container joins this network namespace only, so the
# servers' process list (htop in the demo) shows nothing of the recorder.
set -euo pipefail
ip link set lo up
# 10.20.0.7: the simulated Zabbix (below); 10.20.0.8: the simulated Proxmox VE node
# (tests/demo/mock-proxmox.mjs, in the GUI container).
for a in 10.20.0.5 10.20.0.7 10.20.0.8 10.20.0.11 10.20.0.12 10.20.0.13 10.20.0.21 10.20.0.22 10.20.0.31 10.30.0.11 10.30.0.21 10.30.0.31; do
  ip addr add "$a/32" dev lo
done
# sudo looks up the machine's own name (no DNS here).
echo "127.0.1.1 $(hostname)" >> /etc/hosts
ssh-keygen -A >/dev/null
for u in deploy admin; do
  install -d -o "$u" -g "$u" "/home/$u/app" "/home/$u/app/releases" "/home/$u/logs"
  printf 'APP_ENV=production\nWORKERS=4\nLOG_LEVEL=info\n' > "/home/$u/app/app.env"
  printf '#!/bin/sh\necho "deploying release $1"\n' > "/home/$u/app/deploy.sh"
  for d in 2026-11-24 2026-11-27 2026-11-30; do mkdir -p "/home/$u/app/releases/$d"; done
  # A job that takes about 40 s (the ai-watch clip).
  cat > "/home/$u/backup.sh" <<'JOB'
#!/bin/bash
for db in shop:412 blog:58 auth:23; do
  printf '%(%T)T  Dumping %-5s' -1 "${db%:*}"; sleep 10.5; echo " ok (${db#*:} MB)"
done
printf '%(%T)T  Compressing' -1; sleep 7; echo " ok"
echo "Backup finished: 3 databases, 0 errors"
JOB
  chmod 755 "/home/$u/backup.sh"
  head -c 180000 /dev/urandom | base64 > "/home/$u/logs/access.log"
  printf 'nginx 1.26\npostgresql 16\nredis 7\n' > "/home/$u/README.txt"
  chown -R "$u:$u" "/home/$u"
done
node /work/tests/demo/mock-zabbix.mjs >/tmp/zabbix.log 2>&1 &
touch /run/demo-ready
exec /usr/sbin/sshd -D -e -f /etc/ssh/demo_sshd_config
