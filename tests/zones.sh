#!/bin/bash
# Window layouts on real windows, under Wine. Usage: tests/zones.sh <dir with edgehop.exe built with --features testhooks>
BIN=$(realpath "$1"); RUN=zones$(date +%s); PREFIX=${WINEPREFIX:-/tmp/wp}; P=$PREFIX/drive_c/edgehop-test/$RUN; W="C:\\edgehop-test\\$RUN"
export DISPLAY=:77; mkdir -p "$P"; touch "$P/offline"
pgrep -f 'Xvfb :77' >/dev/null || { Xvfb :77 -screen 0 1280x800x24 >/dev/null 2>&1 & sleep 1; }
echo '{"id":"WINE","name":"Wine PC","key":"ABCD-EFGH-JKMN-PQRS-TVWX","side":"right","port":47820}' > "$P/config.json"
x86_64-w64-mingw32-gcc -O1 -mwindows -o "$P/a.exe" "$(dirname "$0")/zones.c" && cp "$P/a.exe" "$P/b.exe"
run() { env -i HOME=$HOME PATH=/usr/bin:/bin DISPLAY=:77 LANG=C.UTF-8 WINEPREFIX=$PREFIX WINEDEBUG=-all EDGEHOP_HOME="$W" EDGEHOP_OFFLINE_FILE="$W\\offline" \
    /usr/lib/wine/wine64 explorer /desktop=edgehop,1280x800 "$@" >/dev/null 2>&1 & sleep ${NAP:-4}; }
at() { cut -d' ' -f1-4 "$P/$1.txt"; }
check() { if [ "$2" = "$3" ]; then echo "PASS $1"; else echo "FAIL $1: $2, expected $3"; R=1; fi; }
# drag <x y x y> [shift]
drag() { xdotool mousemove $1 $2 mousedown 1; sleep .3; xdotool mousemove $(($1+6)) $(($2+6)); sleep .2; [ -n "$5" ] && xdotool keydown shift
    xdotool mousemove $3 $4; sleep .4; xdotool mousemove $(($3+3)) $(($4+3)); sleep .2; xdotool mouseup 1; sleep .2; xdotool keyup shift; sleep .9; }
A() { run "$W\\a.exe" Alpha 300 200 400 300 "$W\\a.txt"; }; B() { run "$W\\b.exe" Beta 600 300 400 300 "$W\\b.txt"; }
NAP=12 run "$BIN/edgehop.exe" --agent
A; B
drag 750 312 900 400 shift; check "Shift + drag fills the zone" "$(at b)" "644 8 1272 792"
drag 450 212 200 400 shift; check "and the one beside it" "$(at a)" "8 8 636 792"
drag 634 500 797 500; check "resizing moves the line" "$(at a | cut -d' ' -f1,2,4)" "8 8 792"
check "the neighbour follows" "$(($(at b | cut -d' ' -f1) - $(at a | cut -d' ' -f3)))" 8
old=$(at b); pkill -f "$RUN.*b.exe"; sleep 1; B; check "a program opens in its last zone" "$(at b)" "$old"
drag 300 18 400 150; pkill -f "$RUN.*a.exe"; sleep 1; A; check "one taken out by hand stays out" "$(at a)" "300 200 700 500"
drag 450 212 500 300; check "without Shift nothing snaps" "$(at a)" "353 291 753 591"
pkill -f "$RUN"; cat "$P/edgehop.log"; exit ${R:-0}
