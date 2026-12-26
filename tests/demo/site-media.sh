#!/usr/bin/env bash
# Website media from the demo output (inside the demo image): the short videos and their
# posters, the credentials screenshot and the theme thumbnails (WebP).
set -euo pipefail
IN=/out OUT=/site/media
mkdir -p "$OUT/clips"
# The Connect dialog with its KeePassXC results (and a little of the window around it).
convert "$IN/shots/credentials.png" -crop 2760x1600+60+120 +repage -resize 1600x -quality 84 "$OUT/credentials.webp"
# Themes: the top-left corner (list, tabs, terminal; below the window title bar) shows the theme at
# thumbnail size.
for t in cernux light midnight ember mint ocean; do
  convert "$IN/shots/theme-$t.png" -crop 2700x1688+0+50 +repage -resize 1000x -quality 84 "$OUT/theme-$t.webp"
done
rm -rf "$OUT/clips" && mkdir -p "$OUT/clips"
for n in hero ai ai-watch root sftp sources import themes lock; do
  cp "$IN/final/clips/$n.mp4" "$IN/final/clips/$n.jpg" "$OUT/clips/"
done
cp "$IN/final/cernux-tour.mp4" "$OUT/"
rm -f "$OUT/cernux-demo.mp4" "$OUT/poster.jpg"
ls -la "$OUT" "$OUT/clips"
