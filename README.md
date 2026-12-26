# Rayman Legends Online

**Live interactive demo (no game assets required):** https://slivergithub.github.io/rayman-legends-online/

The demo runs the challenge rotation, scoring, medal, leaderboard, history and OLS method list in the browser. It loads `docs/data.json` — a sanitized snapshot of the active challenges and public score boards — and falls back to synthetic data if no snapshot is present. The actual game client requires your own legal copy of Rayman Legends.

Refresh the public demo snapshot from a running local server (free, no public listener):

```bash
node online/snapshot-demo.mjs http://127.0.0.1:8090 docs/data.json
git add docs/data.json && git commit -m "Refresh demo snapshot" && git push
```

Run that from cron or a systemd timer to keep the GitHub Pages demo on actual scores.

Self-hosted online/challenges server for Rayman Legends (PC), with native
Ubisoft protocol support and Windows client tools.

## What is in this repo

- `online-rust/` — Rust online server: HTTP API, native Ubisoft
  `OnlineConfig`/`UbiAccount` endpoints, and a PRUDP/RC4/RMC/OLS UDP endpoint
  (port 21030) implementing OLS methods 1–17. Stores challenge metadata,
  names and scores only.
- `online/` — browser play-shell proxy helpers, self-check (`check.mjs`) and
  example challenges.
- `tools/windows-online/` — 32-bit Windows `uplay_r1_loader.dll` replacement
  that redirects a legitimate retail install to your local server.
- `tools/windows-manager/` — 32-bit Win32 GUI manager for player name, country
  and friends.
- `online.md`, `online-status.md` — protocol research and implementation
  status notes.

## Legal note

This repository contains **no game assets, executables, DLLs, ISO files,
saves or captures**. You must own a legal copy of Rayman Legends and supply
your own game files. The browser play shell and WebWindows patch live in the
companion `rayman-legends-webwindows` repo.

## Prerequisites

- Rust toolchain (Cargo)
- Node.js 22+ (for `online/check.mjs`, `online/server.mjs`, and tests)
- Optional: `i686-w64-mingw32-gcc` (MinGW-w64) to cross-build the 32-bit
  Windows online DLL/manager
- Optional: a patched WebWindows checkout (from `rayman-legends-webwindows`)
  for browser play-shell tests

## Build and run

```bash
export DATA_DIR="$HOME/rayman-online-data"
cd online-rust
cargo build --release --offline
./target/release/rayman-online-server --port 8090 --host 127.0.0.1 \
  --data "$DATA_DIR" --challenges ../online/challenges.example.json \
  --admin-token CHANGE_ME
```

Options: `--port` (HTTP, default 8090; use 80 for a Windows game client),
`--udp-port` (default 21030), `--host`, `--udp-host`, `--public-host`
(advertised in `SandboxUrl`), `--data`, `--challenges`, `--seed`,
`--admin-token`.

`node online/server.mjs` is a compatibility launcher for the Rust binary.

HTTP API: `/api/health`, `/api/challenges`, `/api/archives`,
`/api/leaderboard`, `/api/score`, `/api/player/:id`, `/api/admin/*`,
`/api/udp`; native game endpoints `/OnlineConfigService.svc/GetOnlineConfig`
and `/UbiAccountService.svc/REST/LoginAndGet`; UDP PRUDP/RC4/RMC/OLS on port
21030 (plus `/api/udp` bridge for the browser).

## Browser play shell

Point the WebWindows play shell from `rayman-legends-webwindows` at this
server:

```bash
export WEBWINDOWS_DIR="$HOME/rayman-legends-webwindows/WebWindows"
export GAME_DIR="$HOME/my-rayman-legends"
cd "$WEBWINDOWS_DIR"
node runtime/web/serve.mjs 8133 . --game "$GAME_DIR" \
  --save "$HOME/rl-save" --online-url http://127.0.0.1:8090
```

`serve.mjs` proxies `/api/*`, `OnlineConfig` and `UbiAccount` requests to
`--online-url`/`ONLINE_SERVER_URL` (default `http://127.0.0.1:8090`). The play
shell defaults to the server global save (`global=1`); pass `--no-global-save`
(or set `NO_GLOBAL_SAVE=1`) for per-device saves.

## Windows legitimate-copy client

See `tools/windows-online/README.md` for the `uplay_r1_loader.dll`
replacement that points the retail Windows exe's Ubisoft hosts at this server.
Build with `make -C tools/windows-online` and `make -C tools/windows-manager`
(needs `i686-w64-mingw32-gcc`); outputs go to gitignored `out/` directories.

## Tests

```bash
cd online-rust && cargo test --offline && cd ..
WWW_ROOT="$HOME/rayman-legends-webwindows/WebWindows" node online/check.mjs
```

`online/check.mjs` needs a release build of the server and a patched
WebWindows checkout. `WWW_ROOT` sets the WebWindows path (default
`../rayman-legends-webwindows/WebWindows`); `ONLINE_RUST_BIN` overrides the
server binary.

## Security

Keep the server bound to loopback (`127.0.0.1`) or a tailnet-only Tailscale
Serve/SSH tunnel. Never expose it publicly (no public listeners, no Cloudflare
Tunnel/Funnel).
