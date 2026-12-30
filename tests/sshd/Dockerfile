# Disposable OpenSSH server for integration tests ONLY (fictitious users/passwords).
# Base image pinned by digest; the tag is for readability (Dependabot proposes updates).
FROM debian:bookworm-slim@sha256:8fc23199a66929a35c183c2592c022cd5a99f07fd512fc0e1b9cee4b7329fe2c
RUN apt-get update && apt-get install -y --no-install-recommends openssh-server sudo \
 && rm -rf /var/lib/apt/lists/* \
 && useradd -m -s /bin/bash alice && echo 'alice:alice-pass-123' | chpasswd \
 && useradd -m -s /bin/bash bob && echo 'bob:bob-pass-123' | chpasswd \
 && useradd -m -s /bin/bash carol && echo 'carol:carol-pass-123' | chpasswd \
 && useradd -m -s /bin/bash dave && echo 'dave:dave-pass-123' | chpasswd \
 && useradd -m -s /bin/bash erin && echo 'erin:erin-pass-123' | chpasswd \
 && useradd -m -s /bin/bash frank && echo 'frank:frank-pass-123' | chpasswd \
 && useradd -m -s /bin/bash gina && echo 'gina:gina-pass-123' | chpasswd \
 && useradd -m -s /bin/bash henry && echo 'henry:henry-pass-123' | chpasswd \
 && useradd -m -s /bin/bash ivan && echo 'ivan:ivan-pass-123' | chpasswd \
 && echo 'root:root-pass-123' | chpasswd \
 && echo 'alice ALL=(ALL) ALL' > /etc/sudoers.d/alice \
 && echo 'bob ALL=(ALL) NOPASSWD: ALL' > /etc/sudoers.d/bob \
 && echo 'carol ALL=(ALL) ALL' > /etc/sudoers.d/carol \
 && echo 'erin ALL=(ALL) NOPASSWD: /bin/bash, /usr/bin/bash' > /etc/sudoers.d/erin \
 && echo 'frank ALL=(ALL) NOPASSWD: /bin/su -, /usr/bin/su -' > /etc/sudoers.d/frank \
 && printf '%s\n' 'Defaults:gina rootpw' 'gina ALL=(ALL) ALL' > /etc/sudoers.d/gina \
 && chmod 0440 /etc/sudoers.d/* && mkdir -p /run/sshd
# carol: key-only login (password disabled for SSH), password still needed for sudo.
# dave: key AND password required (AuthenticationMethods publickey,password).
# henry: password first, then the key (AuthenticationMethods password,publickey).
# ivan: no tunnels (AllowTcpForwarding no).
# erin: sudo without a password only for the shell (sudo -i / sudo -s); frank: only for
# "sudo su -"; gina: sudo asks for root's password (rootpw), so her own is rejected; root's
# password is for the "su -" and gina tests (root cannot log in over SSH).
RUN printf '%s\n' 'Port 2222' 'ListenAddress 127.0.0.1' 'UsePAM yes' 'PasswordAuthentication yes' \
      'KbdInteractiveAuthentication no' 'PermitRootLogin no' 'StrictModes no' \
      'AuthorizedKeysFile /keys/%u.pub .ssh/authorized_keys' 'PrintMotd no' 'Subsystem sftp internal-sftp' 'Match User carol' '    PasswordAuthentication no' \
      'Match User dave' '    AuthenticationMethods publickey,password' \
      'Match User henry' '    AuthenticationMethods password,publickey' \
      'Match User ivan' '    AllowTcpForwarding no' > /etc/ssh/test_sshd_config
CMD ["/usr/sbin/sshd", "-D", "-e", "-f", "/etc/ssh/test_sshd_config"]
