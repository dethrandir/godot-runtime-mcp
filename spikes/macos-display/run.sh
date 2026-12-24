#!/usr/bin/env bash
# macOS focus/render spike. Runs on a GitHub macOS runner; every result is written to $OUT.
set -uo pipefail
HERE=$(cd "$(dirname "$0")" && pwd)
OUT=${OUT:-$HERE/out}
mkdir -p "$OUT"
GODOT_VERSION=${GODOT_VERSION:-4.8-stable}
PROJECT=$HERE/project
WORK=${RUNNER_TEMP:-/tmp}/spike
mkdir -p "$WORK"

echo "== environment" | tee "$OUT/env.txt"
{
  sw_vers; uname -m
  echo "-- managername: $(launchctl managername 2>&1)"
  echo "-- whoami: $(whoami) console: $(stat -f %Su /dev/console)"
  echo "-- displays"; system_profiler SPDisplaysDataType 2>&1 | head -40
  echo "-- front: $(lsappinfo front 2>&1)"
  echo "-- apps"; lsappinfo list 2>&1 | grep -i '^ *[0-9]*)' | head -20
} >>"$OUT/env.txt" 2>&1
screencapture -x "$OUT/env_screen.png" >>"$OUT/env.txt" 2>&1 || echo "screencapture failed" >>"$OUT/env.txt"

clang "$HERE/curpos.c" -framework ApplicationServices -o "$WORK/curpos" 2>&1 | tee -a "$OUT/env.txt"
echo "== fetch godot"
arch=$(uname -m)
base=https://github.com/godotengine/godot/releases/download/$GODOT_VERSION
for name in "Godot_v${GODOT_VERSION}_macos.${arch}.zip" "Godot_v${GODOT_VERSION}_macos.universal.zip"; do
  if curl -fsSL -o "$WORK/godot.zip" "$base/$name"; then echo "downloaded $name"; break; fi
done
unzip -q -o "$WORK/godot.zip" -d "$WORK/godot"
APP=$(find "$WORK/godot" -maxdepth 1 -name '*.app' | head -1)
BIN=$APP/Contents/MacOS/Godot
{ echo "app=$APP"; codesign -dv --entitlements :- "$APP" 2>&1 | head -40; "$BIN" --version; } >>"$OUT/env.txt" 2>&1

echo "== build inject dylib"
DYLIB=$WORK/libspike_inject.dylib
clang -dynamiclib -fobjc-arc -framework AppKit -framework ApplicationServices -arch "$arch" -o "$DYLIB" "$HERE/inject.m" 2>&1 | tee -a "$OUT/env.txt"
codesign -s - -f "$DYLIB" 2>&1 | tee -a "$OUT/env.txt"

front_bid() { lsappinfo info -only bundleid "$(lsappinfo front 2>/dev/null)" 2>/dev/null | tr -d '\n'; }
poll() { local last="" b; while :; do b=$(front_bid); if [ "$b" != "$last" ]; then echo "$(date +%s) $b" >>"$1"; last=$b; fi; sleep 0.05; done; }

run_exp() { # name driver method inject_mode launcher
  local name=$1 driver=$2 method=$3 inject=$4 launcher=$5
  local d="$OUT/$name"; mkdir -p "$d"
  echo "== experiment $name"
  pkill -x Godot 2>/dev/null; pkill -x TextEdit 2>/dev/null; sleep 1
  open -a TextEdit; sleep 4
  echo "victim_front=$(front_bid)" >"$d/meta.txt"
  "$WORK/curpos" set 900 700; sleep 0.3; echo "cursor_before=$("$WORK/curpos")" >>"$d/meta.txt"
  poll "$d/front.log" & local pollpid=$!
  ( sleep 4; screencapture -x "$d/screen.png" 2>>"$d/meta.txt" ) &
  local args=(--path "$PROJECT" --rendering-driver "$driver" --rendering-method "$method" --audio-driver Dummy --resolution 640x480 --windowed -- "$d")
  if [ "$launcher" = direct ]; then
    if [ -n "$inject" ]; then
      DYLD_INSERT_LIBRARIES=$DYLIB SPIKE_INJECT_MODE=$inject "$BIN" "${args[@]}" >"$d/stdout.log" 2>"$d/stderr.log" &
    else
      "$BIN" "${args[@]}" >"$d/stdout.log" 2>"$d/stderr.log" &
    fi
    local gpid=$! i=0
    while kill -0 $gpid 2>/dev/null && [ $i -lt 400 ]; do sleep 0.1; i=$((i+1)); done
    if kill -0 $gpid 2>/dev/null; then echo "TIMEOUT killed" >>"$d/meta.txt"; kill -9 $gpid; fi
    wait $gpid 2>/dev/null; echo "exit=$?" >>"$d/meta.txt"
  else
    local envargs=()
    [ -n "$inject" ] && envargs=(--env "DYLD_INSERT_LIBRARIES=$DYLIB" --env "SPIKE_INJECT_MODE=$inject" --stderr "$d/stderr.log" --stdout "$d/stdout.log")
    [ -z "$inject" ] && envargs=(--stderr "$d/stderr.log" --stdout "$d/stdout.log")
    open -g -j -n "${envargs[@]}" "$APP" --args "${args[@]}"
    local i=0
    while [ ! -f "$d/godot.json" ] && [ $i -lt 400 ]; do sleep 0.1; i=$((i+1)); done
    sleep 1; pkill -x Godot 2>/dev/null; sleep 1
  fi
  echo "cursor_after=$("$WORK/curpos")" >>"$d/meta.txt"
  kill $pollpid 2>/dev/null; wait $pollpid 2>/dev/null
  pkill -x TextEdit 2>/dev/null
  return 0
}

if [ "$arch" = "x86_64" ]; then
  run_exp "direct_opengl3_plain" opengl3 gl_compatibility "" direct
  run_exp "direct_opengl3_a0focus" opengl3 gl_compatibility accessory_alpha0_focus direct
else
  for drv in "metal forward_plus" "vulkan forward_plus" "opengl3 gl_compatibility"; do
    set -- $drv; dr=$1; me=$2
    run_exp "direct_${dr}_a0focus" "$dr" "$me" accessory_alpha0_focus direct
  done
  run_exp "direct_metal_plain" metal forward_plus "" direct
  run_exp "open_metal_a0focus" metal forward_plus accessory_alpha0_focus open
fi

echo "== embedded"
mkdir -p "$OUT/embedded"
"$BIN" --embedded --path "$PROJECT" --rendering-driver metal -- "$OUT/embedded" >"$OUT/embedded/stdout.log" 2>"$OUT/embedded/stderr.log" &
epid=$!; i=0; while kill -0 $epid 2>/dev/null && [ $i -lt 150 ]; do sleep 0.1; i=$((i+1)); done
kill -0 $epid 2>/dev/null && { echo "still running, killed" >"$OUT/embedded/meta.txt"; kill -9 $epid; } || { wait $epid; echo "exit=$?" >"$OUT/embedded/meta.txt"; }

python3 "$HERE/summarize.py" "$OUT" | tee "$OUT/summary.md" >>"${GITHUB_STEP_SUMMARY:-/dev/null}"
