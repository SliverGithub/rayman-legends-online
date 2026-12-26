# Private weekly/daily challenge server (Rust)

The online server is the Rust crate in `../online-rust/`:

- HTTP API (`/api/health`, `/api/challenges`, `/api/archives`,
  `/api/leaderboard`, `/api/score`, `/api/player/:id`, admin endpoints);
- native game endpoints: `/OnlineConfigService.svc/GetOnlineConfig`,
  `/UbiAccountService.svc/REST/LoginAndGet`, and `/api/udp` (browser bridge);
- real PRUDP/RC4/RMC/OLS UDP endpoint on port 21030.

It stores only challenge metadata, names and scores in
`<data>/leaderboards.json`; keep it loopback/Tailscale-only.

Game files are not included in this repository; point `GAME_DIR` at your own
legal Rayman Legends folder/overlay and `WEBWINDOWS_DIR` at a WebWindows
checkout with `game-support.patch` from the companion
`rayman-legends-webwindows` repo applied.

## Build and run

```bash
export DATA_DIR="$HOME/rayman-online-data"
cd online-rust
cargo build --release --offline
./target/release/rayman-online-server --port 8090 --host 127.0.0.1 \
  --data "$DATA_DIR" \
  --challenges ../online/challenges.example.json \
  --admin-token CHANGE_ME
```

Options: `--port` (HTTP, default 8090; use 80 for a Windows game client),
`--udp-port` (default 21030), `--host`, `--udp-host`, `--public-host`
(advertised in `SandboxUrl`), `--data`, `--challenges`, `--seed`,
`--admin-token`.

`node online/server.mjs` is a compatibility launcher for the Rust binary.
The WebWindows play shell (`runtime/web/serve.mjs`) proxies `/api/*`,
`OnlineConfig` and UbiAccount requests to `--online-url`/`ONLINE_SERVER_URL`
(default `http://127.0.0.1:8090`):

```bash
export WEBWINDOWS_DIR="$PWD/../rayman-legends-webwindows/WebWindows"
export GAME_DIR="$HOME/rl-run"
export SAVE_DIR="$HOME/rl-online-test-save"
cd "$WEBWINDOWS_DIR"
node runtime/web/serve.mjs 8133 . --game "$GAME_DIR" \
  --save "$SAVE_DIR" \
  --online-url http://127.0.0.1:8090
```

`serve.mjs` defaults the browser to the global save (`global=1`); pass
`--no-global-save` (or set `NO_GLOBAL_SAVE=1`) for per-device saves.

## Windows legit copies

See `../tools/windows-online/README.md` for the `uplay_r1_loader.dll`
replacement that redirects the retail Windows exe's Ubisoft hosts to this
server.

## Check

```bash
node online/check.mjs   # spawns the Rust binary + serve.mjs proxy check
```

`WWW_ROOT` overrides the WebWindows location (default
`../rayman-legends-webwindows/WebWindows`);
`ONLINE_RUST_BIN` overrides the Rust binary path.

## Security notes

- Defaults bind `127.0.0.1` only; use a private tunnel/Tailscale rather than a
  public listener. Admin endpoints are disabled unless `--admin-token` is set
  and require the `x-admin-token` header (compared in constant time).
- Mutating `/api/*` routes authenticate with `x-player-token` and reject a
  mismatched `playerId`; admin/player tokens are redacted from request logs.
- HTTP requests are capped at 128 headers, 2 KB request targets, 1 MB bodies
  (32 KB API JSON, 1 MB ghost uploads), 128 concurrent connections and
  per-IP rate limits (50 req/s HTTP, 2/s ghost writes). UDP PRUDP is limited
  to 200 packets/s per IP with decompressed RMC payloads capped at 256 KB.
- Ubistorage keys are restricted to hex/underscore names; ghost writes are
  bounded and rate limited. Player count, friend-list size and identity maps
  are capped. `udp.log`/`requests.log` rotate at 4 MB.
