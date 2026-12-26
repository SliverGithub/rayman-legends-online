#!/usr/bin/env bash
# Set up an isolated Wine test copy of a user-supplied Rayman Legends install
# connected to the local Rust online server. Uses no game data from this repo.
set -euo pipefail

REPO="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
WINE_DIR="${WINE_DIR:-$HOME/rl-wine-test}"
GAME_SOURCE="${GAME_SOURCE:?set GAME_SOURCE to your own Rayman Legends app folder}"
SERVER_ADDR="${SERVER_ADDR:-127.0.0.1:8090}"
SAVE_JSON="${SAVE_JSON:-}"

[ -f "$GAME_SOURCE/Rayman Legends.exe" ] || { echo "missing Rayman Legends.exe in GAME_SOURCE=$GAME_SOURCE" >&2; exit 1; }
mkdir -p "$WINE_DIR/game" "$WINE_DIR/prefix"
if [ ! -f "$WINE_DIR/game/Rayman Legends.exe" ]; then
  cp -a --reflink=auto "$GAME_SOURCE/." "$WINE_DIR/game/"
fi

make -C "$REPO/tools/windows-online" >/dev/null
rm -f "$WINE_DIR/game/uplay_r1_loader.dll"
cp "$REPO/tools/windows-online/out/uplay_r1_loader.dll" "$WINE_DIR/game/uplay_r1_loader.dll"
printf '%s\n' "$SERVER_ADDR" > "$WINE_DIR/game/server.txt"

export WINEPREFIX="$WINE_DIR/prefix" WINEDEBUG=-all DISPLAY="${DISPLAY:-:0}"
wineboot -u >/dev/null 2>&1 || true
wineserver -w || true

# Wine maps the user's Documents by symlink; keep test saves isolated.
DOC="$WINEPREFIX/drive_c/users/$USER/Documents"
if [ -L "$DOC" ]; then rm "$DOC"; fi
mkdir -p "$DOC"
# Route Wine HTTP (WinInet/WinHTTP) through the Rust server's HTTP endpoint.
wine reg add 'HKCU\Software\Microsoft\Windows\CurrentVersion\Internet Settings' /v ProxyEnable /t REG_DWORD /d 1 /f >/dev/null 2>&1 || true
wine reg add 'HKCU\Software\Microsoft\Windows\CurrentVersion\Internet Settings' /v ProxyServer /t REG_SZ /d "${SERVER_ADDR}" /f >/dev/null 2>&1 || true
wine reg add 'HKCU\Software\Microsoft\Windows\CurrentVersion\Internet Settings' /v ProxyOverride /t REG_SZ /d '' /f >/dev/null 2>&1 || true
wineserver -k 2>/dev/null || true

if [ -n "$SAVE_JSON" ] && [ -f "$SAVE_JSON" ]; then
  node - "$SAVE_JSON" "$DOC" <<'JS'
const fs = require('fs'), path = require('path');
const [jsonPath, doc] = process.argv.slice(2);
const tokenPath = path.join(process.env.WINEPREFIX, 'drive_c/users', process.env.USER, 'AppData/Local/RaymanLegendsOnline/player_token.txt');
let token = '';
try { token = fs.readFileSync(tokenPath, 'utf8').trim(); } catch {}
if (!token) {
  const crypto = require('crypto');
  token = crypto.randomBytes(16).toString('hex');
  fs.mkdirSync(path.dirname(tokenPath), { recursive: true });
  fs.writeFileSync(tokenPath, token);
}
const data = JSON.parse(fs.readFileSync(jsonPath, 'utf8'));
const entries = Object.entries(data.files || {}).filter(([k, v]) => /raymansave_0$/i.test(k) && v);
const pick = entries.sort((a, b) => b[1].length - a[1].length)[0];
if (!pick) { console.error('no raymansave_0 in save JSON'); process.exit(1); }
const dir = path.join(doc, 'Rayman Legends', `[s:][C:]#${token.slice(0, 8)}`);
fs.mkdirSync(dir, { recursive: true });
fs.writeFileSync(path.join(dir, 'RaymanSave_0'), Buffer.from(pick[1], 'base64'));
console.log(`installed save ${pick[0]} -> ${dir}`);
JS
fi
cat <<MSG
Wine test environment ready at $WINE_DIR
  game:   $WINE_DIR/game/Rayman Legends.exe
  prefix: $WINE_DIR/prefix
  server: $SERVER_ADDR
Run: WINEPREFIX="$WINE_DIR/prefix" DISPLAY=:0 wine "$WINE_DIR/game/Rayman Legends.exe"
MSG
