# A real KeePassXC (Debian 12's, 2.7.4) for scripts/test-keepassxc.sh. Fictitious data only.
# Base image pinned by digest; the tag is for readability (Dependabot proposes updates).
FROM debian:bookworm-slim@sha256:8fc23199a66929a35c183c2592c022cd5a99f07fd512fc0e1b9cee4b7329fe2c
RUN apt-get update && apt-get install -y --no-install-recommends \
      keepassxc xvfb xauth dbus-x11 xdotool openbox ca-certificates fonts-dejavu-core \
      libwebkit2gtk-4.1-0 libgtk-3-0 libayatana-appindicator3-1 librsvg2-2 \
 && rm -rf /var/lib/apt/lists/*
ARG TESTER_UID=1000
RUN useradd -m -o -u "${TESTER_UID}" tester
