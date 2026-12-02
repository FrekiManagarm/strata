#!/bin/zsh
# Usage: cook/shoot.sh rNN -> cook/stills/rNN/S01.png, S02.png
# No keystrokes, no full-screen capture: the dev build opens the dialog by
# itself (STRATA_DEV_OPEN) in the background, and only its window is captured.
set -e
cd "${0:A:h}/.."
R=$1; OUT=cook/stills/$R; mkdir -p $OUT
cargo build -q 2>/dev/null
shot() {
  STRATA_BACKEND=mock STRATA_DEV_OPEN=$2 ./target/debug/strata >/dev/null 2>&1 &
  local pid=$!
  sleep 5
  local id=$(swift cook/winid.swift $pid)
  [[ -n $id ]] && screencapture -x -o -l $id $OUT/$1.png || echo "no window for $1"
  kill $pid
}
shot S01 connection
shot S02 connection-full
echo $OUT
