/* Rayman Legends Online Manager — tiny native Win32 profile/friends GUI.
 * Reads/creates the same per-user identity as uplay_r1_loader.dll:
 *   %LOCALAPPDATA%\RaymanLegendsOnline\player_token.txt
 * and edits %LOCALAPPDATA%\RaymanLegendsOnline\name.txt.
 * Plain WinHTTP + minimal JSON extraction, no external dependencies.
 *
 * Build (32-bit): make -C tools/windows-manager
 */
#define _WIN32_WINNT 0x0601
#include <windows.h>
#include <winhttp.h>
#include <bcrypt.h>
#include <ctype.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <wchar.h>

#define DEFAULT_SERVER "http://127.0.0.1:8090"
#define MAX_FRIENDS 128
#define FRIEND_LEN 65

#define IDC_SAVE 101
#define IDC_RELOAD 102
#define IDC_ADD 103
#define IDC_REMOVE 104
#define IDC_ACCEPT 105
#define IDC_REJECT 106
#define IDC_NAME 201
#define IDC_COUNTRY 202
#define IDC_SERVER 203
#define IDC_FRIEND 204
#define IDC_FRIENDS 205
#define IDC_STATUS 206
#define IDC_PLAYER 207
#define IDC_REQUESTS 208
#define WM_RELOAD (WM_APP + 1)

static HINSTANCE g_inst;
static HWND g_editName, g_editCountry, g_editServer, g_editFriend, g_editPlayer;
static HWND g_listFriends, g_listRequests, g_status;
static char g_dir[MAX_PATH * 2];
static char g_token[33];
static char g_player_id[9];
static char g_friends[MAX_FRIENDS][FRIEND_LEN];
static int g_friend_count;
static char g_requests[MAX_FRIENDS][FRIEND_LEN];
static int g_request_count;

/* ---- small helpers ----------------------------------------------------- */
static void trim(char *s) {
  char *p = s;
  while (*p && isspace((unsigned char)*p)) p++;
  if (p != s) memmove(s, p, strlen(p) + 1);
  size_t n = strlen(s);
  while (n > 0 && isspace((unsigned char)s[n - 1])) s[--n] = 0;
}

static int valid_server_url(const char *u) {
  return !strncmp(u, "http://", 7) || !strncmp(u, "https://", 8);
}

static void init_datadir(void) {
  if (g_dir[0]) return;
  const char *lad = getenv("LOCALAPPDATA");
  if (lad && lad[0]) snprintf(g_dir, sizeof(g_dir), "%s\\RaymanLegendsOnline", lad);
  else snprintf(g_dir, sizeof(g_dir), "RaymanLegendsOnline");
  CreateDirectoryA(g_dir, NULL);
}

static int read_text_file(const char *path, char *buf, int size) {
  if (size <= 0) return 0;
  buf[0] = 0;
  HANDLE h = CreateFileA(path, GENERIC_READ, FILE_SHARE_READ | FILE_SHARE_WRITE,
                         NULL, OPEN_EXISTING, FILE_ATTRIBUTE_NORMAL, NULL);
  if (h == INVALID_HANDLE_VALUE) return 0;
  DWORD n = 0;
  int ok = ReadFile(h, buf, (DWORD)(size - 1), &n, NULL) ? (int)n : 0;
  CloseHandle(h);
  if (ok < 0) ok = 0;
  if (ok > size - 1) ok = size - 1;
  buf[ok] = 0;
  trim(buf);
  return (int)strlen(buf);
}

static int write_text_file(const char *path, const char *contents) {
  HANDLE h = CreateFileA(path, GENERIC_WRITE, FILE_SHARE_READ | FILE_SHARE_WRITE,
                         NULL, CREATE_ALWAYS, FILE_ATTRIBUTE_NORMAL, NULL);
  if (h == INVALID_HANDLE_VALUE) return 0;
  DWORD len = (DWORD)strlen(contents), w = 0;
  int ok = WriteFile(h, contents, len, &w, NULL) && w == len;
  CloseHandle(h);
  return ok;
}

static int to_wide(const char *s, wchar_t *w, int wcap) {
  int n = MultiByteToWideChar(CP_UTF8, 0, s, -1, w, wcap);
  if (n <= 0) n = MultiByteToWideChar(CP_ACP, 0, s, -1, w, wcap);
  if (n <= 0) { if (wcap > 0) w[0] = 0; return 0; }
  return 1;
}

static void set_utf8(HWND h, const char *s) {
  wchar_t w[1024];
  if (to_wide(s, w, 1024)) SetWindowTextW(h, w);
  else SetWindowTextW(h, L"");
}

static void get_utf8(HWND h, char *out, int outsz) {
  wchar_t w[1024];
  if (outsz <= 0) return;
  out[0] = 0;
  GetWindowTextW(h, w, 1024);
  if (!WideCharToMultiByte(CP_UTF8, 0, w, -1, out, outsz, NULL, NULL)) out[0] = 0;
  out[outsz - 1] = 0;
}

static void set_status(const char *msg) {
  set_utf8(g_status, msg);
}

/* ---- identity ---------------------------------------------------------- */
static void init_identity(void) {
  init_datadir();
  char path[sizeof(g_dir) + 64], tok[128];
  snprintf(path, sizeof(path), "%s\\player_token.txt", g_dir);
  int n = read_text_file(path, tok, sizeof(tok));
  int valid = (n == 32);
  for (int i = 0; valid && i < 32; i++) {
    if (!isxdigit((unsigned char)tok[i])) valid = 0;
  }
  if (!valid) {
    unsigned char rnd[16];
    if (BCryptGenRandom(NULL, rnd, sizeof(rnd), BCRYPT_USE_SYSTEM_PREFERRED_RNG) != 0) {
      srand(GetTickCount());
      for (int i = 0; i < 16; i++) {
        rnd[i] = (unsigned char)(rand() ^ (GetTickCount() >> (i & 7)));
      }
    }
    static const char hex[] = "0123456789abcdef";
    for (int i = 0; i < 16; i++) {
      tok[i * 2] = hex[rnd[i] >> 4];
      tok[i * 2 + 1] = hex[rnd[i] & 15];
    }
    tok[32] = 0;
    write_text_file(path, tok);
  } else {
    for (int i = 0; i < 32; i++) tok[i] = (char)tolower((unsigned char)tok[i]);
    tok[32] = 0;
  }
  memcpy(g_token, tok, 33);
  memcpy(g_player_id, tok, 8);
  g_player_id[8] = 0;
}

static void sanitize_local_name(char *name) {
  int o = 0;
  for (int i = 0; name[i] && o < 40; i++) {
    unsigned char c = (unsigned char)name[i];
    if (c >= 0x20 && c <= 0x7e) name[o++] = (char)c;
  }
  name[o] = 0;
  trim(name);
}

/* ---- minimal JSON ------------------------------------------------------ */
static const char *skip_ws(const char *p) {
  while (*p == ' ' || *p == '\t' || *p == '\r' || *p == '\n') p++;
  return p;
}

static const char *json_value_for_key(const char *json, const char *key) {
  char pat[80];
  snprintf(pat, sizeof(pat), "\"%s\"", key);
  size_t plen = strlen(pat);
  const char *p = json;
  while ((p = strstr(p, pat)) != NULL) {
    const char *q = skip_ws(p + plen);
    if (*q == ':') return skip_ws(q + 1);
    p++;
  }
  return NULL;
}

/* Parses a JSON string at *pp, advancing *pp past the closing quote. */
static int json_parse_string(const char **pp, char *out, int outsz) {
  const char *p = skip_ws(*pp);
  if (*p != '"') return 0;
  p++;
  int o = 0;
  while (*p && *p != '"') {
    unsigned char c = (unsigned char)*p++;
    if (c == '\\') {
      char e = *p++;
      if (!e) return 0;
      if (e == 'n') c = '\n';
      else if (e == 'r') c = '\r';
      else if (e == 't') c = '\t';
      else if (e == 'b') c = '\b';
      else if (e == 'f') c = '\f';
      else if (e == 'u') {
        unsigned v = 0;
        for (int i = 0; i < 4; i++) {
          char h = *p++;
          if (!h) return 0;
          v <<= 4;
          if (h >= '0' && h <= '9') v |= (unsigned)(h - '0');
          else if (h >= 'a' && h <= 'f') v |= (unsigned)(h - 'a' + 10);
          else if (h >= 'A' && h <= 'F') v |= (unsigned)(h - 'A' + 10);
          else return 0;
        }
        c = v < 0x80 ? (unsigned char)v : '?';
      } else c = (unsigned char)e;
    }
    if (out && o < outsz - 1) out[o++] = (char)c;
  }
  if (*p != '"') return 0;
  if (out && outsz > 0) out[o] = 0;
  *pp = p + 1;
  return 1;
}

static int json_extract_string(const char *json, const char *key, char *out, int outsz) {
  if (!json || !out || outsz <= 0) return 0;
  out[0] = 0;
  const char *v = json_value_for_key(json, key);
  if (!v) return 0;
  return json_parse_string(&v, out, outsz);
}

/* Skips one JSON value; returns pointer just past it, or NULL on error. */
static const char *json_skip_value(const char *p) {
  p = skip_ws(p);
  if (*p == '"') {
    char d[2];
    return json_parse_string(&p, d, sizeof(d)) ? p : NULL;
  }
  if (*p == '{' || *p == '[') {
    char open = *p, close = (open == '{') ? '}' : ']';
    int depth = 0;
    while (*p) {
      if (*p == '"') {
        char d[2];
        if (!json_parse_string(&p, d, sizeof(d))) return NULL;
        continue;
      }
      if (*p == open) depth++;
      else if (*p == close) {
        depth--;
        if (depth == 0) return p + 1;
      } else if ((open == '{' && *p == '[') || (open == '[' && *p == '{')) {
        /* Nested other bracket: still balanced by same-depth skip below. */
        const char *np = json_skip_value(p);
        if (!np || np == p) return NULL;
        p = np;
        continue;
      }
      p++;
    }
    return NULL;
  }
  const char *start = p;
  while (*p && *p != ',' && *p != '}' && *p != ']' && !isspace((unsigned char)*p)) p++;
  return p == start ? NULL : p;
}

/* Parses an array of friend strings (or friend objects with id fields). */
static int json_extract_string_array(const char *json, const char *key,
                                     char items[][FRIEND_LEN], int maxitems) {
  if (!json) return -1;
  const char *p = json_value_for_key(json, key);
  if (!p || *p != '[') return -1;
  p = skip_ws(p + 1);
  int n = 0;
  while (*p && *p != ']') {
    if (*p == '"') {
      char tmp[256];
      if (!json_parse_string(&p, tmp, sizeof(tmp))) break;
      if (tmp[0] && n < maxitems) {
        snprintf(items[n], FRIEND_LEN, "%.*s", FRIEND_LEN - 1, tmp);
        n++;
      }
    } else if (*p == '{') {
      const char *end = json_skip_value(p);
      if (!end) break;
      char obj[512], id[128] = "";
      size_t len = (size_t)(end - p);
      if (len >= sizeof(obj)) len = sizeof(obj) - 1;
      memcpy(obj, p, len);
      obj[len] = 0;
      if (!json_extract_string(obj, "friendId", id, sizeof(id)) &&
          !json_extract_string(obj, "id", id, sizeof(id)) &&
          !json_extract_string(obj, "playerId", id, sizeof(id))) {
        json_extract_string(obj, "name", id, sizeof(id));
      }
      if (id[0] && n < maxitems) {
        snprintf(items[n], FRIEND_LEN, "%.*s", FRIEND_LEN - 1, id);
        n++;
      }
      p = end;
    } else {
      const char *np = json_skip_value(p);
      if (!np || np == p) break;
      p = np;
    }
    p = skip_ws(p);
    if (*p == ',') {
      p = skip_ws(p + 1);
    } else if (*p != ']') {
      while (*p && *p != ',' && *p != ']') p++;
      if (*p == ',') p = skip_ws(p + 1);
    }
  }
  return n;
}

static void json_escape(const char *s, char *out, int outsz) {
  int o = 0;
  if (outsz <= 0) return;
  for (; *s && o < outsz - 1; s++) {
    unsigned char c = (unsigned char)*s;
    if (c == '"' || c == '\\') {
      if (o < outsz - 2) {
        out[o++] = '\\';
        out[o++] = (char)c;
      } else break;
    } else if (c >= 0x20) {
      out[o++] = (char)c;
    }
  }
  out[o] = 0;
}

/* ---- WinHTTP ----------------------------------------------------------- */
static int http_request(const char *method, const char *base, const char *path,
                        const char *body, char *out, int outsz, int *status) {
  if (out && outsz > 0) out[0] = 0;
  if (status) *status = 0;
  wchar_t wbase[768];
  wchar_t wmethod[16], wtail[1024], wpath[2048];
  if (!to_wide(base, wbase, 768)) return 0;
  if (!to_wide(method, wmethod, 16)) return 0;
  if (!to_wide(path, wtail, 1024)) return 0;

  const wchar_t *p = wbase;
  int https = 0;
  if (!_wcsnicmp(p, L"http://", 7)) p += 7;
  else if (!_wcsnicmp(p, L"https://", 8)) { https = 1; p += 8; }
  else return 0;

  wchar_t host[256];
  int hi = 0, port = 0;
  while (*p && *p != L':' && *p != L'/' && hi < 255) host[hi++] = *p++;
  host[hi] = 0;
  if (!hi) return 0;
  if (*p == L':') {
    p++;
    while (*p >= L'0' && *p <= L'9') {
      port = port * 10 + (int)(*p - L'0');
      p++;
      if (port > 65535) return 0;
    }
  }
  if (port <= 0) port = https ? 443 : 80;

  if (*p == L'/') _snwprintf(wpath, 2048, L"%s%s", p, wtail);
  else wcscpy(wpath, wtail);
  wpath[2047] = 0;

  HINTERNET hSession = WinHttpOpen(L"RaymanLegendsManager/1.0",
                                   WINHTTP_ACCESS_TYPE_NO_PROXY,
                                   WINHTTP_NO_PROXY_NAME, WINHTTP_NO_PROXY_BYPASS, 0);
  if (!hSession) return 0;
  WinHttpSetTimeouts(hSession, 3000, 3000, 5000, 5000);
  HINTERNET hConnect = WinHttpConnect(hSession, host, (INTERNET_PORT)port, 0);
  HINTERNET hReq = hConnect ? WinHttpOpenRequest(
      hConnect, wmethod, wpath, NULL, WINHTTP_NO_REFERER,
      WINHTTP_DEFAULT_ACCEPT_TYPES, https ? WINHTTP_FLAG_SECURE : 0) : NULL;
  int ok = 0;
  if (hReq) {
    const wchar_t *hdr = L"Content-Type: application/json\r\nAccept: application/json\r\n";
    DWORD bodyLen = body ? (DWORD)strlen(body) : 0;
    if (WinHttpSendRequest(hReq, hdr, (DWORD)-1L,
                           body ? (LPVOID)body : WINHTTP_NO_REQUEST_DATA,
                           bodyLen, bodyLen, 0) &&
        WinHttpReceiveResponse(hReq, NULL)) {
      DWORD code = 0, codeLen = sizeof(code);
      if (WinHttpQueryHeaders(hReq, WINHTTP_QUERY_STATUS_CODE | WINHTTP_QUERY_FLAG_NUMBER,
                              WINHTTP_HEADER_NAME_BY_INDEX, &code, &codeLen,
                              WINHTTP_NO_HEADER_INDEX)) {
        if (status) *status = (int)code;
      }
      DWORD total = 0;
      char tmp[4096];
      for (;;) {
        DWORD got = 0;
        if (!WinHttpReadData(hReq, tmp, sizeof(tmp), &got) || got == 0) break;
        if (out && outsz > 0 && total < (DWORD)(outsz - 1)) {
          DWORD copy = (DWORD)(outsz - 1) - total;
          if (copy > got) copy = got;
          memcpy(out + total, tmp, copy);
          total += copy;
        }
      }
      if (out && outsz > 0) out[total] = 0;
      ok = 1;
    }
    WinHttpCloseHandle(hReq);
  }
  if (hConnect) WinHttpCloseHandle(hConnect);
  WinHttpCloseHandle(hSession);
  return ok;
}

static void show_http_error(const char *what, int status, const char *resp) {
  char err[128] = "", msg[320];
  if (status) json_extract_string(resp, "error", err, sizeof(err));
  if (status) snprintf(msg, sizeof(msg), "%s failed (HTTP %d)%s%s", what, status,
                       err[0] ? ": " : "", err);
  else snprintf(msg, sizeof(msg), "%s failed: cannot reach server", what);
  set_status(msg);
}

/* ---- server operations ------------------------------------------------- */
static void get_server_url(char *out, int outsz) {
  if (outsz <= 0) return;
  get_utf8(g_editServer, out, outsz);
  trim(out);
  size_t n = strlen(out);
  while (n > 0 && out[n - 1] == '/') out[--n] = 0;
  if (!out[0]) snprintf(out, (size_t)outsz, "%s", DEFAULT_SERVER);
}

static void set_friends(char items[][FRIEND_LEN], int n) {
  if (n < 0) n = 0;
  if (n > MAX_FRIENDS) n = MAX_FRIENDS;
  g_friend_count = n;
  for (int i = 0; i < n; i++) snprintf(g_friends[i], FRIEND_LEN, "%s", items[i]);
  SendMessageW(g_listFriends, LB_RESETCONTENT, 0, 0);
  for (int i = 0; i < n; i++) {
    wchar_t w[FRIEND_LEN * 2];
    if (to_wide(g_friends[i], w, FRIEND_LEN * 2))
      SendMessageW(g_listFriends, LB_ADDSTRING, 0, (LPARAM)w);
  }
}

static void set_requests(char items[][FRIEND_LEN], int n) {
  if (n < 0) n = 0;
  if (n > MAX_FRIENDS) n = MAX_FRIENDS;
  g_request_count = n;
  for (int i = 0; i < n; i++) snprintf(g_requests[i], FRIEND_LEN, "%s", items[i]);
  SendMessageW(g_listRequests, LB_RESETCONTENT, 0, 0);
  for (int i = 0; i < n; i++) {
    wchar_t w[FRIEND_LEN * 2];
    if (to_wide(g_requests[i], w, FRIEND_LEN * 2))
      SendMessageW(g_listRequests, LB_ADDSTRING, 0, (LPARAM)w);
  }
}

static int try_apply_friends_json(const char *json) {
  char items[MAX_FRIENDS][FRIEND_LEN];
  int n = json_extract_string_array(json, "friends", items, MAX_FRIENDS);
  if (n < 0) return 0;
  set_friends(items, n);
  return 1;
}

static int try_apply_requests_json(const char *json) {
  char items[MAX_FRIENDS][FRIEND_LEN];
  int n = json_extract_string_array(json, "requests", items, MAX_FRIENDS);
  if (n < 0) return 0;
  set_requests(items, n);
  return 1;
}

static int apply_profile_json(const char *json, int updateName, int updateCountry,
                              int updateFriends) {
  int got = 0;
  if (updateName) {
    char nm[256];
    if (json_extract_string(json, "name", nm, sizeof(nm))) {
      set_utf8(g_editName, nm);
      got = 1;
    }
  }
  if (updateCountry) {
    char cc[16];
    if (json_extract_string(json, "country", cc, sizeof(cc))) {
      char up[4] = "";
      for (int i = 0; i < 2 && cc[i]; i++) up[i] = (char)toupper((unsigned char)cc[i]);
      set_utf8(g_editCountry, up);
      got = 1;
    }
  }
  if (updateFriends) {
    if (try_apply_friends_json(json)) got = 1;
    if (try_apply_requests_json(json)) got = 1;
  }
  return got;
}

static void refresh_friends(const char *base) {
  char path[256], resp[8192];
  int st = 0;
  snprintf(path, sizeof(path), "/api/profile?playerId=%s", g_player_id);
  if (http_request("GET", base, path, NULL, resp, sizeof(resp), &st) &&
      st >= 200 && st < 300) {
    try_apply_friends_json(resp);
    try_apply_requests_json(resp);
  }
}

static void do_reload(void) {
  init_datadir();
  char base[512], path[256], name[256];
  int st = 0;
  get_server_url(base, sizeof(base));
  if (!valid_server_url(base)) {
    set_status("Server URL must start with http:// or https://");
    return;
  }

  char namepath[sizeof(g_dir) + 64];
  snprintf(namepath, sizeof(namepath), "%s\\name.txt", g_dir);
  int haveLocalName = read_text_file(namepath, name, sizeof(name)) > 0;
  if (haveLocalName) {
    sanitize_local_name(name);
    if (!name[0]) haveLocalName = 0;
  }
  if (haveLocalName) set_utf8(g_editName, name);

  set_status("Loading profile...");
  snprintf(path, sizeof(path), "/api/profile?playerId=%s", g_player_id);
  char resp[8192];
  if (!http_request("GET", base, path, NULL, resp, sizeof(resp), &st)) {
    set_status("Server unreachable; local identity and name loaded.");
    return;
  }
  if (st < 200 || st >= 300) {
    show_http_error("Profile load", st, resp);
    return;
  }
  apply_profile_json(resp, !haveLocalName, 1, 1);
  char msg[160];
  snprintf(msg, sizeof(msg), "Profile loaded (%d friend%s, %d request%s).", g_friend_count,
           g_friend_count == 1 ? "" : "s", g_request_count, g_request_count == 1 ? "" : "s");
  set_status(msg);
}

static int valid_name(const char *s) {
  size_t n = strlen(s);
  if (n < 1 || n > 40) return 0;
  for (size_t i = 0; i < n; i++) {
    unsigned char c = (unsigned char)s[i];
    if (c < 0x20 || c > 0x7e) return 0;
  }
  return 1;
}

static int valid_country(const char *s) {
  return strlen(s) == 2 && isalpha((unsigned char)s[0]) && isalpha((unsigned char)s[1]);
}

static int valid_friend_id(const char *s) {
  size_t n = strlen(s);
  if (n < 1 || n > 64) return 0;
  for (size_t i = 0; i < n; i++) {
    unsigned char c = (unsigned char)s[i];
    if (c < 0x21 || c > 0x7e) return 0;
  }
  return 1;
}

static void do_save(void) {
  init_datadir();
  char base[512], name[256], country[16], cpath[sizeof(g_dir) + 64];
  get_server_url(base, sizeof(base));
  if (!valid_server_url(base)) {
    set_status("Server URL must start with http:// or https://");
    return;
  }
  get_utf8(g_editName, name, sizeof(name));
  trim(name);
  get_utf8(g_editCountry, country, sizeof(country));
  trim(country);
  for (int i = 0; country[i]; i++) country[i] = (char)toupper((unsigned char)country[i]);
  if (!valid_name(name)) {
    set_status("Username must be 1-40 printable ASCII characters.");
    return;
  }
  if (!valid_country(country)) {
    set_status("Country must be 2 letters (e.g. US, FR).");
    return;
  }
  set_utf8(g_editName, name);
  set_utf8(g_editCountry, country);

  snprintf(cpath, sizeof(cpath), "%s\\name.txt", g_dir);
  if (!write_text_file(cpath, name)) {
    set_status("Could not write name.txt.");
    return;
  }

  char esc[256], body[512], resp[4096];
  int st = 0;
  json_escape(name, esc, sizeof(esc));
  snprintf(body, sizeof(body),
           "{\"playerId\":\"%s\",\"fresh\":false,\"name\":\"%s\",\"country\":\"%s\"}",
           g_player_id, esc, country);
  set_status("Saving...");
  if (!http_request("POST", base, "/api/claim", body, resp, sizeof(resp), &st) ||
      st < 200 || st >= 300) {
    show_http_error("Save & Sync", st, resp);
    return;
  }
  set_status("Saved name.txt and synced profile.");
}

static void do_friend_action(const char *action) {
  init_datadir();
  char base[512], fid[128];
  get_server_url(base, sizeof(base));
  if (!valid_server_url(base)) {
    set_status("Server URL must start with http:// or https://");
    return;
  }
  if (!strcmp(action, "remove")) {
    int sel = (int)SendMessageW(g_listFriends, LB_GETCURSEL, 0, 0);
    if (sel == LB_ERR) {
      set_status("Select a friend to remove.");
      return;
    }
    wchar_t w[FRIEND_LEN * 2];
    SendMessageW(g_listFriends, LB_GETTEXT, (WPARAM)sel, (LPARAM)w);
    fid[0] = 0;
    WideCharToMultiByte(CP_UTF8, 0, w, -1, fid, sizeof(fid), NULL, NULL);
    fid[sizeof(fid) - 1] = 0;
  } else if (!strcmp(action, "accept") || !strcmp(action, "reject")) {
    int sel = (int)SendMessageW(g_listRequests, LB_GETCURSEL, 0, 0);
    if (sel == LB_ERR) {
      set_status("Select a pending request first.");
      return;
    }
    wchar_t w[FRIEND_LEN * 2];
    SendMessageW(g_listRequests, LB_GETTEXT, (WPARAM)sel, (LPARAM)w);
    fid[0] = 0;
    WideCharToMultiByte(CP_UTF8, 0, w, -1, fid, sizeof(fid), NULL, NULL);
    fid[sizeof(fid) - 1] = 0;
  } else {
    get_utf8(g_editFriend, fid, sizeof(fid));
    trim(fid);
    if (!valid_friend_id(fid)) {
      set_status("Friend must be a player name or ID (1-64 printable characters).");
      return;
    }
  }

  char esc[256], body[1024], resp[8192];
  int st = 0;
  json_escape(fid, esc, sizeof(esc));
  snprintf(body, sizeof(body),
           "{\"playerId\":\"%s\",\"action\":\"%s\",\"friendId\":\"%s\",\"friendName\":\"%s\"}",
           g_player_id, !strcmp(action, "add") ? "request" : action, esc, esc);
  set_status("Updating friend list...");
  if (!http_request("POST", base, "/api/friends", body, resp, sizeof(resp), &st) ||
      st < 200 || st >= 300) {
    show_http_error(!strcmp(action, "add") ? "Add friend" : !strcmp(action, "remove") ? "Remove friend" : "Friend request", st, resp);
    return;
  }
  if (!try_apply_friends_json(resp) || !try_apply_requests_json(resp)) refresh_friends(base);
  if (!strcmp(action, "add")) {
    set_utf8(g_editFriend, "");
    set_status("Friend request sent; they can accept or reject it.");
  } else if (!strcmp(action, "accept")) {
    set_status("Friend request accepted.");
  } else if (!strcmp(action, "reject")) {
    set_status("Friend request rejected.");
  } else {
    set_status("Friend removed.");
  }
}

/* ---- UI ---------------------------------------------------------------- */
static HWND mk(HWND parent, const wchar_t *cls, const wchar_t *text, DWORD style,
               int x, int y, int w, int h, int id) {
  HWND c = CreateWindowExW(0, cls, text, style | WS_CHILD | WS_VISIBLE,
                           x, y, w, h, parent, (HMENU)(INT_PTR)id, g_inst, NULL);
  if (c) SendMessageW(c, WM_SETFONT, (WPARAM)GetStockObject(DEFAULT_GUI_FONT), TRUE);
  return c;
}

static void create_controls(HWND hwnd) {
  mk(hwnd, L"STATIC", L"Username:", SS_LEFT, 15, 16, 85, 20, 0);
  g_editName = mk(hwnd, L"EDIT", L"", WS_BORDER | ES_AUTOHSCROLL, 105, 12, 220, 24, IDC_NAME);
  SendMessageW(g_editName, EM_SETLIMITTEXT, 40, 0);

  mk(hwnd, L"STATIC", L"Player ID:", SS_LEFT, 345, 16, 65, 20, 0);
  g_editPlayer = mk(hwnd, L"EDIT", L"", WS_BORDER | ES_AUTOHSCROLL | ES_READONLY,
                    415, 12, 150, 24, IDC_PLAYER);

  mk(hwnd, L"STATIC", L"Country:", SS_LEFT, 15, 48, 85, 20, 0);
  g_editCountry = mk(hwnd, L"EDIT", L"", WS_BORDER | ES_AUTOHSCROLL | ES_CENTER,
                     105, 44, 60, 24, IDC_COUNTRY);
  SendMessageW(g_editCountry, EM_SETLIMITTEXT, 2, 0);

  mk(hwnd, L"STATIC", L"Server URL:", SS_LEFT, 15, 80, 85, 20, 0);
  g_editServer = mk(hwnd, L"EDIT", L"", WS_BORDER | ES_AUTOHSCROLL, 105, 76, 460, 24, IDC_SERVER);
  SendMessageW(g_editServer, EM_SETLIMITTEXT, 500, 0);

  mk(hwnd, L"STATIC", L"Friends:", SS_LEFT, 15, 112, 120, 20, 0);
  g_listFriends = mk(hwnd, L"LISTBOX", L"", LBS_NOTIFY | WS_VSCROLL | WS_BORDER,
                     15, 134, 550, 110, IDC_FRIENDS);

  mk(hwnd, L"STATIC", L"Pending requests:", SS_LEFT, 15, 252, 160, 20, 0);
  g_listRequests = mk(hwnd, L"LISTBOX", L"", LBS_NOTIFY | WS_VSCROLL | WS_BORDER,
                      15, 274, 550, 90, IDC_REQUESTS);
  mk(hwnd, L"BUTTON", L"Accept", BS_PUSHBUTTON, 15, 368, 90, 26, IDC_ACCEPT);
  mk(hwnd, L"BUTTON", L"Reject", BS_PUSHBUTTON, 115, 368, 90, 26, IDC_REJECT);

  mk(hwnd, L"STATIC", L"Add player:", SS_LEFT, 15, 410, 85, 20, 0);
  g_editFriend = mk(hwnd, L"EDIT", L"", WS_BORDER | ES_AUTOHSCROLL, 105, 406, 250, 24, IDC_FRIEND);
  SendMessageW(g_editFriend, EM_SETLIMITTEXT, 64, 0);
  mk(hwnd, L"BUTTON", L"Request", BS_PUSHBUTTON, 365, 404, 90, 26, IDC_ADD);
  mk(hwnd, L"BUTTON", L"Remove", BS_PUSHBUTTON, 465, 404, 100, 26, IDC_REMOVE);

  mk(hwnd, L"BUTTON", L"Save && Sync", BS_PUSHBUTTON, 15, 444, 130, 30, IDC_SAVE);
  mk(hwnd, L"BUTTON", L"Reload", BS_PUSHBUTTON, 155, 444, 90, 30, IDC_RELOAD);

  g_status = mk(hwnd, L"STATIC", L"Starting...", SS_LEFT, 15, 486, 550, 48, IDC_STATUS);
}

static void uppercase_country(void) {
  char c[16];
  get_utf8(g_editCountry, c, sizeof(c));
  int changed = 0;
  for (int i = 0; c[i]; i++) {
    char u = (char)toupper((unsigned char)c[i]);
    if (u != c[i]) { c[i] = u; changed = 1; }
  }
  if (changed) {
    set_utf8(g_editCountry, c);
    SendMessageW(g_editCountry, EM_SETSEL, 0, -1);
  }
}

static LRESULT CALLBACK WndProc(HWND hwnd, UINT msg, WPARAM wp, LPARAM lp) {
  switch (msg) {
    case WM_CREATE: {
      create_controls(hwnd);
      init_identity();
      set_utf8(g_editPlayer, g_player_id);
      set_utf8(g_editServer, DEFAULT_SERVER);
      char path[sizeof(g_dir) + 64], name[256];
      snprintf(path, sizeof(path), "%s\\name.txt", g_dir);
      if (read_text_file(path, name, sizeof(name)) > 0) {
        sanitize_local_name(name);
        if (name[0]) set_utf8(g_editName, name);
      }
      PostMessageW(hwnd, WM_RELOAD, 0, 0);
      return 0;
    }
    case WM_RELOAD:
      do_reload();
      return 0;
    case WM_COMMAND:
      switch (LOWORD(wp)) {
        case IDC_SAVE:
          if (HIWORD(wp) == BN_CLICKED) do_save();
          break;
        case IDC_RELOAD:
          if (HIWORD(wp) == BN_CLICKED) do_reload();
          break;
        case IDC_ADD:
          if (HIWORD(wp) == BN_CLICKED) do_friend_action("add");
          break;
        case IDC_REMOVE:
          if (HIWORD(wp) == BN_CLICKED) do_friend_action("remove");
          break;
        case IDC_ACCEPT:
          if (HIWORD(wp) == BN_CLICKED) do_friend_action("accept");
          break;
        case IDC_REJECT:
          if (HIWORD(wp) == BN_CLICKED) do_friend_action("reject");
          break;
        case IDC_COUNTRY:
          if (HIWORD(wp) == EN_CHANGE) uppercase_country();
          break;
      }
      return 0;
    case WM_DESTROY:
      PostQuitMessage(0);
      return 0;
  }
  return DefWindowProcW(hwnd, msg, wp, lp);
}

int WINAPI WinMain(HINSTANCE hInst, HINSTANCE hPrev, LPSTR cmd, int show) {
  (void)hPrev;
  (void)cmd;
  g_inst = hInst;
  WNDCLASSW wc;
  memset(&wc, 0, sizeof(wc));
  wc.lpfnWndProc = WndProc;
  wc.hInstance = hInst;
  wc.hCursor = LoadCursorW(NULL, MAKEINTRESOURCEW(32512));
  wc.hbrBackground = (HBRUSH)(COLOR_BTNFACE + 1);
  wc.lpszClassName = L"RaymanLegendsManagerWnd";
  if (!RegisterClassW(&wc)) return 1;

  DWORD style = WS_OVERLAPPED | WS_CAPTION | WS_SYSMENU | WS_MINIMIZEBOX;
  RECT rc = {0, 0, 580, 545};
  AdjustWindowRectEx(&rc, style, FALSE, 0);
  HWND hwnd = CreateWindowExW(0, wc.lpszClassName,
                              L"Rayman Legends Online Manager", style,
                              CW_USEDEFAULT, CW_USEDEFAULT,
                              rc.right - rc.left, rc.bottom - rc.top,
                              NULL, NULL, hInst, NULL);
  if (!hwnd) return 1;
  ShowWindow(hwnd, show);
  UpdateWindow(hwnd);
  MSG m;
  while (GetMessageW(&m, NULL, 0, 0) > 0) {
    TranslateMessage(&m);
    DispatchMessageW(&m);
  }
  return (int)m.wParam;
}
