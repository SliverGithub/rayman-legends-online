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
- reads the server address from `server.txt` next to the exe (or
  `%LOCALAPPDATA%\RaymanLegendsOnline\server.txt`): `host` or
  `host:http_port`, default `127.0.0.1:80`;
- optional `public_host.txt` next to the exe: if set, DNS lookups for that
  public hostname (including `gethostbyname` used by PRUDP) are redirected to
  `server.txt`'s host — useful when a client has no direct route to the public
  server address (e.g. Wine test over a local tunnel);
- writes `OnlineConfigHost.txt` with that host next to the exe;
- patches the exe's IAT for `getaddrinfo` / `GetAddrInfoW` / `connect` /
  `WSAConnect` / `sendto` / `WSASendTo` / `WinHttpConnect` so `*.ubi.com` and
  `*.ubisoft.com` go to the configured server (HTTP 80 -> configured HTTP port,
  PRUDP UDP 21030 unchanged);
- bootstraps the native OnlineSDK at load: returns a non-empty Uplay password
  for OLS SSO login, rewrites the exe's hardcoded HTTPS `signupservice.ubi.com`
  `LogInAndGet` URLs in memory to `http://<server>/UbiAccountService.svc/REST/LoginAndGet`,
  and enables/calls the OnlineConfig fetch once its manager object exists, so
  the game logs in over PRUDP and loads challenges without manual patching;
- in-game Add Friend sends a friend request through the configured server over
  HTTP (`GET/POST http://<server>/api/uplay/friends` with `X-Player-Token`);
  the target can accept or reject it from the Windows manager, browser panel,
  or `/api/friends`, and accepted friends appear in My Friends.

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
3. Create `server.txt` next to `Rayman Legends.exe` with the server address,
   for example `127.0.0.1` (default port 80), `127.0.0.1:8090`, or a LAN/Tailscale
   IP such as `100.88.11.116`. If absent, it defaults to `127.0.0.1:80`.

4. Start the Rust server (HTTP port matching `server.txt`, UDP port 21030):

   ```powershell
   .\rayman-online-server.exe --host 0.0.0.0 --port 8090 --udp-port 21030 ^
     --data .\online-data --admin-token CHANGE_ME
   ```

   Keep it loopback or tailnet-only; use `--host 127.0.0.1` when the game runs
   on the same machine. Binding port 80 may require an elevated prompt or a
   free port reservation depending on Windows/Steam setup. Start the game
   normally; the client log is written to `rayman_online_client.log` next to
   the exe.
5. Player name: create `%LOCALAPPDATA%\RaymanLegendsOnline\name.txt` (or
   `uplay_stub_name.txt` next to the exe) with one line of text. Names are
   display-only; two players with the same name stay separate on the
   leaderboard because scores are keyed by the per-user token.

## Notes / limits

- Exercised with the retail exe under the Wine test environment
  (`tools/wine-test`): OnlineConfig, UbiAccount login and native PRUDP/OLS
  session establish on boot. Not yet exercised on a real Windows desktop in
  this repo.
- Only plain HTTP (port 80 mapped to the configured HTTP port) and PRUDP/21030
  are redirected. The SSO login URLs are patched to plain HTTP in memory for
  this build; other HTTPS Ubisoft paths would not get a valid TLS handshake.
- Restore the backed-up DLL to return to the stock Ubisoft/Uplay loader.
- The registry marker `HKLM\Software\Microsoft\Windows\CurrentVersion\Uninstall\uplay`
  is attempted on load (as in the browser stub). If the game reports Uplay not
  installed on a clean machine, run once as admin or pre-create that key.
