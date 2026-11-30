#!/usr/bin/env bash
# Website media from the demo output (inside the demo image): screenshots as 1600 px WebP, the
# SFTP window cropped from the screen, the video, its poster and the README loop.
set -euo pipefail
IN=/out OUT=/site/media
mkdir -p "$OUT"
for n in root terminal import lock; do
  [ -f "$IN/shots/$n.png" ] && convert "$IN/shots/$n.png" -resize 1600x -quality 82 "$OUT/$n.webp"
done
# The Connect dialog with its KeePassXC results (and a little of the window around it).
convert "$IN/shots/credentials.png" -crop 1720x900+420+330 +repage -resize 1600x -quality 84 "$OUT/credentials.webp"
# Themes: the top-left corner (list, tabs, terminal) shows the theme at thumbnail size.
for t in cernux light midnight ember mint ocean; do
  convert "$IN/shots/theme-$t.png" -crop 1400x875+0+0 +repage -resize 1000x -quality 84 "$OUT/theme-$t.webp"
done
# The SFTP window is placed at (110, 50) logical, 1060x700, on the 2x screen.
convert "$IN/shots/sftp.png" -crop 2120x1400+220+100 +repage -resize 1600x -quality 82 "$OUT/sftp.webp"
cp "$IN/final/cernux-demo.mp4" "$IN/final/poster.jpg" "$OUT/"
ls -la "$OUT"
