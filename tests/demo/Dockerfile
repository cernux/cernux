# Demo recorder (Linux): the app + WebKitWebDriver + Xvfb, a disposable OpenSSH server answering on
# fictitious addresses, a real KeePassXC with a demo database, Openbox (window frames like on a
# desktop), ffmpeg and xdotool. Used by
# scripts/record-demo.sh to make the screenshots and the video of the website and README.
# Fictitious data only (RFC 1918 test addresses inside the container's own network namespace,
# demo users and passwords); the container runs without any outside network.
# Base image pinned by digest; the tag is for readability (Dependabot proposes updates).
FROM debian:bookworm-slim@sha256:e67eeead736ff7bbe258ef088bff683635c561b1fcfefad0806c1df4ab49ce0e
RUN apt-get update && apt-get install -y --no-install-recommends \
      webkit2gtk-driver xvfb xauth dbus-x11 nodejs ca-certificates imagemagick x11-utils xdotool \
      libwebkit2gtk-4.1-0 libgtk-3-0 libayatana-appindicator3-1 librsvg2-2 adwaita-icon-theme \
      fonts-inter fonts-dejavu-core keepassxc ffmpeg \
      openssh-server sudo iproute2 htop procps less openssl openbox xterm \
 && rm -rf /var/lib/apt/lists/*
# Demo user that runs the GUI: the uid of the repository owner (scripts/record-demo.sh passes it),
# so the recordings it writes to the mounted output directory need no world-writable mode.
ARG TESTER_UID=1000
RUN useradd -m -o -u "${TESTER_UID}" tester
# Demo SSH accounts (fictitious): deploy (sudo with its password), admin (sudo with its password).
RUN useradd -m -s /bin/bash deploy && echo 'deploy:Dem0-deploy-Pass' | chpasswd \
 && useradd -m -s /bin/bash admin && echo 'admin:Dem0-admin-Pass' | chpasswd \
 && echo 'deploy ALL=(ALL) ALL' > /etc/sudoers.d/deploy && echo 'admin ALL=(ALL) ALL' > /etc/sudoers.d/admin \
 && chmod 0440 /etc/sudoers.d/* && mkdir -p /run/sshd
# No login banner (Debian's motd would print the kernel of the machine running the demo).
RUN sed -i '/pam_motd/d' /etc/pam.d/sshd && rm -f /etc/motd /etc/update-motd.d/*
# A demo certificate authority, trusted by this image, and the certificate of the simulated
# Zabbix server (10.20.0.7) it signed: in the video, Zabbix connects without a certificate prompt.
RUN mkdir -p /etc/cernux-demo && cd /etc/cernux-demo \
 && openssl req -x509 -newkey rsa:2048 -nodes -days 3650 -subj "/CN=Cernux demo CA" -keyout ca.key -out ca.crt 2>/dev/null \
 && openssl req -newkey rsa:2048 -nodes -subj "/CN=zabbix" -addext "subjectAltName=IP:10.20.0.7" \
      -addext "extendedKeyUsage=serverAuth" -addext "basicConstraints=CA:FALSE" -keyout zbx.key -out zbx.csr 2>/dev/null \
 && openssl x509 -req -in zbx.csr -CA ca.crt -CAkey ca.key -CAcreateserial -days 3650 -copy_extensions copy -out zbx.crt 2>/dev/null \
 && cp ca.crt /usr/local/share/ca-certificates/cernux-demo-ca.crt && update-ca-certificates >/dev/null && rm -f ca.key zbx.csr
COPY sshd_config /etc/ssh/demo_sshd_config
COPY bashrc-demo /etc/profile.d/zz-demo-prompt.sh
# The demo prompt must survive the users' own ~/.bashrc and `sudo -i` (which resets the environment).
RUN for h in /home/deploy /home/admin /root; do echo '. /etc/profile.d/zz-demo-prompt.sh' >> "$h/.bashrc"; done \
 && echo 'Defaults env_keep += "SSH_CONNECTION"' > /etc/sudoers.d/zz-demo-env && chmod 0440 /etc/sudoers.d/zz-demo-env
