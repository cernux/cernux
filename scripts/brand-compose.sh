#!/usr/bin/env bash
# Runs INSIDE the throwaway container of scripts/gen-brand-assets.sh (librsvg, Liberation Sans,
# ImageMagick): composes the installer bitmaps and the social preview from the official SVGs.
set -euo pipefail
B=/work/brand
OUT=/work/src-tauri/installer
T=$(mktemp -d)
FONT="Arial, Helvetica, sans-serif"   # the logo's own font stack (Liberation Sans here)

# An official SVG as a nested <svg> at x,y, w pixels wide (height from its viewBox). Geometry and
# colours verbatim; the <style> block with the CSS variables is dropped (the attributes hold the
# same official colours). Optional px: size it is drawn at, for the optical stroke weight of
# small icons (same rule as brand.rs: strokes of at least 1.25 px).
nest() { # file x y w [px]
  local min=0
  if [ -n "${5:-}" ]; then min=$(awk -v p="$5" 'BEGIN { printf "%.2f", 1.25 * 280 / p }'); fi
  sed -e '/<style>/,/<\/style>/d' "$1" | X="$2" Y="$3" W="$4" MIN="$min" perl -pe '
    s{^<svg [^>]*viewBox="([^"]*)"[^>]*>}{
      my @v = split / /, $1;
      sprintf(q{<svg x="%s" y="%s" width="%s" height="%.2f" viewBox="%s">}, $ENV{X}, $ENV{Y}, $ENV{W}, $ENV{W} * $v[3] / $v[2], $1)
    }e;
    s{stroke-width="([\d.]+)"}{ sprintf(q{stroke-width="%s"}, $1 < $ENV{MIN} ? $ENV{MIN} : $1) }ge;
  '
}
svg_open() { echo "<svg xmlns=\"http://www.w3.org/2000/svg\" xmlns:xlink=\"http://www.w3.org/1999/xlink\" width=\"$1\" height=\"$2\" viewBox=\"0 0 $1 $2\">"; }
txt() { # x y size weight spacing fill anchor text
  echo "<text x=\"$1\" y=\"$2\" font-family=\"$FONT\" font-size=\"$3\" font-weight=\"$4\" letter-spacing=\"$5\" fill=\"$6\" text-anchor=\"$7\">$8</text>"
}
# Dark panel: icon, CERNUX and the tagline on two lines (the panel is too narrow for one).
panel() { # width height
  local w=$1 h=$2 cx=$(($1 / 2))
  echo "<rect width=\"$w\" height=\"$h\" fill=\"#101915\"/>"
  nest $B/cernux-icon-transparent.svg $((cx - 68)) $((h / 2 - 112)) 136
  txt $cx $((h / 2 + 56)) 24 600 4.5 "#E4EFE6" middle CERNUX
  txt $cx $((h / 2 + 78)) 7.6 400 1.4 "#97D8A7" middle "WHERE HOSTS"
  txt $cx $((h / 2 + 89)) 7.6 400 1.4 "#97D8A7" middle "MEET CREDENTIALS."
}
bmp() { # name: 24-bit BMP (what NSIS and WiX expect)
  rsvg-convert "$T/$1.svg" -o "$T/$1.png"
  convert "$T/$1.png" -background white -flatten -type TrueColor "BMP3:$OUT/$1.bmp"
}

{ svg_open 164 314; panel 164 314; echo "</svg>"; } >"$T/nsis-sidebar.svg"
{
  svg_open 150 57
  echo '<rect width="150" height="57" fill="#ffffff"/>'
  nest $B/cernux-icon.svg 6 6 45 45
  txt 59 35 16 600 2 "#101915" start CERNUX
  echo "</svg>"
} >"$T/nsis-header.svg"
{
  svg_open 493 58
  echo '<rect width="493" height="58" fill="#ffffff"/>'
  nest $B/cernux-icon.svg 441 7 44 44
  echo "</svg>"
} >"$T/wix-banner.svg"
{
  svg_open 493 312
  echo '<rect width="493" height="312" fill="#ffffff"/>'
  panel 164 312
  echo "</svg>"
} >"$T/wix-dialog.svg"
for f in nsis-sidebar nsis-header wix-banner wix-dialog; do bmp $f; done

{
  svg_open 1280 640
  echo '<rect width="1280" height="640" fill="#101915"/>'
  nest $B/cernux-logo.svg 360 97 560
  echo "</svg>"
} >"$T/social.svg"
rsvg-convert "$T/social.svg" -o "$B/cernux-social-preview.png"
# Contact sheet for a visual check (not committed).
convert "$T/nsis-sidebar.png" "$T/wix-dialog.png" -background "#808080" -splice 10x0 +append \
  \( "$T/nsis-header.png" "$T/wix-banner.png" -background "#808080" -splice 0x10 -append \) -append /work/.cache/brand-preview/installer-sheet.png 2>/dev/null || true
chown "$OWNER" "$OUT"/*.bmp "$B/cernux-social-preview.png" /work/.cache/brand-preview/installer-sheet.png 2>/dev/null || true
identify "$OUT"/*.bmp "$B/cernux-social-preview.png" | cut -d" " -f1-4
