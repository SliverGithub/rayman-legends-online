# online.md — implementation status (branch `experimental`)

Updated 2026-12-24 (Rust server + Windows client patch).

## Server (Rust — `online-rust/`)
- `rayman-online-server` (Rust, std TCP/UDP + serde_json + flate2) is the real
  online server. Sources: `online-rust/src/main.rs`, `online-rust/Cargo.toml`.
- HTTP API: `/api/health`, `/api/challenges`, `/api/archives`,
  `/api/leaderboard`, `/api/score`, `/api/player/:id`, `/api/admin/*`;
  `/api/udp` raw POST bridge; `/OnlineConfigService.svc/GetOnlineConfig`;
  `/UbiAccountService.svc/REST/LoginAndGet`.
- Native PRUDP/RC4/RMC/OLS over real UDP port 21030 (plus `/api/udp`) with all
  proto-200 methods 1–17, real activeChallenge rotation, FNV numeric ids,
  homeconfig `OLS_LEVEL_IDS`, real score rows and SaveScore best-kept save.
- Persistence `leaderboards.json` atomic, corrupt files preserved.
- WebWindows `runtime/web/serve.mjs` no longer imports `online.mjs`; it proxies
  `/api/*`, OnlineConfig and UbiAccount to `--online-url`
  (`ONLINE_SERVER_URL`, default `http://127.0.0.1:8090`). `online/server.mjs`
  is a launcher for the Rust binary.
- Browser play-shell verified against the Rust server via serve.mjs proxy:
  login + OLS methods 1,2,6,14,15,16 over Rust PRUDP; `cargo test` 2/2;
  `node online/check.mjs` passes.
- Windows server binary also cross-built:
  `online-rust/target/x86_64-pc-windows-gnu/release/rayman-online-server.exe`.

## Windows legitimate copy client (`tools/windows-online/`)
- `uplay_r1_loader.dll` replacement (32-bit, mingw):
  - Uplay loader stand-in exports + optional `uplay_stub_name.txt` next to exe;
  - writes `OnlineConfigHost.txt` = `127.0.0.1` next to exe;
  - IAT hooks `getaddrinfo`/`GetAddrInfoW`/`connect`/`WSAConnect`/`sendto`/
    `WSASendTo`/`WinHttpConnect` to send `*.ubi.com`/`*.ubisoft.com` HTTP port
    80 and PRUDP UDP 21030 to 127.0.0.1; logs to `rayman_online_client.log`.
- Built as `tools/windows-online/out/uplay_r1_loader.dll` (gitignored);
  instructions in `tools/windows-online/README.md`.
- Cross-compiled and checked against the exe's uplay/WS2_32 imports on Linux;
  not yet run on a real Windows desktop.

## Per-user identity and names
- Server keeps `players` in `leaderboards.json` keyed by an opaque client
  identity string, with server-allocated PID/ubi-id and display name; scores are
  keyed by that identity, so duplicate display names stay separate.
- Browser: `webwindows.online.playerId` UUID is sent as `x-player-token` on
  `/api/udp` and also seeds the synthetic adapter MAC used for the game's
  machine hash; page name flows through Uplay stub -> OLS SaveLocale (method 2).
  Before play / opening Challenges, the page calls `POST /api/claim`; a newly
  generated UUID is sent with `fresh:true` (409 on collision regenerates/retries,
  server allocates PID/ubi-id), returning UUIDs are claimed idempotently with
  `fresh:false`. Manual overlay submissions and native OLS scores share the
  same UUID.
- Windows DLL: per-Windows-user token in
  `%LOCALAPPDATA%\RaymanLegendsOnline\player_token.txt` (so multiple users on
  one machine/same machine ID differ); synthetic MAC via hooked
  `GetAdaptersAddresses`; name from localappdata `name.txt` then exe
  `uplay_stub_name.txt`. `UPLAY_USER_GetUsername` returns `<name>#<8 hex>`;
  the server strips the suffix as the identity and stores the clean display
  name, so duplicate display names remain separate.
- Rust server binds identity per `x-player-token` header (browser), login
  token (Windows fallback), and SaveLocale `#token` suffix; logs
  `login identity=...`, SaveLocale updates the stored player name.

## Remaining
- Native challenge launch verified headless after bserem/rayman-server findings:
  method 14/16 now send real world key + game mode (0/1/2) per position, seed,
  goal/limit, ghost id; `/api/ubistorage/*` serves 4096 zero bytes (accepted
  ghost placeholder by the game). Pressing A at the room frame sent
  `proto=200 method=10` and loaded the playable level (Murfy's Dungeon).
- Windows 2-DLL smoke test on a real desktop and HTTPS Ubisoft endpoints (not
  redirected; port 80 HTTP is what the browser trace showed) still need
  validation.
- `rl-pack/runtime/web/serve.mjs` synced; `tools/webwindows/game-support.patch` exported.

## Country, stats and in-game friends (2026-12-25)
- Country codes map ISO alpha-2 -> game's 251-entry country table (`country_id`,
  PL=177, FR=76, US=236). OLS LoadIDCard/leaderboard rows/account response use
  the player's country; the browser patches the local `raymansave_0` country
  field to the server's id at load so the My Stuff flag matches. Default new
  player country is PL; `/api/claim` only updates country with `setCountry:true`
  (or when empty), preventing stale client defaults from reverting it.
- Client save stats (`lums`, `distance`, `deaths`, `jumps`, `kills`) are parsed
  by `save-worker.mjs` and POSTed to `/api/stats` on load and save deltas.
  OLS method 3 SaveProfile is now parsed/stored too (level, currency, costume,
  medals, distance/kills/jumps/deaths). Method 4 LoadIDCard returns stored stats,
  medal/cup points, ranks and active challenge stats; method 9 handles all six
  stats boards (Cups `0x45d0e9ee`, Enemies beaten `0x969f8166`, Jumpers
  `0x0be12161`, Fails `0xcf5067b1`, Lums `0xd5504a01`, Runners `0x49f05104`)
  with units 1=distance, 2=count/points, plus challenge sentinels
  `0xfffffffe..fb`. Method 6 returns an empty profile list.
- In-game Add Friend: Uplay stub `UPLAY_FRIENDS_RequestFriendship` now calls the
  server directly over guest HTTP: `GET/POST /api/uplay/friends` (worker injects
  the page's `x-player-token`; Windows stub sends its own `X-Player-Token`). No
  friend txt files are written or read. `LookupPrincipalIds` (proto 29 method 11)
  maps friend names to PIDs; the Friends page renders them. The web panel country
  field is a selector populated with all 251 game country codes; `clean_country`
  only accepts codes from that table.
- Guest HTTP hardening: mutating API routes (`claim`, `stats`, `friends`,
  `leaderboard`/`score`) require `x-player-token` and reject a mismatched
  `playerId`; worker strips guest-supplied `x-player-token` and rejects
  cross-origin/protocol-relative request targets. `/api/uplay/friends` caps body
  size and authenticates before logging.
- Ghosts: game downloads each ghost via GET `/api/ubistorage/80000001_<cid><pid>`
  (previously all 4096 zero placeholders). The server now serves per-player
  ghosts from `ghosts/<cid>_<pid>.ghost`, falling back to `ghosts/<cid>.ghost`.
  Live data maps: Slivy (1000, false `ca5650c7_3e8`) = best run ghost (1301 m,
  215838 B); demo bots 1001..1006 (`3e9`..`3ee`) = distinct other real run
  ghosts (1093/1044/882/760/486/274 m runs). Uploads of type 80000001 only
  replace the challenge best ghost when the embedded score (BE float at 0x58)
  beats the stored ghost (higher for distance, lower for time), and keep the
  uploader's per-pid best ghost; weaker runs stay in `ubistorage-bodies/` only.
- Challenge wall board / leaderboard graph: `seed_demo_players` (temporary,
  restored on request) seeds six demo players (`RayFan`, `Globox`, `Barbara`,
  `Murfy`, `Teensy`, `Ly`) with fake scores/stats for active challenges on each
  server start; real players/scores like Slivy are preserved. Method 16 sends
  the challenge row with real `rank` / `max_rank` header fields, homeconfig
  `goal`/`limit` (`-1`/`30`), and all ranked score rows (`u32 id, name, f32
  score, u32 rank, u32 costume, u32 statusIcon, u32 country`). Method 15
  returns five hardcoded fake past-challenge results for the hanging coin/rope/
  polaroid cards; method 10 returns the top five score rows as ghosts. Remove
  `seed_demo_players` and the fake method-15 history when enough real data
  exists.
