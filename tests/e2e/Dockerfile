# GUI end-to-end test runner (Linux): the app package + WebKitWebDriver + Xvfb + Node.
# Used by scripts/test-e2e.sh. Test data only (fictitious users), never real infrastructure.
FROM debian:bookworm-slim
RUN apt-get update && apt-get install -y --no-install-recommends \
      webkit2gtk-driver xvfb xauth dbus-x11 fonts-dejavu-core nodejs ca-certificates imagemagick x11-utils \
      libwebkit2gtk-4.1-0 libgtk-3-0 libayatana-appindicator3-1 librsvg2-2 \
 && rm -rf /var/lib/apt/lists/* && useradd -m tester
