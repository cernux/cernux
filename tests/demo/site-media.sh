#!/usr/bin/env bash
# Website media from the demo output (inside the demo image): the short videos and their
# posters, the credentials screenshot and the theme thumbnails (WebP).
set -euo pipefail
IN=/out OUT=/site/media
mkdir -p "$OUT/clips"
# The Connect dialog with its KeePassXC results (and a little of the window around it).
convert "$IN/shots/credentials.png" -crop 1720x900+420+330 +repage -resize 1600x -quality 84 "$OUT/credentials.webp"
# Themes: the top-left corner (list, tabs, terminal) shows the theme at thumbnail size.
for t in cernux light midnight ember mint ocean; do
  convert "$IN/shots/theme-$t.png" -crop 1400x875+0+0 +repage -resize 1000x -quality 84 "$OUT/theme-$t.webp"
done
cp "$IN/final/clips/"*.mp4 "$IN/final/clips/"*.jpg "$OUT/clips/"
cp "$IN/final/cernux-tour.mp4" "$OUT/"
rm -f "$OUT/cernux-demo.mp4" "$OUT/poster.jpg"
ls -la "$OUT" "$OUT/clips"
