#!/usr/bin/env bash
# Builds the demo videos from the clips recorded by demo.mjs (inside the demo image, see
# scripts/record-demo.sh): one short video per feature, each with a caption, plus:
#   final/clips/<name>.mp4  1280x800 H.264, one feature each (website)
#   final/clips/<name>.jpg  poster image of each clip (its last moment, without the caption)
#   final/clips/hero.mp4    the website's first video: Zabbix, two password managers, five tabs,
#                           separate windows (the first four clips, with cross-fades)
#   final/clips/ai.mp4      AI assistants: register one, its permissions per server, the question
#                           the first time, an approved command, Revoke (the ai-* clips)
#   final/cernux-tour.mp4   all the clips in a row, with cross-fades
#   final/cernux-demo.gif   the "two password managers" clip as a short loop (README)
set -euo pipefail
IN=/out/clips OUT=/out/final TMP=/tmp/video
mkdir -p "$OUT/clips" "$TMP"
FONT=/usr/share/fonts/opentype/inter/Inter-SemiBold.otf
NAMES=(zabbix pick tabs windows root sftp ai-add ai-host ai-ask ai-run ai-watch ai-stop sources import themes lock)
# DEMO_ONLY=<name>: only that clip (nothing is joined).
[ -z "${DEMO_ONLY:-}" ] || NAMES=("$DEMO_ONLY")
HERO=(zabbix pick tabs windows)
AI=(ai-add ai-host ai-ask ai-run ai-stop)
declare -A CAP=(
  [zabbix]="Add Zabbix: your hosts appear, with their names"
  [pick]="Two password managers know this server: pick one, it is remembered"
  [tabs]="Five servers, five tabs"
  [windows]="Or every terminal in its own window, and back"
  [import]="Paste or drop any inventory or log: the IPs become your host list"
  [root]="Root in one step: sudo -i with the same credential"
  [sftp]="SFTP on the same connection, without logging in again"
  [ai-add]="Register your AI assistant: it gets its own key"
  [ai-host]="Per server: ask me, allowed, or hidden from it"
  [ai-ask]="Not decided yet? The first time, Cernux asks you"
  [ai-run]="Each command waits for your OK, in a tab of its own"
  [ai-watch]="Ask your assistant to keep an eye on a terminal"
  [ai-stop]="Stop it or take the access back at any moment"
  [sources]="Proxmox VE or Zabbix: your list keeps itself up to date"
  [themes]="12 themes, and the logo follows them"
  [lock]="Locks itself after the minutes you choose"
)
dur() { ffprobe -v error -show_entries format=duration -of csv=p=0 "$1"; }
caption() {
  # Caption faded in at 0.4 s and out at 5.1 s, on the 2x recording scaled down.
  echo "scale=$1:$2:flags=lanczos,fps=30,drawtext=fontfile=$FONT:textfile=$TMP/$3.txt:fontsize=$4:fontcolor=0xE4EFE6:box=1:boxcolor=0x101915@0.9:boxborderw=$5:x=(w-text_w)/2:y=h-$6:alpha='if(lt(t,0.4),0,if(lt(t,0.9),(t-0.4)/0.5,if(lt(t,4.6),1,if(lt(t,5.1),(5.1-t)/0.5,0))))',format=yuv420p"
}
for n in "${NAMES[@]}"; do
  printf '%s' "${CAP[$n]}" > "$TMP/$n.txt"
  # One clip for the website: 1280x800, small file, plays at once (faststart).
  ffmpeg -loglevel error -y -i "$IN/$n.mkv" -vf "$(caption 1280 800 "$n" 28 16 110),fade=t=in:st=0:d=0.3" \
    -c:v libx264 -preset slow -crf 26 -profile:v high -pix_fmt yuv420p -movflags +faststart -an "$OUT/clips/$n.mp4"
  # Its poster: the last moment (the caption is gone by then).
  last=$(awk -v d="$(dur "$IN/$n.mkv")" 'BEGIN { printf "%.2f", (d > 1.5 ? d - 1.2 : 0) }')
  ffmpeg -loglevel error -y -ss "$last" -i "$IN/$n.mkv" -frames:v 1 -vf "scale=1280:800:flags=lanczos" -q:v 4 "$OUT/clips/$n.jpg"
  # High-quality intermediate for the tour and the GIF.
  ffmpeg -loglevel error -y -i "$IN/$n.mkv" -vf "$(caption 1920 1200 "$n" 40 24 160)" -c:v libx264 -preset medium -crf 14 -an "$TMP/$n.mp4"
done
[ -z "${DEMO_ONLY:-}" ] || exit 0
# Join clips with cross-fades: join <output> <crf> <dir> <names...> (prints the duration).
join() {
  local out="$1" crf="$2" dir="$3"; shift 3
  local names=("$@") FADE=0.4 inputs=() filter="" prev="0:v" offset=0 total
  for n in "${names[@]}"; do inputs+=(-i "$dir/$n.mp4"); done
  for i in $(seq 1 $((${#names[@]} - 1))); do
    offset=$(awk -v o="$offset" -v d="$(dur "$dir/${names[$((i - 1))]}.mp4")" -v f="$FADE" 'BEGIN { printf "%.3f", o + d - f }')
    filter+="[$prev][$i:v]xfade=transition=fade:duration=$FADE:offset=$offset[x$i];"
    prev="x$i"
  done
  total=$(awk -v o="$offset" -v d="$(dur "$dir/${names[-1]}.mp4")" 'BEGIN { printf "%.3f", o + d }')
  filter+="[$prev]fade=t=in:st=0:d=0.5,fade=t=out:st=$(awk -v t="$total" 'BEGIN { printf "%.3f", t - 0.8 }'):d=0.8,format=yuv420p[v]"
  ffmpeg -loglevel error -y "${inputs[@]}" -filter_complex "$filter" -map "[v]" \
    -c:v libx264 -preset slow -crf "$crf" -profile:v high -pix_fmt yuv420p -movflags +faststart -an "$out"
  echo "$total"
}
# The website's first video: the four parts of the story; its poster, the five separate windows.
echo "hero: $(join "$OUT/clips/hero.mp4" 26 "$OUT/clips" "${HERO[@]}")s"
ffmpeg -loglevel error -y -i /out/shots/windows.png -vf "scale=1280:800:flags=lanczos" -q:v 4 "$OUT/clips/hero.jpg"
# AI assistants in one video; its poster, a command waiting for approval.
echo "ai: $(join "$OUT/clips/ai.mp4" 26 "$OUT/clips" "${AI[@]}")s"
ffmpeg -loglevel error -y -i /out/shots/ai-approval.png -vf "scale=1280:800:flags=lanczos" -q:v 4 "$OUT/clips/ai.jpg"
# The whole tour.
total=$(join "$OUT/cernux-tour.mp4" 24 "$TMP" "${NAMES[@]}")
# README loop: two password managers, 960 px wide, 12 fps, optimised palette.
ffmpeg -loglevel error -y -ss 0.4 -t 14 -i "$TMP/pick.mp4" -vf "fps=12,scale=960:-1:flags=lanczos,split[a][b];[a]palettegen=stats_mode=diff:max_colors=128[p];[b][p]paletteuse=dither=bayer:bayer_scale=4:diff_mode=rectangle" "$OUT/cernux-demo.gif"
ls -la "$OUT" "$OUT/clips"
echo "tour: ${total}s"
