#!/bin/bash
# Copyright (C) 2026-2027 Md. Rifat Sheikh
# SPDX-License-Identifier: GPL-3.0-or-later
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
NAP=18 run "$BIN/edgehop.exe" --agent
A; B; sleep 2
drag 750 312 900 400 shift; check "Shift + drag fills the zone" "$(at b)" "644 8 1272 792"
drag 450 212 200 400 shift; check "and the one beside it" "$(at a)" "8 8 636 792"
drag 634 500 797 500; check "resizing moves the line" "$(at a | cut -d' ' -f1,2,4)" "8 8 792"
check "the neighbour follows" "$(($(at b | cut -d' ' -f1) - $(at a | cut -d' ' -f3)))" 8
old=$(at b); pkill -f "$RUN.*b.exe"; sleep 1; B; check "a program opens in its last zone" "$(at b)" "$old"
drag 300 18 400 150; pkill -f "$RUN.*a.exe"; sleep 1; A; check "one taken out by hand stays out" "$(at a)" "300 200 700 500"
drag 450 212 500 300; check "without Shift nothing snaps" "$(at a)" "353 291 753 591"
# several windows of one program, each in its own zone
pkill -f "$RUN.*[ab].exe"; sleep 1
C() { NAP=${3:-4} run "$W\\b.exe" "$1" ${4:-600} 300 400 300 "$W\\$2.txt"; }
python3 - "$P/zones.json" <<'PY'
import json,sys
d=json.load(open(sys.argv[1])); z=lambda i:{"Zone":i}; s=lambda a,t,x,y:{"Split":{"across":a,"at":t,"a":x,"b":y}}
for k in d["screens"]: d["screens"][k]=s(True,.5,s(False,.5,z(1),z(2)),s(False,.5,z(3),z(4)))
json.dump(d,open(sys.argv[1],"w"))
PY
pkill -f edgehop.exe; sleep 2; echo '{}' > "$P/zones-programs.json"; NAP=6 run "$BIN/edgehop.exe" --agent
C "one.txt - Shop" c1; drag 750 312 300 200 shift; C "two.txt - Brain" c2; drag 750 312 300 600 shift; C "three.txt - Notes" c3; drag 750 312 900 600 shift
one=$(at c1); two=$(at c2); three=$(at c3); check "three windows in three zones" "$one|$two|$three" "8 8 636 396|8 404 636 792|644 404 1272 792"
pkill -f "$RUN.*b.exe"; sleep 2
C "nine.txt - Notes" c3 0; C "one.txt - Shop" c1 0; C "eight.txt - Brain" c2 7
check "opened together again, all return by title" "$(at c1)|$(at c2)|$(at c3)" "$one|$two|$three"
pkill -f "$RUN.*b.exe"; sleep 2
C "x" c1 4; C "y" c2 4; C "z" c3 5
check "without known titles they go in order" "$(at c1; at c2; at c3)" "$(printf '%s\n' "$one" "$two" "$three")"
C "fourth" c4 5; check "a further window stays where it opens" "$(at c4)" "600 300 1000 600"
pkill -f "$RUN.*b.exe"; pkill -f "edgehop.exe"; sleep 2; NAP=6 run "$BIN/edgehop.exe" --agent
C "x" c1 4; C "y" c2 5; check "also after a restart of EdgeHop" "$(at c1)|$(at c2)" "$one|$two"
# the file of version 1.3.1
pkill -f "$RUN.*b.exe"; pkill -f "edgehop.exe"; sleep 1
python3 - "$P/zones-programs.json" <<'PY'
import json,sys
d=json.load(open(sys.argv[1])); json.dump({k:[v[0]["screen"],4] for k,v in d.items()},open(sys.argv[1],"w"))
PY
sleep 1; NAP=6 run "$BIN/edgehop.exe" --agent; C "x" c1 5; check "places from version 1.3.1 still count" "$(at c1)" "$three"
pkill -f "$RUN"; cat "$P/edgehop.log"; exit ${R:-0}
