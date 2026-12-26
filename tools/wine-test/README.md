# Wine test environment

Runs your own legal `Rayman Legends.exe` (1.3.140380) under Wine against the
local Rust online server. No game data is stored in this repo.

```bash
GAME_SOURCE="$HOME/projects/legends-web-mp/RaymanLegends/app" \
SAVE_JSON="$HOME/rl-pack/.wwt-save/global.json" \
tools/wine-test/setup.sh
tools/wine-test/run.sh
```

- Copies the game into `$WINE_DIR/game` (default `~/rl-wine-test`), installs
  the built `uplay_r1_loader.dll`, and writes `server.txt`.
- Uses an isolated Wine prefix at `$WINE_DIR/prefix` with local Documents.
- Sets Wine's HTTP proxy to `SERVER_ADDR` (default `127.0.0.1:8090`) so
  WinInet/WinHTTP requests (OnlineConfig, UbiAccount) reach the Rust server;
  the Rust server accepts absolute-form proxy request targets.
- PRUDP UDP to port `21030` is redirected by the DLL's Winsock hooks.
- Optional `SAVE_JSON`: installs the longest `raymansave_0` from a WebWindows
  global save JSON into the Wine profile's `Documents/Rayman Legends`.

Verified under Wine: the retail exe logs into the native OnlineConfig/
UbiAccount/PRUDP session at boot and enters the Challenges room using the
DLL's online bootstrap. Rayman boots slowly under software Wine; first screen
is "Press any button". Challenge playback still requires save Awesomeness
progress. No game files are downloaded by these scripts.
