# GUI end-to-end test runner (Linux): the app package + WebKitWebDriver + Xvfb + Node.
# Used by scripts/test-e2e.sh. Test data only (fictitious users), never real infrastructure.
# Base image pinned by digest; the tag is for readability (Dependabot proposes updates).
FROM debian:bookworm-slim@sha256:e67eeead736ff7bbe258ef088bff683635c561b1fcfefad0806c1df4ab49ce0e
RUN apt-get update && apt-get install -y --no-install-recommends \
      webkit2gtk-driver xvfb xauth dbus-x11 fonts-dejavu-core nodejs ca-certificates imagemagick x11-utils openssl \
      libwebkit2gtk-4.1-0 libgtk-3-0 libayatana-appindicator3-1 librsvg2-2 \
 && rm -rf /var/lib/apt/lists/*
# The test user gets the uid of the repository owner (scripts/test-e2e.sh passes it), so the
# screenshots and traces it writes to the mounted output directory need no world-writable mode.
ARG TESTER_UID=1000
RUN useradd -m -o -u "${TESTER_UID}" tester
