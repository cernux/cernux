#!/usr/bin/env bash
# Builds the demo video from the clips recorded by demo.mjs (inside the demo image, see
# scripts/record-demo.sh): a caption per scene, cross-fades, then the web encodes:
#   final/cernux-demo.mp4   1920x1200 H.264 (website)
#   final/cernux-demo.gif   the connection scene as a short loop (README)
#   final/poster.jpg        the video's poster image
set -euo pipefail
IN=/out/clips OUT=/out/final TMP=/tmp/video
mkdir -p "$OUT" "$TMP"
FONT=/usr/share/fonts/opentype/inter/Inter-SemiBold.otf
W=1920 H=1200 FADE=0.4
NAMES=(1-unlock 2-import 3-connect 4-root 5-sftp 6-themes 7-lock)
declare -A CAP=(
  [1-unlock]="Cernux opens with its own master password"
  [2-import]="Paste or drop any inventory or log: the IPs become your host list"
  [3-connect]="The credentials come from KeePassXC: choose one and connect"
  [4-root]="Root in one step: sudo -i with the same credential"
  [5-sftp]="SFTP on the same connection, without logging in again"
  [6-themes]="12 themes, and the logo follows them"
  [7-lock]="Free and open source  ·  github.com/cernux/cernux"
)
dur() { ffprobe -v error -show_entries format=duration -of csv=p=0 "$1"; }
# 1) Each scene: scaled down from the 2x recording, caption faded in and out.
for n in "${NAMES[@]}"; do
  printf '%s' "${CAP[$n]}" > "$TMP/$n.txt"
  ffmpeg -loglevel error -y -i "$IN/$n.mkv" -vf "scale=$W:$H:flags=lanczos,fps=30,drawtext=fontfile=$FONT:textfile=$TMP/$n.txt:fontsize=40:fontcolor=0xE4EFE6:box=1:boxcolor=0x101915@0.9:boxborderw=24:x=(w-text_w)/2:y=h-160:alpha='if(lt(t,0.4),0,if(lt(t,0.9),(t-0.4)/0.5,if(lt(t,4.6),1,if(lt(t,5.1),(5.1-t)/0.5,0))))',format=yuv420p" \
    -c:v libx264 -preset medium -crf 12 -an "$TMP/$n.mp4"
done
# 2) Cross-fades between the scenes, fade in/out at both ends.
inputs=() filter="" prev="0:v" offset=0
for i in "${!NAMES[@]}"; do inputs+=(-i "$TMP/${NAMES[$i]}.mp4"); done
for i in $(seq 1 $((${#NAMES[@]} - 1))); do
  d=$(dur "$TMP/${NAMES[$((i - 1))]}.mp4")
  offset=$(awk -v o="$offset" -v d="$d" -v f="$FADE" 'BEGIN { printf "%.3f", o + d - f }')
  filter+="[$prev][$i:v]xfade=transition=fade:duration=$FADE:offset=$offset[x$i];"
  prev="x$i"
done
total=$(awk -v o="$offset" -v d="$(dur "$TMP/${NAMES[-1]}.mp4")" 'BEGIN { printf "%.3f", o + d }')
filter+="[$prev]fade=t=in:st=0:d=0.5,fade=t=out:st=$(awk -v t="$total" 'BEGIN { printf "%.3f", t - 0.8 }'):d=0.8,format=yuv420p[v]"
ffmpeg -loglevel error -y "${inputs[@]}" -filter_complex "$filter" -map "[v]" \
  -c:v libx264 -preset slow -crf 24 -profile:v high -pix_fmt yuv420p -movflags +faststart -an "$OUT/cernux-demo.mp4"
# 3) README loop: the connection scene, 960 px wide, 12 fps, optimised palette.
ffmpeg -loglevel error -y -ss 0.8 -t 13 -i "$TMP/3-connect.mp4" -vf "fps=12,scale=960:-1:flags=lanczos,split[a][b];[a]palettegen=stats_mode=diff:max_colors=128[p];[b][p]paletteuse=dither=bayer:bayer_scale=4:diff_mode=rectangle" "$OUT/cernux-demo.gif"
# 4) Poster: the terminal moment of the connection scene.
ffmpeg -loglevel error -y -i /out/shots/terminal.png -vf "scale=$W:$H:flags=lanczos" -q:v 3 "$OUT/poster.jpg"
ls -la "$OUT"
echo "duration: ${total}s"
