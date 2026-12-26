# Rayman Legends Online Manager

Small native 32-bit Win32 GUI to edit the player name, country and friends list
against the private online server. It uses the same per-user identity as
`tools/windows-online/uplay_r1_loader.c`:

- `%LOCALAPPDATA%\RaymanLegendsOnline\player_token.txt` — 32 hex chars; created
  with `BCryptGenRandom` if missing/invalid. `playerId` is the first 8 lowercase
  hex chars (matches the game DLL's `Name#<8hex>` suffix).
- `%LOCALAPPDATA%\RaymanLegendsOnline\name.txt` — player display name, written
  without a trailing newline (trimmed, 1–40 printable ASCII chars).

## Build (Linux cross-compile)

```bash
make -C tools/windows-manager
# -> tools/windows-manager/out/RaymanLegendsManager.exe (PE32, gitignored)
```

Needs `i686-w64-mingw32-gcc` (MinGW-w64) and links `-lwinhttp -lbcrypt`.

## Run / use (Windows)

Start the online server, then run `RaymanLegendsManager.exe`.

- **Username**: display name saved to `name.txt` and sent to the server.
- **Country**: 2 letters, auto-uppercased.
- **Server URL**: default `http://127.0.0.1:8090`, editable.
- **Friends**: list from the server profile; enter a player name or ID and
  click **Request** to send a friend request. Incoming requests appear under
  **Pending requests** with **Accept** and **Reject** buttons. Select a friend
  and click **Remove** to unfriend.
- **Save & Sync**: writes `name.txt` and POSTs `/api/claim` with
  `{"playerId":"...","fresh":false,"name":"...","country":"XX"}`.
- **Reload**: re-reads `name.txt` and GETs
  `/api/profile?playerId=<playerId>` for `name`, `country`, `friends`.
  If `name.txt` already has a name, that local value is kept in the Username
  field; otherwise the server name is shown.
- Friend updates POST `/api/friends` with
  `{"playerId":"...","action":"add|remove","friendId":"..."}` and refresh the
  list from the response or `/api/profile`.

Status text at the bottom reports the result of each request (including HTTP
errors from the server's JSON `error` field).

## Notes

- Cross-compiled and inspected only; not exercised on a real Windows desktop in
  this repo.
- JSON parsing is intentionally minimal (string fields and the `friends`
  array) with no third-party dependencies.
- `player_token.txt` is rewritten only when missing or not exactly 32 hex chars.
