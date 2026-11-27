# Disposable OpenSSH server for integration tests ONLY (fictitious users/passwords).
FROM debian:bookworm-slim
RUN apt-get update && apt-get install -y --no-install-recommends openssh-server sudo \
 && rm -rf /var/lib/apt/lists/* \
 && useradd -m -s /bin/bash alice && echo 'alice:alice-pass-123' | chpasswd \
 && useradd -m -s /bin/bash bob && echo 'bob:bob-pass-123' | chpasswd \
 && echo 'alice ALL=(ALL) ALL' > /etc/sudoers.d/alice \
 && echo 'bob ALL=(ALL) NOPASSWD: ALL' > /etc/sudoers.d/bob \
 && chmod 0440 /etc/sudoers.d/* && mkdir -p /run/sshd
CMD ["/usr/sbin/sshd", "-D", "-e", "-p", "2222", "-o", "ListenAddress=127.0.0.1", \
     "-o", "PasswordAuthentication=yes", "-o", "KbdInteractiveAuthentication=no", \
     "-o", "PermitRootLogin=no", "-o", "StrictModes=no", "-o", "AuthorizedKeysFile=/keys/%u.pub"]
