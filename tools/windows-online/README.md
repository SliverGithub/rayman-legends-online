# Windows legit-copy client patch

The online server is the Rust binary in `online-rust/` (`rayman-online-server`).
This directory builds a 32-bit Windows replacement for `uplay_r1_loader.dll`
that makes a legitimate `Rayman Legends.exe` (1.3.140380) talk to that local
server:

- answers the game's 15 Uplay loader imports as connected;
- creates a persistent per-Windows-user identity token in
  `%LOCALAPPDATA%\RaymanLegendsOnline\player_token.txt` and feeds a synthetic
  adapter MAC derived from it to `GetAdaptersAddresses`, so two Windows users
  on the same machine/install (even with the same machine ID) become separate
  server players;
- reads the display name from `%LOCALAPPDATA%\RaymanLegendsOnline\name.txt`
  first, then `uplay_stub_name.txt` next to the exe (fallback: `Player`);
- writes `OnlineConfigHost.txt` (`127.0.0.1`) next to the exe;
- patches the exe's IAT for `getaddrinfo` / `GetAddrInfoW` / `connect` /
  `WSAConnect` / `sendto` / `WSASendTo` / `WinHttpConnect` so `*.ubi.com` and
  `*.ubisoft.com` go to `127.0.0.1` (HTTP port 80 and PRUDP UDP 21030);
- in-game Add Friend / My Friends call the server directly over HTTP
  (`GET/POST http://127.0.0.1/api/uplay/friends` with `X-Player-Token`), so no
  friend-list files are needed.

## Build

```bash
cd online-rust && cargo build --release
# optional Windows server binary from Linux:
# CARGO_TARGET_X86_64_PC_WINDOWS_GNU_LINKER=x86_64-w64-mingw32-gcc \
#   cargo build --release --offline --target x86_64-pc-windows-gnu
# -> target/x86_64-pc-windows-gnu/release/rayman-online-server.exe
cd ../tools/windows-online && make        # needs i686-w64-mingw32-gcc
```

The DLL output is `tools/windows-online/out/uplay_r1_loader.dll` (gitignored).

## Run (Windows)

1. Back up the original `uplay_r1_loader.dll` next to `Rayman Legends.exe`.
2. Copy `out/uplay_r1_loader.dll` next to `Rayman Legends.exe`.
3. Start the Rust server on the same machine (HTTP 80, UDP 21030):

   ```powershell
   .\rayman-online-server.exe --host 127.0.0.1 --port 80 --udp-port 21030 ^
     --data .\online-data --admin-token CHANGE_ME
   ```

   Binding port 80 may require an elevated prompt or a free port reservation
   depending on Windows/Steam setup. Start the game normally; the client log is
   written to `rayman_online_client.log` next to the exe.
4. Player name: create `%LOCALAPPDATA%\RaymanLegendsOnline\name.txt` (or
   `uplay_stub_name.txt` next to the exe) with one line of text. Names are
   display-only; two players with the same name stay separate on the
   leaderboard because scores are keyed by the per-user token.

## Notes / limits

- Tested by cross-compiling the DLL and comparing the exe's Uplay/WS2_32 import
  tables on Linux; not exercised on a real Windows desktop in this repo.
- Only plain HTTP/port 80 and PRUDP/21030 are redirected. If a game path uses
  HTTPS to a Ubisoft host it will not get a valid TLS handshake from this
  server.
- Restore the backed-up DLL to return to the stock Ubisoft/Uplay loader.
- The registry marker `HKLM\Software\Microsoft\Windows\CurrentVersion\Uninstall\uplay`
  is attempted on load (as in the browser stub). If the game reports Uplay not
  installed on a clean machine, run once as admin or pre-create that key.
