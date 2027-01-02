#!/bin/bash
# Copyright (C) 2026-2027 Md. Rifat Sheikh
# SPDX-License-Identifier: GPL-3.0-or-later
# End-to-end test of the Windows build on Linux. Usage: tests/wine.sh <dir with edgehop.exe built with --features testhooks>
set -e
BIN=$(realpath "$1"); KEY=ABCD-EFGH-JKMN-PQRS-TVWX
RUN=run$(date +%s)
PREFIX=${WINEPREFIX:-/tmp/wp}
W="env -i HOME=$HOME PATH=/usr/bin:/bin DISPLAY=:77 LANG=C.UTF-8 WINEPREFIX=$PREFIX WINEDEBUG=-all EDGEHOP_HOME=C:\\edgehop-test\\$RUN EDGEHOP_PEER_PORT=47821 EDGEHOP_DRIVES=C /usr/lib/wine/wine64"
P=$PREFIX/drive_c/edgehop-test/$RUN
mkdir -p "$P"
echo "{\"id\":\"WINE\",\"name\":\"Wine PC\",\"key\":\"$KEY\",\"side\":\"right\",\"port\":47820}" > "$P/config.json"
pgrep -f 'Xvfb :77' >/dev/null || { Xvfb :77 -screen 0 1280x800x24 >/dev/null 2>&1 & sleep 1; }
export DISPLAY=:77
$W explorer /desktop=edgehop,1280x800 "$BIN/edgehop.exe" --agent >/dev/null 2>&1 &
x86_64-w64-mingw32-gcc -O1 -o "$P/console.exe" "$(dirname "$0")/console.c"
x86_64-w64-mingw32-gcc -O1 -o "$P/drag.exe" "$(dirname "$0")/drag.c" -lgdi32
printf 'C:\\edgehop-test\\%s\\console.exe' "$RUN" > "$P/dragged.txt"
sleep 5
cargo run -q --release --example fakepeer -- $KEY "$P" "C:\\edgehop-test\\$RUN\\console.exe" || R=1
echo "--- log"; cat "$P/edgehop.log"
PID=$(pgrep -f 'edgehop.exe --agent' | tail -1); echo "--- memory"; grep -E 'VmRSS|RssAnon' /proc/$PID/status
A=$(awk '{print $14+$15}' /proc/$PID/stat); sleep 10; B=$(awk '{print $14+$15}' /proc/$PID/stat); echo "cpu ticks in 10 s: $((B-A)) (100 = 1 s)"
exit ${R:-0}
