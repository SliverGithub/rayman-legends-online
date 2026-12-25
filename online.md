# online.md — Rayman Legends weekly challenges + real leaderboards handoff

Written 2026-12-18. Research/plan only; no game or runtime code was changed for
this document. Intended for a fresh agent starting the online/challenges work.

Read `AGENTS.md` hard rules first. Important ones for this task:
- Never push/commit or redistribute game data, assets, IPK files, exe/DLLs,
  translated WASM, mods, or captures. Everything here is for the user's own
  local copy.
- Do **not** expose the game publicly (no Cloudflare quick tunnel/Funnel, no
  public listeners). If leaderboards span devices, use Tailscale Serve
  (tailnet-only) or SSH localhost forwarding; never a public server.
- Keep `<your game folder>/` and the ISO
  untouched; use the writable overlay `$GAME_DIR` for game-side files.
- Keep the All Exclusive Characters mod removed.
- User prefers speed over binary size; local build lives at `<playable pack>`
  (not `/tmp`).

## Bottom line

**Yes — a private, self-hosted weekly-challenge + real-leaderboard feature is
feasible, but it is not a switch to flip.** The original online backend
(Ubisoft OnlineSDK/Quazal RendezVous, `onlineconfigservice.ubi.com`, Uplay
authentication) is not implemented in this port, its servers should be assumed
gone, and WebWindows currently has essentially no real network stack in the
browser worker (UDP loopback only, TCP refused, DNS limited to
localhost/webwindows).

Two viable paths:

1. **Recommended first: self-hosted/hybrid path (medium effort, high chance).**
   Use the game's own local challenge content (the maps, modifiers, and
   leaderboard/challenge UI assets are already in the IPKs), get the game to
   launch a chosen challenge locally, capture the player's result, and run our
   own private leaderboard/challenge service (`serve.mjs` + browser overlay).
   This gives **actual real player leaderboards** (real names/scores stored on
   our server) without emulating Ubisoft's proprietary online stack. Native
   in-game leaderboard UI may be reachable with a smaller targeted patch later.
2. **High-effort path: emulate/patch the native online stack.**
   Emulate OnlineConfig HTTP + Quazal RendezVous/PRUDP + auth/tickets + the
   game's competition/OLS leaderboard protocol, or binary-patch high-level
   functions in the exe to feed local data into the native leaderboard screens.
   Needed if the requirement is specifically "the game's own leaderboard screens
   populated by our server, with minimal visible shell changes." Much more
   reverse engineering, auth/crypto, and risk.

Recommended delivery: ship path 1 first end-to-end (working weekly challenge +
real leaderboard + private server), then decide whether to invest in native
in-game UI via path 2. Do not promise native online emulation up front.

## What is already in the game (evidence)

Current patched exe: `$GAME_DIR/Rayman Legends.exe`, version
1.3.140380, 12,104,368 bytes, sha256
`c321765187a4143f6d923e40b162a3c55f279b215f41514360f7a84a8bd2afa5`.
Original copy (do not modify): `<your game folder>/Rayman Legends.exe`,
1.0.91713, sha256 `a6dd5b52afcbf5814b926e63bbd4769f072fc197e6a7891a57b617821c1e870c`.

`strings -t x -n 5 '$GAME_DIR/Rayman Legends.exe'` shows the game has
full challenge/competition/leaderboard code and UI strings baked in. File
offsets in the patched exe (map to VAs with PE sections; use
`tools/lift/pe.py`/Ghidra rather than assuming):

| String / clue | File offset |
|---|---|
| `competitionResult` | `0x515310` |
| `itCompetition` | `0x515322` |
| `leaderboardTitleIcon` | `0x93a9d0` |
| `leaderboardTitle` | `0x93a9e8` |
| `CompetitionFrequencyIcon_Daily_Expert` | `0x93b11c` |
| `CompetitionFrequencyIcon_Weekly_Expert` | `0x93b144` |
| `CompetitionFrequencyIcon_Weekly` | `0x93b16c` |
| `CompetitionFrequencyIcon_Daily` | `0x93b18c` |
| `competitionsLevels` | `0x93b218` |
| `competitionsModes` | `0x93b22c` |
| `/OnlineConfigService.svc/GetOnlineConfig?onlineConfigID=` | `0x983c24` (also near `0x983cdc`) |
| `OnlineConfigHost.txt` | `0x984154` |
| `Online config host overload with content of onlineconfighost.txt : ` | `0x984bb8` |
| `PLAYERID=%s` | `0x996080` |
| `scoreRecapChallengePath` | `0x996d04` |
| `PLAYERID=%s&MAP=%u&WORLD=%u&EPISODE=%d&RUNID=%s&MODE=%s&NBPLAYERS=%d&TIME=%.3f&CHECKPOINTID=%u&` | `0x99d2e8` |
| `PLAYERID=%s&TIMETRAINING=%f&TIMEROUND=%f&OVERTIME=%f&NBPLAYER=%u&WINNERSCORE=%u&LOOSERSCORE=%u&QUITREASON=%s&` | `0x99d3d0` |
| `TOTALPLAYTIME=%03f&MEDALTYPE=%s&CHALLENGETYPE=NA&CHALLENGEMAP=NA&CHALLENGERULE=NA` | `0x99d5a8` |
| `PLAYERID=%s&PLAYERLEVEL=%u&NBPLAYER=%u&CHALLENGETYPE=%s&CHALLENGEMAP=%s&CHALLENGERULE=%s&TIMESPENT=%.3f&NBCOMPLETE=%u&NBDEATH=%u&NBRESTART=%u&BESTSCORETIME=%.3f&BESTSCOREDISTANCE=%.3f&BESTSCORELUMS=%u&NOTV=%s&GHOST=%s&NBLUMSCOLLECTED=%u` | `0x99d7b0` |
| `CHALLENGETYPE=%s&CHALLENGEMAP=%s&CHALLENGERULE=%s&REMAININGTIME=%f&SENDERRDVID=%d&SENDERLEVEL=%d&RECEIVERRDVID=%d&RECEIVERLEVEL=%d` | `0x99da38` |
| `CHALLENGETYPE=%s&CHALLENGEMAP=%s&CHALLENGERULE=%s&SENDERRDVID=%d&RECEIVERRDVID=%d` | `0x99dac0` |
| `HomeNodeDialog_TotalChallengers` | `0x9b2e0c` |
| `scoreRecapChallenge` | `0x9db614` |

Other relevant strings (search with `strings -n 5`; not all offsets listed):
- Challenge types/rules/UI: `Weekly`, `Weekly_Expert`, `Daily`, `Daily_Expert`,
  `DailyExpert`, `CHALLENGE`, `CHALLENGE_ACCEPTED`, `CHALLENGE_SEND`,
  `CHALLENGE_STOP`, `CHALLENGE_MEDAL`, `challengeDuration`,
  `challengeEndDelay`, `challengeEndDelayAfterDistanceSuccess`,
  `challengeExpertColor`, `challenge_castle_Main`, `challenge_goingup_main`,
  `challenge_run_main`, `challengeUnlock`, `challengeLocksOpened`,
  `challengePassword`, `challengeSwitchDelay`, `challengeSwitchSpeed`,
  `challengeTimesUpText`, `playedChallenge`, `totalChallengePlayed`,
  `challengeWorldUnlockMessageSeen`, `challengeBestScoreFX`,
  `challengeFailedFX`, `challengeSuccessFX`, `HomeNodeDialog_Challengers`,
  `HomeNodeDialog_FriendChallengers`, `HomeNodeDialog_NeedOnline`,
  `hasOnlineContent`.
- Leaderboard/rank/medals: `leaderboardTitle`,
  `leaderboardTitleIcon`, `leaderboardTutoText`,
  `leaderboardFocusSpeedThreshold`, `LEADERBOARD_STOP`,
  `itemSwitchLeaderboardName`, `emptyRankingText`, `rankingText`,
  `newScore`, `bestScore`, `bestScoreText`, `competitionResult`,
  `bronzeMedals`, `silverMedals`/`goldMedals`/`diamondMedals`,
  `globalMedalsRank`, `globalMedalsMaxRank`, `confetti_scorerecap%u`,
  `scoreRecapChallenge`, `scoreRecapChallengePath`,
  `defaultScoreRecapPath`, `competitionResult`.
- Challenge/save flags: `config.xml`, `gameconfig`, `onlinedate`,
  `onlinedebug`, `onlinemode`, `onlinesession`, `onlineSynced`, `onlineWanted`,
  `nodedailydate`, `nodedailymap`, `nodedailyname`, `luckyTicketsCounter`,
  `SaveGhost`, `GameSave/SaveGhost/`.
- Online SDK: `OnlineSDK_1.4.12.78954`, `Copyright (c) 1998-2009 Quazal
  Technologies ... 2009-2012 Ubisoft`, `RendezVous`, `prudps:/address=%s;port=%d;stream=%d;sid=%d;PID=%d;CID=1;type=%d`,
  `JobPopulateConfig::WaitForOnlineConfigServiceResponse`,
  `OnlineConfigHost.txt`, `onlineconfigservice.ubi.com`,
  `cert-onlineconfigservice.ubi.com`, `uat-onlineconfigservice.ubi.com`,
  `OnlineConfigClient`, `OnlineConfig ID is not valid`,
  `HandleStateInit: OnlineConfig not ready...`,
  `Logging in to RendezVous...`, `FriendsModule: could not get RendezVous
  credentials`, `UserStorage`, `UbiAuthentication`, `UbiAccountManagement`,
  `Privileges`, `Tracking`, `UplayWin`, `AccountManagement`, `HealthService`,
  `OLSStorageProtocolDDL.h`, `BackEndServices`, `AnonymousBackEndServicesLogin`.
- HTTP/transport: embedded libcurl + OpenSSL 0.9.8l (`HTTPEngineCurlBase`,
  `CURLOPT_SSL_VERIFYPEER`, `HTTP Request GET/POST/PUT`, `TRACE_HTTP`),
  `User-Agent: OnlineSDK HTTP Client, 1.0`, `MiniUPnP`, `EALNetLibInit()`,
  `UDPTransport`, `UDPTransport::Initialize()`.
- Uplay: original loader `<your game folder>/uplay_r1_loader.dll`
  (334,648 B, sha256 `c310f4f8ed145b3dcfb8139a3b8ab70d1c1276b9e99b050db7ea0b04fa5fb370`);
  our stub `$GAME_DIR/uplay_r1_loader.dll` (98,295 B, sha256
  `c21d5355d8fb1d063e3677c16a39f9040a720cb482abbdc49c47d5ee7aadc43f`, built
  from `tools/uplay-stub/uplay_r1_loader.c`).

### Challenge content is already local

The IPK archives contain challenge worlds, templates, UI, audio, and icons
(`PORTING.md` Appendix A has the verified IPK v5 layout; parse read-only):

- `fullLogic_PC.ipk` (9,990,876 B, 8,031 files; `$GAME_DIR/fullLogic_PC.ipk`)
  contains logic/template names for challenge content, e.g.:
  - `cache/itf_cooked/pc/world/challenge/common_challenge/...`
  - `cache/itf_cooked/pc/world/challenge/goingup/...`,
    `.../goingdown/spikyroad/...`, `.../run/challengerun/...`,
    `.../musical/...`, `.../shaolinplaza/...`, `.../drc/drc_run/...`
  - UI: `world/home/actor/challengeframe`, `challengestrip`,
    `challengegraduation`, `world/common/ui/common/challengebonus`,
    `world/common/ui/menuhome/actor/uimenuchallengeselection`,
    `.../uimenuleaderboardselection`, `.../uimenuleaderboardgraph`,
    `.../uiitemleaderboardgraphname`, `uiitemleaderboardgraphnode`,
    `uiitemleaderboardgraphnodecostume`, `uiitemleaderboardgraphnoderank`,
    `uiitemleaderboardgraphpoint`, `uileaderboardgraphbar`,
    `uileaderboardgraphgraduation`, `uiitemchallengeselection`,
    `texticondailychallenge`, `texticondailyexpertchallenge`,
    `texticonweeklychallenge`, `texticonweeklyexpertchallenge`.
    Challenge modes/templates also include `challengechronoicon`,
    `challengechronodistanceicon`, `challengedistanceicon`,
    `challengelumschronoicon`, `challenge_mode.tpl.ckd` etc.
- `Bundle_PC.ipk` (5,627,866,388 B, 27,224 files) holds the bulk of
  render/asset data (same `world/challenge/...` paths and UI art/videos).
- `persistentLoading_PC.ipk` (28,700,558 B, 1,920 files) has challenge SFX
  (`sfx_challenge_confetti_only_*.wav.ckd`, etc.).
- `secure_fat.gf` is the game file table/hashes.

**Unverified but important:** the IPKs definitely contain the challenge
*maps/assets/UI*. It is not yet proven whether weekly rotation/config and
leaderboard entries are also local (cooked templates) or fetched from the dead
online service. Strings like `CompetitionFrequencyIcon_Weekly` /
`competitionsLevels` / `competitionsModes` / `Weekly`, `Weekly_Expert`, `Daily`,
`Daily_Expert` suggest a fixed frequency/category set. First RE task: determine
where challenge selection/schedule comes from and whether the game can enter a
challenge with no online config.

## Why online currently does nothing

1. **Uplay stub is only a startup/identity shim.** `tools/uplay-stub/uplay_r1_loader.c`
   implements the 15 C exports used by the exe (`UPLAY_Startup`,
   `UPLAY_USER_IsConnected`, username/password, events, achievements,
   friends). It reports connected and returns a name, but does not provide
   real Uplay authentication/tickets. `UPLAY_User_GetUsername` currently
   returns the `UPLAY_Startup` third argument (the game's locale/name string);
   for a real leaderboard identity, make player name/ID configurable and
   stable (e.g. host-provided name accepted via a config/file/env, or
   runtime-injected value). Do not use real Ubisoft credentials.
2. **OnlineSDK is statically linked into the exe**, not in a separate DLL.
   It is Ubisoft OnlineSDK 1.4.12.78954 (Quazal RendezVous/EAL + libcurl +
   OpenSSL + MiniUPnP + Ubi account/auth/privileges/tracking/user storage/
   UplayWin). On boot it starts `OnlineConfig::FetchConfig` against
   `onlineconfigservice.ubi.com/OnlineConfigService.svc/GetOnlineConfig?...`
   (or `uat-...`), then authenticates and connects to RendezVous over
   `prudps:` (PRUDP/EAL), then uses game/OLS storage for competitions and
   leaderboards. All of those servers are assumed dead/unavailable and none of
   this is emulated by our runtime.
3. **WebWindows network stack is deliberately in-memory/minimal.**
   - `runtime/wine/afd.mjs` implements `\Device\Afd` sockets in JS: IPv4 UDP
     datagrams only loop back/broadcast within the process
     (`deliver`/`afdIoctl`); TCP `CONNECT` returns `STATUS_CONNECTION_REFUSED`;
     `LISTEN`/`SHUTDOWN` are stubs; option ioctls 220–304 are stored/read per
     socket; unknown ioctls log `fixme socket ioctl ...`.
     There is no browser raw-socket API; in Node this file is also in-memory
     (no real `net`/`dgram` use).
   - `runtime/wine/host.mjs` `winsockCall(code,args)` (around lines
     1268–1310) handles only `gethostbyname` (returns 127.0.0.1 for
     `localhost`/`webwindows`, fails every other host) and `gethostname`
     (`webwindows`). All other ws2_32 Unix calls return `WSAHOST_NOT_FOUND`.
   - `runtime/wine/syscalls.mjs` routes socket handles to `afdOpen` (`open`
     of `\Device\Afd`, around line 1179), `NtDeviceIoControlFile`
     (`afdIoctl`, around line 952), and close to `afdClose` (around line 425);
     it maps `ws2_32.dll` to `WS2_32_UNIXLIB` (around lines 390–391).
     `PORTING.md` §6.2 recorded the OnlineSDK init hitting
     `wwt:socket ioctl 120324 not implemented` (`0x1d604`) in the older
     runtime; current `afd.mjs` still has no handler for that code.
   - Wine's network DLLs are in the bundle: `runtime/node/wine-bundle.mjs`'s
     `NET_DLLS = ['ws2_32','crypt32','dnsapi','nsi','iphlpapi','secur32','bcrypt','normaliz','wldap32','wininet','mpr']`
     (line ~74); worker adds the `network` group when the program imports one
     of them. `winhttp.dll` in `$GAME_DIR` is a PE32 Wine DLL (it is
     in `.wwt-aot`), while `ws2_32` etc. come from the bundle.
   - In the browser worker, synchronous XHR/fetch can talk to the local Node
     server (the existing lazy `httpFile` in `runtime/web/worker.mjs` uses
     synchronous XHR Range reads), and the guest thread can block via the
     cooperative scheduler (`h.threads.block`, used by `afd.mjs` RECV/POLL and
     other syscalls). There is no general TCP bridge yet.

Implication: even if the game's online UI is enabled, DNS/TCP/HTTP requests
fail right now; a network bridge or function-level bypass is required.

## Path 1 — recommended hybrid/self-hosted weekly challenges + real leaderboard

Goal: weekly/daily challenge works privately; leaderboard shows real players'
scores across devices; server only stores small metadata/scores, never game
assets. Keep the existing save system separate (see `save.md`; `/save` is
global+device progress, not leaderboard data).

### Phase 1: get the game to run a challenge offline

1. **Find how challenge mode is gated and launched.**
   - Use Ghidra on the patched exe (or original for similar code; offsets
     differ) to xref the strings above: `uimenuchallengeselection`,
     `uimenuleaderboardselection`, `competitionsLevels`, `competitionsModes`,
     `CompetitionFrequencyIcon_Weekly`, `nodedailydate/map/name`,
     `HomeNodeDialog_NeedOnline`, `hasOnlineContent`, `challenge_unlock`,
     `onlineWanted/onlinemode/onlinesession/onlineSynced/onlinedate`.
   - Inspect `config.xml` / save data fields (use a test save, not the user's
     real save) and game config strings (`gameconfig`, `config.xml`,
     `onlinedebug`, `onlinemode`, `onlineWanted`, `hasOnlineContent`).
   - Try launching existing challenge maps offline: maybe the challenge menu
     is always present but disabled unless `onlineWanted`/`hasOnlineContent`
     or an online config exists; maybe a save/config flag unlocks the menu;
     maybe patching a single gate or serving a minimal online-config response
     is enough.
2. **Learn the OnlineConfig local override hook.** Strings show
   `OnlineConfigHost.txt` and "Online config host overload with content of
   onlineconfighost.txt"; also `SetOnlineConfigServiceHost` and
   `SetOnlineConfigServiceIpAddress`, plus `OnlineConfigService.svc/GetOnlineConfig?onlineConfigID=`.
   Locate the file path the game reads for `OnlineConfigHost.txt` (game dir
   / `C:\app`, working dir, `%APPDATA%`, registry?) and whether contents are a
   hostname/IP or URL. If it is a simple host override, we can supply a virtual
   file through the runtime's `files` map/`C:\app` overlay (don't touch
   `RaymanLegends/app`) and serve `GetOnlineConfig` from our private Node
   server on localhost/tailnet. Trace `JobPopulateConfig` /
   `OnlineConfigClient::FetchConfig` in Ghidra for expected response format
   (XML/JSON? fields: sandbox URL, RendezVous credentials/endpoints, config
   IDs, competition levels/modes). Also check `GameSessionGenerated.py file is
   not found` — may be a debug data-file probe, not critical.
3. **Decide the launch seam.** Options, easiest first:
   - Config/save flags or a minimal fake OnlineConfig response so native
     challenge selection UI works.
   - Patch one or more functions/gates in a copy of the exe before translation
     (same approach as `ratio.md`: patch bytes in JS in `worker.mjs`/`node/wine.mjs`
     after loading the user's exe, then update AOT/caches; never edit original
     files). Or hook the relevant guest function/vtable in runtime memory.
   - If native challenge selection UI proves hard, launch challenge maps via
     an internal game entry point / test/console hook / save-level patches and
     verify the game's challenge rules/HUD/score recap work; capture evidence.
4. **Enumerate the challenge pool and rules.** List all `world/challenge/...`
   templates from `Bundle_PC.ipk`/`fullLogic_PC.ipk` (IPK v5 parser per
   `PORTING.md` Appendix A), map internal names to visible challenge names/
   rules (time/distance/lums; normal/expert; daily/weekly; maybe "musical",
   "run", "goingup", "goingdown", "shaolinplaza", "drc"), and define a weekly
   rotation list. Check whether `competitionsLevels`/`competitionsModes` in
   the exe/config already define this. Challenge rule names likely match
   `CHALLENGETYPE`, `CHALLENGEMAP`, `CHALLENGERULE` query/telemetry strings.

### Phase 2: build the private leaderboard/challenge backend

Keep it same-origin in `runtime/web/serve.mjs` or a small separate private
service reachable through it; Tailscale Serve/SSH tunnel only.

Suggested endpoints (`serve.mjs` already handles `/save`; add `/api/...` routes
near it; note `sw.js` only intercepts navigate/`/game/.index.json`/`/runtime/`/
`/target/`/`/aot/`, so `/api/` goes straight to network and is not cached):
- `GET /api/challenges` — current week/day, active list with local map/rule
  identifiers, display name, frequency (`daily`/`weekly`, expert flag),
  start/end timestamps. Use ISO-week UTC (or a documented timezone) and a
  deterministic pool rotation from a checked-in/hosted config file; include
  admin override to pin the current challenge set for testing.
- `GET /api/leaderboard?challenge=<id>&scope=all|friends&limit=...` — sorted
  entries (rank, playerId, displayName, score/time/distance/lums, medal,
  submittedAt). Support "around me" if name known.
- `POST /api/leaderboard` (or `/api/score`) — submit result with playerId/name,
  challengeId, score fields; validate types/ranges, challenge window, and
  keep best score per player per challenge (or all runs for verification);
  return updated rank. No arbitrary file writes/path traversal.
- Optional `GET /api/player/<id>`.
- Persistence: small JSON/NDJSON or SQLite in a private data dir (e.g.
  `<online data dir>/online/leaderboards.json` or a dedicated
  `--online-data DIR` under the server root; local test dir under
  `<home>/...`, not `/tmp`). Do not mix into `.wwt-save/global.json`.
- Server-side stores only challenge metadata + scores + names; no game data.

Data model suggestion:
```json
{
  "challenges": [
    {
      "id": "2026-W51-weekly-normal",
      "weekStart": "2026-12-14T00:00:00Z",
      "frequency": "weekly",
      "expert": false,
      "map": "<game challenge map id>",
      "rule": "<game rule id>",
      "title": "Weekly Challenge",
      "startAt": 0,
      "endAt": 0
    }
  ],
  "scores": {
    "<challengeId>": [
      {
        "playerId": "device-or-token",
        "name": "Player",
        "timeMs": 0,
        "distance": 0,
        "lums": 0,
        "deaths": 0,
        "restarts": 0,
        "completed": true,
        "submittedAt": 0
      }
    ]
  }
}
```
Field names should be finalized after seeing what the game actually reports.

### Phase 3: score capture + player identity + UI

- **Identity:** `tools/uplay-stub/uplay_r1_loader.c` currently returns a
  hardcoded/`UPLAY_Startup`-derived name. Add a real configurable player name
  (e.g. read from a virtual file/registry/env injected by the runtime, or get
  name from the page through a host API/virtual file). Don't rely on real
  Uplay accounts. Device/player ID can be a generated UUID stored in
  localStorage/IndexedDB or server-issued; display name in leaderboard.
- **Capture result:** easiest is hooking the game's result/score update path.
  Look at xrefs to `PLAYERID=%s&PLAYERLEVEL=...` (`0x99d7b0`), the
  `CHALLENGETYPE=...` strings (`0x99da38`, `0x99dac0`), `scoreRecapChallenge`
  (`0x9db614`), `scoreRecapChallengePath` (`0x996d04`), `newScore`,
  `bestScore`, `LEADERBOARD_STOP`, `leaderboardTitle`. Those format strings
  look like HTTP/telemetry payloads or URL query strings; find the function
  that formats them and what fields it has (player ID, challenge type/map/rule,
  time spent, deaths/restarts, best score time/distance/lums, lums collected,
  ghost). Use it as the canonical score format and feed a `Runtime` host hook
  or a small patch so our page receives the result (worker `postMessage` to
  `app.mjs`), then `app.mjs` POSTs it to our `/api/leaderboard`.
  If network/function capture is too involved initially, start with a manual
  "submit my result" panel in the browser overlay to prove the backend +
  leaderboard, then automate capture.
- **UI:** phase 1 can be a browser overlay/panel in the play shell
  (`runtime/web/index.html`/`app.mjs`), e.g. a leaderboard button showing
  current challenge, week timer, top scores, player's rank, player name
  editor, and submission status. It sits outside the game canvas and needs no
  protocol emulation. `serve.mjs` serves `/api/`, page fetches same-origin;
  keep COOP/COEP headers and Tailscale-only exposure. Later, if path 2 native
  UI is desired, feed the same backend into the game's own leaderboard screens.
- **Real leaderboards, not fake:** entries are submitted by real clients and
  sorted server-side. For a private friends/tailnet board, basic validation
  (non-negative finite numbers, plausible upper bounds, challenge window,
  one best per player per challenge, optional "verified" flag) is enough;
  document that client scores are trusted unless you add replay/ghost
  verification. Do not show invented/synthetic scores as "actual".

### Phase 4: weekly rotation

- Schedule deterministic weekly challenge IDs in server config; test with
  `?challenge=...` or server override so you can run any week's selection
  without waiting.
- Decide how game map/rule selection maps to server config; keep a local
  fallback/offline mode if the backend is unreachable.
- Add optional per-week archives (past leaderboards) and admin reset/seed
  endpoints kept private.
- Do not expose publicly; if multiple users need access, use Tailscale
  Serve/tailnet or SSH tunnel. Back up server data and user saves before
  testing; never touch remote `save/global.json` during tests.

## Path 2 — native in-game leaderboard/challenge UI (higher effort)

Only needed if in-game native screens must show our leaderboard. Two subpaths:

### 2A. Emulate the Ubisoft online stack

Required pieces (from exe strings/Ghidra):
- **OnlineConfig HTTP(S):** `GET /OnlineConfigService.svc/GetOnlineConfig?onlineConfigID=...`
  to `onlineconfigservice.ubi.com` / `uat-onlineconfigservice.ubi.com`; maybe
  redirect via `OnlineConfigHost.txt` to our local server. Determine config
  format (`JobPopulateConfig::WaitForOnlineConfigServiceResponse`,
  `OnlineConfigClient`, sandbox address fields) and supply game config IDs/
  backend URLs/credentials. Embedded libcurl/OpenSSL 0.9.8l; `HTTPCurlRequest`
  strings mention `CURLOPT_SSL_VERIFYPEER, 0` (at least for some config) so
  plain HTTP/self-signed local endpoint may be possible; verify.
- **Ubi auth / tickets / RendezVous login:** classes/strings
  `AuthenticationFoundation`, `UbiAuthenticationClient`, `JobAnonymousBackEndServicesLogin`,
  `UplayWinClient`, `AccountManagement`, `Privileges`, `Tracking`,
  `UserStorage`, `AnonymousBackEndServicesLogin`; ticket/key derivation
  (`JobTicketManagerLogin::DeriveKey`, `RequestTicket`, `Authentication
  ConnectEndPoint`). Implementing or bypassing authentication/tickets is
  nontrivial (crypto/protocol).
- **Quazal RendezVous transport:** `prudps:/address=...;port=...;stream=...;sid=...;PID=...;CID=1;type=...`,
  EAL/NetZ, UDP transport, `UDPTransport::Initialize()`,
  `ClientProtocolRequestBroker`, `ServiceClient`, notification events.
  Need a PRUDP/RDV server compatible with OnlineSDK 1.4.12; consider whether
  open-source Quazal/RendezVous server emulation exists for other Ubisoft
  titles and can be adapted (research separately; do not copy proprietary
  code/keys; respect legal/private-use rules). This is a large protocol RE
  project.
- **Game services:** game-specific competition/leaderboard/OLS storage
  (`OLSStorageProtocolDDL.h` from `d:\rl_pc\patch\src\online\onlineserver\generated\`,
  `competitionResult`, `competitionsLevels`, `UserStorage` calls,
  `playedChallenge`, challenge invitations). Must serve challenge schedule and
  leaderboard entries in expected wire format, with rank/medal/ghost metadata.
- **Network bridge in WebWindows:** current `afd.mjs` only loops UDP locally;
  implement real/proxied networking privately. Options:
  - Node side: give `afd.mjs` real `net`/`dgram` sockets or a proxy tunnel for
    capture/dev (helpful for protocol RE; only local/test).
  - Browser side: proxy through `serve.mjs` (or a private sidecar) using
    synchronous XHR/fetch + cooperative `threads.block` for async waits, or
    intercept at `ws2_32`/winhttp/AFD level and emulate connections to a
    virtual `127.0.0.1`/localhost backend. Remember the guest thread must
    block/yield while waiting (`h.threads.block` pattern in `afd.mjs`); do
    not block the browser worker event loop with busy loops, and preserve
    the thread scheduler.
  - Or bypass networking entirely by patching the high-level functions that
    parse/serve config/leaderboard results.

### 2B. Targeted binary/function patching (often better than full emulation)

Instead of emulating PRUDP/auth, find the high-level callbacks where the game:
1. receives online config / determines online availability,
2. receives competition/challenge definitions,
3. receives leaderboard rows / submits scores.

Patch or hook those functions (PE bytes before translation like `ratio.md`, or
guest-memory/vtable hook in `host.mjs`/syscalls) to return data from our
private backend (via host bridge) or minimal static data; then native UI can
render our challenge/leaderboard. This avoids auth/crypto/PRUDP but requires
Ghidra analysis to identify structures, calling conventions (MSVC C++ thiscalls
on x86), memory ownership/free rules, and careful testing to avoid crashes.
Good middle ground: use native challenge launch/gameplay and native leaderboard
UI data structures, inject leaderboard lists at the insertion point; keep the
browser overlay as fallback until native UI is proven.

## Runtime/network integration pointers (WebWindows)

All paths relative to `$WEBWINDOWS_DIR` unless absolute.

- `runtime/wine/afd.mjs` — AFD socket device:
  - `afdOpen`/`afdClose` socket objects; `deliver` UDP loopback/broadcast;
    `afdIoctl` handles `CREATE`, `BIND`, `CONNECT` (TCP refused), `SENDMSG`,
    `RECVMSG`/`RECV` (blocks thread via `h.threads.block`), `POLL`/select,
    `GET_INTERFACE_LIST`, `EVENT_SELECT`/`GET_EVENTS`, option ioctls 220–304;
    unknown ioctl logs `socket ioctl <hex> not implemented` (the old
    `0x1d604`/120324 needs identification/handling).
  - Best place to add diagnostics/proxy transport or a virtual localhost
    backend.
- `runtime/wine/host.mjs`:
  - `WS2_32_UNIXLIB = 0x6000` (`~line 35`), unixCall routing (`~line 1246`),
    `winsockCall` (`~lines 1268-1310`): only `gethostbyname`
    localhost/webwindows + `gethostname`; extend for hostname→127.0.0.1
    mapping/proxy if needed. Note stale comment says AFD device does not
    exist; actual `syscalls.mjs` now routes AFD to `afd.mjs`.
  - File hooks `onFileWrite`/`onFileDelete`/`onDirCreate`/`caseNames` are
    used by saves (`save.md`); avoid breaking them.
- `runtime/wine/syscalls.mjs`:
  - imports `afdOpen/afdIoctl/afdClose`; maps `ws2_32.dll` unixlib
    (`~390-391`); `NtDeviceIoControlFile` routes socket handles to
    `afdIoctl` (`~952`); `openFile` maps `\Device\Afd` to `afdOpen`
    (`~1179-1181`); handle close calls `afdClose` (`~425`).
  - File system is in-memory map + lazy host-backed files; can inject virtual
    files (e.g. `OnlineConfigHost.txt`/player config) through worker `files`
    map or runtime overlay rather than modifying `RaymanLegends/app`.
- `runtime/wine/unix.mjs` — Wine Unix side (`WIN32U_UNIXLIB` etc.), not a
  separate winsock module; `host.mjs` handles WS2_32 unix calls directly.
- `runtime/node/wine-bundle.mjs` — bundle builder; `NET_DLLS` line ~74
  (`ws2_32`,`crypt32`,`dnsapi`,`nsi`,`iphlpapi`,`secur32`,`bcrypt`,`normaliz`,
  `wldap32`,`wininet`,`mpr`); `TRANSLATE_FLAGS` line ~81; manifest flags
  (currently no `flags` field; previous speed.md suggests recording
  `memTraps`). `winhttp.dll` in `$GAME_DIR` is a PE32 Wine DLL and
  is in `.wwt-aot/manifest.json` (`winhttp.dll`).
- `runtime/web/worker.mjs`:
  - `runOnWine` boots Wine host/display/d3d; passes `save` to page; lazy game
    files via `httpFile` (sync XHR Range, `~lines 60-75`) or OPFS handles;
    worker has `fetch`/XHR available for our own API/proxy; use
    `postMessage` to page for score/result events; worker uses shared
    memory/SAB and `window.webwindows` APIs.
  - `wantsD3D`/group selection includes network DLLs when program imports them
    (`NET_DLLS`/`network` group); keep groups for Rayman.
  - Current source is changing (hashes changed during 2026-12-17/18 work);
    re-grep line numbers and sync.
- `runtime/web/app.mjs` + `runtime/web/index.html`:
  - Page shell/input/canvas and debug API (`window.webwindows.*`), play mode
    with `/` (device save) and `/global`; current source also has a
    `save-worker.mjs` new file (check before editing); put leaderboard overlay/
    player-name UI here; `app.mjs` already has log/record/save/preload logic;
    avoid breaking the save system (`save.md`).
  - Service worker `runtime/web/sw.js` caches `/runtime/`, `/target/`, `/aot/`
    with fixed cache name `wwt-shell-v1`; don't place dynamic API under those
    prefixes (use `/api/...`), and bump cache version if changing shell JS so
    existing profiles don't serve stale code.
- `runtime/web/serve.mjs`:
  - Node development/static server: `/game/` range streaming, `/aot/`
    sendFile with immutable cache (except manifest no-store), `/save` JSON
    global save routes (`~lines 199-238` current; earlier reference), COOP/
    COEP headers (`isolation`), `--host` loopback (`--game`, `--save`),
    TLS args exist but remote service currently loopback HTTP via Tailscale.
  - Add `/api/challenges`, `/api/leaderboard`, `/api/score` here or proxy to
    a sidecar; validate JSON/size/limits; don't expose publicly.
  - Remote deployment `<online data dir>` runs
    `serve.mjs 8099 ... --host 127.0.0.1 --game .../game --save .../save`
    under `rayman-legends.service`; Tailscale Serve is tailnet-only; SSH
    tunnel works. After edits sync files and restart service; verify hashes.
- `runtime/web/worker.mjs` + `runtime/wine/host.mjs` also host the existing
  `/save` global/device system; keep leaderboard data separate; see `save.md`.
- `tools/uplay-stub/uplay_r1_loader.c` / `Makefile` — stub build
  (`make -C tools/uplay-stub` -> `tools/uplay-stub/out/uplay_r1_loader.dll`,
  gitignored); copy to `~/rl-run/uplay_r1_loader.dll` only with backup +
  AOT regeneration/sync. Original preserved at
  `<your game folder>/uplay_r1_loader.dll`.
  `~/rl-run/.wwt-aot/manifest.json` includes `uplay_r1_loader.dll`; change
  the DLL -> AOT hash mismatch -> runtime fallback translation unless
  regenerated (see HANDOFF §AOT). Other stub dirs (`bink-stub`,
  `dinput-stub`, `xinput-stub`) are unrelated input/video shims.
- `tools/lift/`:
  - `ghidra_run.py` (pyghidra analysis, outputs functions/basic blocks/flows/
    import xrefs/uplay callers), `pe.py` (PE32 reader; map file offsets to VAs
    with sections), `README.md`, `build.py`/`emit.py`/`verify.py` for route-A
    lift (probably not needed for route E online work, but useful for
    automated function/instruction inspection and PE parsing).
  - Existing analysis: `~/legends-lift/ghidra-out/functions.json`
    (~98 MB, original exe 1.0.91713), `import_xrefs.json`, `uplay_callers.c`,
    `seeds.json`; PyGhidra project `~/legends-lift/pyghidra-proj/rl/rl.gpr`
    (original exe). Venv `~/.cache/legends-lift/venv/bin/python`;
    Ghidra install `/opt/ghidra` (`pyghidra` also on PATH). Re-run/re-import
    the patched 1.3.140380 exe for exact offsets/hashes; original can help
    match function patterns/names. `ghidra_run.py` header documents run env:
    `LIFT_OUT=... GHIDRA_INSTALL_DIR=/opt/ghidra <venv>/bin/python tools/lift/ghidra_run.py`.
  - Existing `ratio.md` shows how to patch exe bytes before translation in
    both Node and browser (`worker.mjs` before sha256/translate; Node
    `wine.mjs`), plus guest-memory caveats; reuse that approach if patching.
- `tools/webwindows/game-support.patch` — exported WebWindows diff (currently
  ~195 KB, updated by concurrent work); export after any change:
  `cd $WEBWINDOWS_DIR && git diff > tools/webwindows/game-support.patch`.
- `PORTING.md` — §6.2 (OnlineSDK/socket failure, 120324), §8.5 (original
  OnlineSDK/Quazal dead; co-op design), §10 (multiplayer design, not
  implemented), Appendix A (IPK v5 layout), Appendix B (uplay exports);
  `HANDOFF.md` (deployment/build rules); `save.md` (save system, `/save`,
  global/device, test caution); `speed.md` (perf/audio/freeze context).
- `~/pw/` — existing Playwright headless helpers/screenshots (Chromium at
  `~/.cache/ms-playwright/chromium-1217/chrome-linux64/chrome`;
  scripts like `bootcheck.mjs`, `buttonprobe.mjs`, `saveprobe*.mjs`,
  `bidi_test*.mjs`). FireFox tests need `dom.webgpu.enabled=true`; BiDi on
  9222 with `user_pref("remote.allow-origin","*")`. Scripts under `~/pw`
  are historical and may use `/tmp`/old assumptions; inspect before running,
  use isolated profiles/save dirs, never overwrite the user's save.
- Local pack `<playable pack>` (full `-O 1` build; copies runtime/bundle)
  and remote `<online data dir>` (service) must be kept in sync
  with changed runtime files; local `$GAME_DIR` is the overlay with
  patched exe/DLLs/IPKs/AOT; original `RaymanLegends/app` untouched.

## Debugging / investigation plan for the next agent

1. **Trace current online failure in the browser** (read-only diagnostics):
   - Add temporary, guarded logs in `runtime/wine/host.mjs` (`winsockCall`),
     `runtime/wine/afd.mjs` (`afdIoctl` default / `CONNECT` / DNS),
     `runtime/wine/syscalls.mjs` file opens, to see requested hostnames, ports,
     ioctls, and files (e.g. `OnlineConfigHost.txt` probes). Keep logs
     rate-limited so they don't hurt performance.
   - Run local server from `<playable pack>` on a temp port with
     `--game $GAME_DIR --save $SAVE_DIR`
     (isolated save dir) and a fresh browser profile; log `window.webwindows`
     status/lastRun and `?debug=...` if useful. Watch for
     `wwt:socket ioctl 1d604 not implemented`, DNS failure for
     `onlineconfigservice.ubi.com`/`cert-onlineconfigservice...`, HTTP
     attempts (`HTTP Request GET/POST/PUT`, `OnlineConfig` debug strings).
   - When testing real game UI, keep the known 2-1 freeze/perf issues in mind
     (`HANDOFF.md`/`speed.md`); use safe navigation and back up saves.
2. **Ghidra xrefs** for the key strings/offsets in the patched exe:
   - OnlineConfig host override/fetch (`OnlineConfigHost.txt`,
     `/OnlineConfigService.svc/GetOnlineConfig?...`, `JobPopulateConfig`).
   - Online availability/UI gates (`HomeNodeDialog_NeedOnline`,
     `hasOnlineContent`, `uimenuchallengeselection`, `onlineWanted`,
     `onlinemode`, `onlineSynced`, `onlinesession`).
   - Challenge schedule/map/rule selection (`competitionsLevels`,
     `competitionsModes`, `CompetitionFrequencyIcon_*`, `nodedaily*`,
     `challenge_*` identifiers).
   - Score/leaderboard paths (`PLAYERID=%s&...`, `CHALLENGETYPE=...`,
     `scoreRecapChallenge`, `leaderboardTitle`, `LEADERBOARD_STOP`,
     `newScore`, `bestScore`).
   - Optional native online stack classes if pursuing Path 2A.
3. **IPK challenge inventory**: write a read-only IPK v5 lister (per
   `PORTING.md` Appendix A) and dump paths matching `challenge`, `competition`,
   `leaderboard`, `menuhome`, `config` across `fullLogic_PC.ipk`,
   `persistentLoading_PC.ipk`, and (streaming/index only, 5.6 GB!) `Bundle_PC.ipk`.
   Do not extract/redistribute into the repo; keep any scratch under user
   dirs, not committed.
4. **Prove an isolated backend** first with synthetic test entries and the
   browser overlay; then integrate challenge launch/score capture once the
   game seam is known. Keep the original global/device save system
   (`save.md`) and its paths untouched.

## Open questions / risks to resolve before coding too far

- Does challenge selection work offline with a config/save flag, or does it
  require an OnlineConfig response? What is the exact shape of OnlineConfig
  and how does `OnlineConfigHost.txt` override it? (High-leverage first test.)
- Are weekly challenge definitions/maps/rotation present in IPKs/cooked logic,
  or only fetched from the online backend? Assets are present; selection
  schedule needs confirmation.
- What is the actual score payload/leaderboard ranking format (time vs distance
  vs lums; expert vs normal; medals/rank)? The `PLAYERID=...` strings are
  strong leads.
- How to provide stable player names/IDs without real Uplay accounts;
  `UPLAY_GET_USER...` stub/username behavior; friends/ghosts may be optional.
- Network bridge vs function-patch tradeoff; browser worker cannot open raw
  sockets, and guest threads run synchronously except scheduler-blocked waits;
  do not introduce blocking busy-waits or hurt game FPS (user prioritizes
  speed).
- Legal/privacy: private/Tailscale-only; no public tunnel; no game data upload;
  leaderboard server stores only names/scores; respect user's own copy and
  existing hard rules. No real Ubisoft credentials/keys from third parties.
- Concurrent runtime edits: `app.mjs`, `worker.mjs`, `serve.mjs`, `sw.js`,
  `save-worker.mjs` changed during 2026-12-17/18; check `sha256sum` and
  `git status` in `$WEBWINDOWS_DIR`, sync `<playable pack>`
  and `<online data dir>` after changes, and keep `game-support.patch`
  updated. Do not assume line numbers above stay exact; grep function names.
- Current unresolved 2-1 freeze and performance state must not be conflated
  with online work; test changes in small isolated steps, preserve saves and
  backups.

## Quick path checklist for the next agent

1. Read `HANDOFF.md`, `PORTING.md` §6.2/§8.5/Appendix A, `save.md` (save
   behavior), `ratio.md` (patching pattern).
2. Instrument DNS/AFD/HTTP and capture what the game tries at boot/online menu.
3. Ghidra xrefs for `OnlineConfigHost.txt`, `GetOnlineConfig`, challenge/
   leaderboard strings; locate launch/online gates and score payload format.
4. Decide Path 1 vs Path 2 after step 3; start Path 1 backend + overlay if
   native UI can wait.
5. Build `/api/...` leaderboard service in isolated server instance; test with
   synthetic entries; then get one real challenge score round-trip from the
   game (capture patch/hook + player identity).
6. Sync changed runtime files to pack/remote, verify hashes, test over
   Tailscale/SSH private access, and back up user saves.
