#!/usr/bin/env bash
set -euo pipefail
WINE_DIR="${WINE_DIR:-$HOME/rl-wine-test}"
export WINEPREFIX="$WINE_DIR/prefix" WINEDEBUG=-all DISPLAY="${DISPLAY:-:0}"
cd "$WINE_DIR/game"
exec wine "Rayman Legends.exe" "$@"
