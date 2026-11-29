# Disposable OpenSSH server for integration tests ONLY (fictitious users/passwords).
# Base image pinned by digest; the tag is for readability (Dependabot proposes updates).
FROM debian:bookworm-slim@sha256:e67eeead736ff7bbe258ef088bff683635c561b1fcfefad0806c1df4ab49ce0e
RUN apt-get update && apt-get install -y --no-install-recommends openssh-server sudo \
 && rm -rf /var/lib/apt/lists/* \
 && useradd -m -s /bin/bash alice && echo 'alice:alice-pass-123' | chpasswd \
 && useradd -m -s /bin/bash bob && echo 'bob:bob-pass-123' | chpasswd \
 && useradd -m -s /bin/bash carol && echo 'carol:carol-pass-123' | chpasswd \
 && useradd -m -s /bin/bash dave && echo 'dave:dave-pass-123' | chpasswd \
 && echo 'alice ALL=(ALL) ALL' > /etc/sudoers.d/alice \
 && echo 'bob ALL=(ALL) NOPASSWD: ALL' > /etc/sudoers.d/bob \
 && echo 'carol ALL=(ALL) ALL' > /etc/sudoers.d/carol \
 && chmod 0440 /etc/sudoers.d/* && mkdir -p /run/sshd
# carol: key-only login (password disabled for SSH), password still needed for sudo.
# dave: key AND password required (AuthenticationMethods publickey,password).
RUN printf '%s\n' 'Port 2222' 'ListenAddress 127.0.0.1' 'UsePAM yes' 'PasswordAuthentication yes' \
      'KbdInteractiveAuthentication no' 'PermitRootLogin no' 'StrictModes no' \
      'AuthorizedKeysFile /keys/%u.pub' 'PrintMotd no' 'Subsystem sftp internal-sftp' 'Match User carol' '    PasswordAuthentication no' \
      'Match User dave' '    AuthenticationMethods publickey,password' > /etc/ssh/test_sshd_config
CMD ["/usr/sbin/sshd", "-D", "-e", "-f", "/etc/ssh/test_sshd_config"]
