/* uplay_r1_loader.dll stand-in + local network redirect for legitimate
 * Rayman Legends Windows copies talking to the private Rust online server.
 *
 * Drop this DLL next to Rayman Legends.exe (back up the original first).
 * It answers the 15 Uplay loader imports locally and redirects Ubisoft HTTP
 * host names (onlineconfigservice.ubi.com, *.ubi.com, *.ubisoft.com) to the
 * server from server.txt next to the exe (host or host:http_port, default
 * 127.0.0.1:80), and writes OnlineConfigHost.txt next to the exe.
 * Run rayman-online-server on the configured HTTP port and UDP 21030.
 *
 * Build (32-bit): make -C tools/windows-online
 */
#define _WIN32_WINNT 0x0601
#include <winsock2.h>
#include <ws2tcpip.h>
#include <windows.h>
#include <winhttp.h>
#include <iphlpapi.h>
#include <bcrypt.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <stddef.h>

#define RET __declspec(dllexport) int __cdecl

static const char *g_name = "Player";
static char g_file_name[64];
static char g_dir[MAX_PATH];
static char g_log_path[MAX_PATH];
static char g_data_dir[MAX_PATH];
static char g_token_hex[33];
static unsigned char g_mac[6];
static int g_hooks_installed = 0;
static char g_server_host[256] = "127.0.0.1";
static wchar_t g_server_host_w[256] = L"127.0.0.1";
static char g_public_host[256];
static wchar_t g_public_host_w[256];
static unsigned short g_http_port = 80;
static unsigned long g_server_ip = 0;

/* ---- tiny file helpers ------------------------------------------------- */
static void init_paths(void) {
  if (g_dir[0]) return;
  wchar_t wpath[MAX_PATH];
  DWORD n = GetModuleFileNameW(NULL, wpath, MAX_PATH);
  if (!n) { g_dir[0] = 0; return; }
  wchar_t *slash = wcsrchr(wpath, L'\\');
  if (slash) *slash = 0;
  WideCharToMultiByte(CP_ACP, 0, wpath, -1, g_dir, MAX_PATH, NULL, NULL);
  snprintf(g_log_path, sizeof(g_log_path), "%s\\rayman_online_client.log", g_dir);
}
static const char *app_data_dir(void) {
  if (g_data_dir[0]) return g_data_dir;
  init_paths();
  const char *lad = getenv("LOCALAPPDATA");
  if (lad && lad[0]) snprintf(g_data_dir, sizeof(g_data_dir), "%s\\RaymanLegendsOnline", lad);
  else snprintf(g_data_dir, sizeof(g_data_dir), "%s", g_dir);
  CreateDirectoryA(g_data_dir, NULL);
  return g_data_dir;
}
static int read_text_file(const char *path, char *buf, int size) {
  HANDLE h = CreateFileA(path, GENERIC_READ, FILE_SHARE_READ | FILE_SHARE_WRITE,
    NULL, OPEN_EXISTING, FILE_ATTRIBUTE_NORMAL, NULL);
  if (h == INVALID_HANDLE_VALUE) return 0;
  DWORD n = 0;
  int ok = ReadFile(h, buf, size - 1, &n, NULL) ? (int)n : 0;
  CloseHandle(h);
  if (ok < 0) ok = 0;
  while (ok > 0 && (buf[ok - 1] == '\r' || buf[ok - 1] == '\n' || buf[ok - 1] == ' ' || buf[ok - 1] == '\t')) ok--;
  buf[ok] = 0;
  return ok;
}
static void write_text_file(const char *path, const char *contents) {
  HANDLE h = CreateFileA(path, GENERIC_WRITE, FILE_SHARE_READ | FILE_SHARE_WRITE,
    NULL, CREATE_ALWAYS, FILE_ATTRIBUTE_NORMAL, NULL);
  if (h != INVALID_HANDLE_VALUE) {
    DWORD w = 0;
    WriteFile(h, contents, (DWORD)strlen(contents), &w, NULL);
    CloseHandle(h);
  }
}
static int init_identity(void) {
  if (g_mac[0]) return 1;
  init_paths();
  const char *dir = app_data_dir();
  char path[MAX_PATH], token[128];
  snprintf(path, sizeof(path), "%s\\player_token.txt", dir);
  int n = read_text_file(path, token, sizeof(token));
  int valid = n >= 16;
  for (int i = 0; valid && i < n; i++) {
    char c = token[i];
    if (!((c >= '0' && c <= '9') || (c >= 'a' && c <= 'f') || (c >= 'A' && c <= 'F'))) valid = 0;
  }
  if (!valid) {
    unsigned char rnd[16];
    if (BCryptGenRandom(NULL, rnd, sizeof(rnd), BCRYPT_USE_SYSTEM_PREFERRED_RNG) != 0) {
      for (int i = 0; i < 16; i++) rnd[i] = (unsigned char)(rand() ^ (GetTickCount() >> (i & 7)));
    }
    static const char hex[] = "0123456789abcdef";
    for (int i = 0; i < 16; i++) {
      token[i * 2] = hex[rnd[i] >> 4];
      token[i * 2 + 1] = hex[rnd[i] & 15];
    }
    token[32] = 0;
    write_text_file(path, token);
    n = 32;
  }
  for (int i = 0; i < 32; i++) g_token_hex[i] = (char)tolower((unsigned char)(i < n ? token[i] : '0'));
  g_token_hex[32] = 0;
  unsigned long h1 = 2166136261u, h2 = 0x9e3779b9u;
  for (int i = 0; i < n; i++) {
    h1 = (h1 ^ (unsigned char)token[i]) * 16777619u;
    h2 = (h2 ^ (unsigned char)token[i]) * 2246822519u;
  }
  g_mac[0] = (unsigned char)((h1 >> 0) & 0xfc);
  if (!g_mac[0]) g_mac[0] = 0x10;
  g_mac[1] = (unsigned char)((h1 >> 8) & 255);
  g_mac[2] = (unsigned char)((h1 >> 16) & 255);
  g_mac[3] = (unsigned char)((h2 >> 0) & 255);
  g_mac[4] = (unsigned char)((h2 >> 8) & 255);
  g_mac[5] = (unsigned char)((h2 >> 16) & 255);
  return 1;
}
static void log_line(const char *msg) {
  init_paths();
  if (!g_log_path[0]) return;
  FILE *f = fopen(g_log_path, "a");
  if (!f) return;
  fprintf(f, "%s\n", msg);
  fclose(f);
}
static void write_game_file(const char *name, const char *contents) {
  init_paths();
  if (!g_dir[0]) return;
  char path[MAX_PATH];
  snprintf(path, sizeof(path), "%s\\%s", g_dir, name);
  HANDLE h = CreateFileA(path, GENERIC_WRITE, FILE_SHARE_READ | FILE_SHARE_WRITE,
    NULL, CREATE_ALWAYS, FILE_ATTRIBUTE_NORMAL, NULL);
  if (h != INVALID_HANDLE_VALUE) {
    DWORD w = 0;
    WriteFile(h, contents, (DWORD)strlen(contents), &w, NULL);
    CloseHandle(h);
  }
}

static void load_server_config(void) {
  init_paths();
  char path[MAX_PATH], raw[256];
  raw[0] = 0;
  snprintf(path, sizeof(path), "%s\\server.txt", g_dir);
  int n = read_text_file(path, raw, sizeof(raw));
  if (n <= 0) {
    snprintf(path, sizeof(path), "%s\\server.txt", app_data_dir());
    n = read_text_file(path, raw, sizeof(raw));
  }
  if (n > 0) {
    char *s = raw;
    while (*s == ' ' || *s == '\t') s++;
    if (!_strnicmp(s, "http://", 7)) s += 7;
    else if (!_strnicmp(s, "https://", 8)) s += 8;
    char *end = s + strlen(s);
    while (end > s && (end[-1] == '/' || end[-1] == ' ' || end[-1] == '\t')) *--end = 0;
    char *colon = strrchr(s, ':');
    if (colon && colon != s && strchr(s, ':') == colon) {
      char *pe = colon + 1;
      int port = 0, ok = 1;
      for (; *pe; pe++) {
        if (*pe < '0' || *pe > '9') { ok = 0; break; }
        port = port * 10 + (*pe - '0');
        if (port > 65535) { ok = 0; break; }
      }
      if (ok && port > 0) {
        g_http_port = (unsigned short)port;
        *colon = 0;
      }
    }
    int i = 0;
    while (s[i] && i < 255 && s[i] > 0x20 && s[i] != '/' && s[i] != '\\') {
      g_server_host[i] = s[i];
      i++;
    }
    g_server_host[i] = 0;
    if (!g_server_host[0]) {
      snprintf(g_server_host, sizeof(g_server_host), "127.0.0.1");
      g_http_port = 80;
    }
  }
  MultiByteToWideChar(CP_ACP, 0, g_server_host, -1, g_server_host_w, 256);
  g_server_ip = 0;
  char msg[320];
  snprintf(msg, sizeof(msg), "server config %s:%u", g_server_host, (unsigned)g_http_port);
  log_line(msg);
}

static void load_public_host(void) {
  init_paths();
  char path[MAX_PATH], raw[256];
  raw[0] = 0;
  snprintf(path, sizeof(path), "%s\\public_host.txt", g_dir);
  int n = read_text_file(path, raw, sizeof(raw));
  if (n <= 0) {
    snprintf(path, sizeof(path), "%s\\public_host.txt", app_data_dir());
    n = read_text_file(path, raw, sizeof(raw));
  }
  if (n <= 0) return;
  int i = 0;
  while (raw[i] == ' ' || raw[i] == '\t') i++;
  int j = 0;
  while (raw[i] && j < 255 && raw[i] > 0x20 && raw[i] != '/' && raw[i] != '\\') {
    g_public_host[j++] = raw[i++];
  }
  g_public_host[j] = 0;
  if (!g_public_host[0]) return;
  MultiByteToWideChar(CP_ACP, 0, g_public_host, -1, g_public_host_w, 256);
  char msg[320];
  snprintf(msg, sizeof(msg), "public host redirect %s", g_public_host);
  log_line(msg);
}

static const char *configured_name(void) {
  init_paths();
  char path[MAX_PATH], buf[64];
  snprintf(path, sizeof(path), "%s\\name.txt", app_data_dir());
  int n = read_text_file(path, buf, sizeof(buf));
  if (n > 0) {
    int i = 0;
    while (i < n && i < 63 && buf[i] >= 0x20 && buf[i] != 0x7f) { g_file_name[i] = buf[i]; i++; }
    g_file_name[i] = 0;
    return i ? g_file_name : NULL;
  }
  snprintf(path, sizeof(path), "%s\\uplay_stub_name.txt", g_dir);
  n = read_text_file(path, buf, sizeof(buf));
  if (n <= 0) return NULL;
  int i = 0;
  while (i < n && i < 63 && buf[i] >= 0x20 && buf[i] != 0x7f) { g_file_name[i] = buf[i]; i++; }
  g_file_name[i] = 0;
  return i ? g_file_name : NULL;
}

/* ---- Uplay loader exports ---------------------------------------------- */
static int can_write(const void *p, unsigned n) {
  MEMORY_BASIC_INFORMATION mbi;
  UINT_PTR a = (UINT_PTR)p, e = a + n;
  if (!p || e < a) return 0;
  while (a < e) {
    if (!VirtualQuery((LPCVOID)a, &mbi, sizeof mbi)) return 0;
    if (mbi.State != MEM_COMMIT) return 0;
    if (!(mbi.Protect & (PAGE_READWRITE | PAGE_WRITECOPY | PAGE_EXECUTE_READWRITE | PAGE_EXECUTE_WRITECOPY)))
      return 0;
    a = (UINT_PTR)mbi.BaseAddress + mbi.RegionSize;
  }
  return 1;
}
static void put_u32(void *p, unsigned v) { if (can_write(p, 4)) *(unsigned *)p = v; }

RET UPLAY_Startup(unsigned version, unsigned product, const char *name) {
  (void)version; (void)product;
  if (name && name[0]) g_name = name;
  return 0;
}
RET UPLAY_Update(void)  { return 0; }
RET UPLAY_Quit(void)    { return 0; }
RET UPLAY_Release(void) { return 0; }
RET UPLAY_USER_IsConnected(void) { return 1; }
RET UPLAY_USER_GetUsername(char *buf) {
  const char *name = configured_name();
  if (!name) name = g_name;
  init_identity();
  // The game forwards this as OLS SaveLocale playerName. The server strips
  // "#<8 hex>" into an opaque identity, so same-name players stay distinct.
  char wire[64];
  snprintf(wire, sizeof(wire), "%.54s#%.8s", name, g_token_hex);
  if (can_write(buf, 64)) { int i = 0; while (wire[i] && i < 63) { buf[i] = wire[i]; i++; } buf[i] = 0; }
  return 0;
}
RET UPLAY_USER_GetPassword(char *buf) {
  // OLS SSO login needs a non-empty password; the server accepts any value.
  if (can_write(buf, 64)) {
    const char *pw = "rayman1";
    int i = 0;
    while (pw[i] && i < 63) { buf[i] = pw[i]; i++; }
    buf[i] = 0;
  }
  return 0;
}
RET UPLAY_GetNextEvent(void *ev) {
  if (can_write(ev, 8)) { unsigned char *p = ev; for (int i = 0; i < 8; i++) p[i] = 0; }
  return 0;
}
RET UPLAY_HasOverlappedOperationCompleted(unsigned op) { (void)op; return 1; }
RET UPLAY_GetOverlappedOperationResult(unsigned op, unsigned *result) {
  (void)op; put_u32(result, 0); return 0;
}
RET UPLAY_ACH_EarnAchievement(unsigned id, void *data) { (void)id; (void)data; return 0; }
RET UPLAY_ACH_GetAchievements(unsigned *count, void *a, void *b, void *c) {
  (void)a; (void)b; (void)c; put_u32(count, 0); return 0;
}
RET UPLAY_FRIENDS_Init(void *a) { (void)a; return 0; }

static int uplay_http_call(int post, const char *name, char *out, int outsz) {
  init_identity();
  HINTERNET ses = WinHttpOpen(L"uplay-stub", WINHTTP_ACCESS_TYPE_NO_PROXY, WINHTTP_NO_PROXY_NAME, WINHTTP_NO_PROXY_BYPASS, 0);
  if (!ses) return -1;
  HINTERNET con = WinHttpConnect(ses, g_server_host_w, (INTERNET_PORT)g_http_port, 0);
  if (!con) { WinHttpCloseHandle(ses); return -1; }
  HINTERNET req = WinHttpOpenRequest(con, post ? L"POST" : L"GET", L"/api/uplay/friends", NULL,
    WINHTTP_NO_REFERER, WINHTTP_DEFAULT_ACCEPT_TYPES, 0);
  if (!req) { WinHttpCloseHandle(con); WinHttpCloseHandle(ses); return -1; }
  char hdr[64];
  snprintf(hdr, sizeof(hdr), "X-Player-Token: %.8s", g_token_hex);
  wchar_t hdrw[64];
  MultiByteToWideChar(CP_ACP, 0, hdr, -1, hdrw, 64);
  WinHttpAddRequestHeaders(req, hdrw, (DWORD)-1, WINHTTP_ADDREQ_FLAG_ADD | WINHTTP_ADDREQ_FLAG_REPLACE);
  DWORD blen = (post && name) ? (DWORD)strlen(name) : 0;
  BOOL ok = WinHttpSendRequest(req, WINHTTP_NO_ADDITIONAL_HEADERS, 0,
    (LPVOID)(blen ? name : NULL), blen, blen, 0);
  if (ok) ok = WinHttpReceiveResponse(req, NULL);
  DWORD status = 0, slen = sizeof(status), pos = 0;
  if (ok) {
    WinHttpQueryHeaders(req, WINHTTP_QUERY_STATUS_CODE | WINHTTP_QUERY_FLAG_NUMBER,
      WINHTTP_HEADER_NAME_BY_INDEX, &status, &slen, WINHTTP_NO_HEADER_INDEX);
    while (pos + 1 < (DWORD)outsz) {
      DWORD got = 0;
      if (!WinHttpReadData(req, out + pos, (DWORD)(outsz - 1 - pos), &got) || !got) break;
      pos += got;
    }
  }
  if (out && outsz > 0) out[pos] = 0;
  WinHttpCloseHandle(req);
  WinHttpCloseHandle(con);
  WinHttpCloseHandle(ses);
  return ok && status == 200 ? (int)pos : -1;
}

#define MAX_UPLAY_FRIENDS 32
static char g_friend_names[MAX_UPLAY_FRIENDS][64];
struct UplayFriendEntry { const char *name; char pad[12]; };
static struct UplayFriendEntry g_friend_entries[MAX_UPLAY_FRIENDS];
static void *g_friend_entry_ptrs[MAX_UPLAY_FRIENDS];

RET UPLAY_FRIENDS_GetFriendList(unsigned max, void *out) {
  (void)max;
  static char body[4096];
  int count = 0;
  if (uplay_http_call(0, NULL, body, sizeof(body)) >= 0) {
    unsigned pos = 0, n = (unsigned)strlen(body);
    while (pos < n && count < MAX_UPLAY_FRIENDS) {
      while (pos < n && (body[pos] == '\r' || body[pos] == '\n')) pos++;
      if (pos >= n) break;
      int j = 0;
      while (pos < n && body[pos] != '\r' && body[pos] != '\n') {
        char c = body[pos++];
        if (c >= 0x20 && c != 0x7f && j < 63) g_friend_names[count][j++] = c;
      }
      g_friend_names[count][j] = 0;
      if (j > 0) {
        g_friend_entries[count].name = g_friend_names[count];
        g_friend_entry_ptrs[count] = &g_friend_entries[count];
        count++;
      }
    }
  }
  if (out && can_write(out, 8)) {
    *(unsigned *)out = (unsigned)count;
    *(void **)((char *)out + 4) = count ? (void *)g_friend_entry_ptrs : NULL;
  }
  return 1;
}

RET UPLAY_FRIENDS_RequestFriendship(const char *name, void *a) {
  (void)a;
  if (!name || !name[0]) return 1;
  char target[64], response[64];
  int i = 0;
  while (i < 63 && name[i]) { target[i] = name[i]; i++; }
  target[i] = 0;
  return uplay_http_call(1, target, response, sizeof(response)) < 0 ? 1 : 0;
}

static void create_marker(void) {
  HKEY k;
  if (RegCreateKeyExW(HKEY_LOCAL_MACHINE,
        L"Software\\Microsoft\\Windows\\CurrentVersion\\Uninstall\\uplay",
        0, NULL, 0, KEY_WRITE, NULL, &k, NULL) == ERROR_SUCCESS)
    RegCloseKey(k);
}

/* ---- network redirect --------------------------------------------------- */
static int is_ubi_host_a(const char *h) {
  if (!h) return 0;
  char low[256];
  int i = 0;
  for (; h[i] && i < 255; i++) low[i] = (char)tolower((unsigned char)h[i]);
  low[i] = 0;
  return strstr(low, "ubi.com") || strstr(low, "ubisoft.com");
}
static int is_ubi_host_w(const wchar_t *h) {
  if (!h) return 0;
  char buf[256];
  WideCharToMultiByte(CP_ACP, 0, h, -1, buf, sizeof(buf), NULL, NULL);
  return is_ubi_host_a(buf);
}

typedef int (WSAAPI *getaddrinfo_fn)(PCSTR, PCSTR, const ADDRINFOA *, PADDRINFOA *);
typedef int (WSAAPI *GetAddrInfoW_fn)(PCWSTR, PCWSTR, const ADDRINFOW *, PADDRINFOW *);
typedef int (WSAAPI *connect_fn)(SOCKET, const struct sockaddr *, int);
typedef int (WSAAPI *WSAConnect_fn)(SOCKET, const struct sockaddr *, int, LPWSABUF, LPWSABUF, LPQOS, LPQOS);
typedef int (WSAAPI *sendto_fn)(SOCKET, const char *, int, int, const struct sockaddr *, int);
typedef int (WSAAPI *WSASendTo_fn)(SOCKET, LPWSABUF, DWORD, LPDWORD, DWORD, const struct sockaddr *, int, LPWSAOVERLAPPED, LPWSAOVERLAPPED_COMPLETION_ROUTINE);
typedef HINTERNET (WINAPI *WinHttpConnect_fn)(HINTERNET, LPCWSTR, INTERNET_PORT, DWORD);

static getaddrinfo_fn real_getaddrinfo;
static GetAddrInfoW_fn real_GetAddrInfoW;
static connect_fn real_connect;
static WSAConnect_fn real_WSAConnect;
static sendto_fn real_sendto;
static WSASendTo_fn real_WSASendTo;
static WinHttpConnect_fn real_WinHttpConnect;

static int WSAAPI hook_getaddrinfo(PCSTR node, PCSTR service, const ADDRINFOA *hints, PADDRINFOA *res) {
  if (!real_getaddrinfo) real_getaddrinfo = (getaddrinfo_fn)GetProcAddress(GetModuleHandleA("ws2_32.dll"), "getaddrinfo");
  if (node && is_ubi_host_a(node)) {
    log_line("redirect getaddrinfo -> server.txt host");
    node = g_server_host;
  } else if (node && g_public_host[0] && _stricmp(node, g_public_host) == 0) {
    log_line("redirect public host -> server.txt host");
    node = g_server_host;
  }
  return real_getaddrinfo(node, service, hints, res);
}
typedef struct hostent *(WSAAPI *gethostbyname_fn)(const char *);
static gethostbyname_fn real_gethostbyname;
static struct hostent *WSAAPI hook_gethostbyname(const char *name) {
  if (!real_gethostbyname) real_gethostbyname = (gethostbyname_fn)GetProcAddress(GetModuleHandleA("ws2_32.dll"), "gethostbyname");
  if (name && is_ubi_host_a(name)) {
    log_line("redirect gethostbyname -> server.txt host");
    name = g_server_host;
  } else if (name && g_public_host[0] && _stricmp(name, g_public_host) == 0) {
    log_line("redirect public host gethostbyname -> server.txt host");
    name = g_server_host;
  }
  return real_gethostbyname(name);
}

static int WSAAPI hook_GetAddrInfoW(PCWSTR node, PCWSTR service, const ADDRINFOW *hints, PADDRINFOW *res) {
  if (!real_GetAddrInfoW) real_GetAddrInfoW = (GetAddrInfoW_fn)GetProcAddress(GetModuleHandleA("ws2_32.dll"), "GetAddrInfoW");
  if (node && is_ubi_host_w(node)) {
    log_line("redirect GetAddrInfoW -> server.txt host");
    node = g_server_host_w;
  } else if (node && g_public_host_w[0] && _wcsicmp(node, g_public_host_w) == 0) {
    log_line("redirect public host (W) -> server.txt host");
    node = g_server_host_w;
  }
  return real_GetAddrInfoW(node, service, hints, res);
}
static unsigned long server_ipv4(void) {
  if (g_server_ip) return g_server_ip;
  unsigned long direct = inet_addr(g_server_host);
  if (direct != INADDR_NONE) {
    g_server_ip = direct;
    return direct;
  }
  if (!real_getaddrinfo)
    real_getaddrinfo = (getaddrinfo_fn)GetProcAddress(GetModuleHandleA("ws2_32.dll"), "getaddrinfo");
  struct addrinfo hints, *res = NULL;
  memset(&hints, 0, sizeof(hints));
  hints.ai_family = AF_INET;
  hints.ai_socktype = SOCK_DGRAM;
  if (real_getaddrinfo && real_getaddrinfo(g_server_host, "0", &hints, &res) == 0 && res) {
    g_server_ip = ((struct sockaddr_in *)res->ai_addr)->sin_addr.s_addr;
    freeaddrinfo(res);
    return g_server_ip;
  }
  g_server_ip = htonl(INADDR_LOOPBACK);
  return g_server_ip;
}
static void rewrite_sockaddr(struct sockaddr_storage *ss) {
  if (ss->ss_family == AF_INET) {
    struct sockaddr_in *in = (struct sockaddr_in *)ss;
    unsigned short port = ntohs(in->sin_port);
    unsigned short newport = port;
    if (port == 80 || port == g_http_port) newport = g_http_port;
    else if (port != 21030) return;
    unsigned long ip = server_ipv4();
    if (newport != port || in->sin_addr.s_addr != ip) {
      in->sin_port = htons(newport);
      in->sin_addr.s_addr = ip;
      char msg[320];
      snprintf(msg, sizeof(msg), "redirect sockaddr -> %s:%u", g_server_host, (unsigned)newport);
      log_line(msg);
    }
  }
}
static int WSAAPI hook_connect(SOCKET s, const struct sockaddr *name, int namelen) {
  if (!real_connect) real_connect = (connect_fn)GetProcAddress(GetModuleHandleA("ws2_32.dll"), "connect");
  struct sockaddr_storage ss;
  if (name && namelen > 0 && namelen <= (int)sizeof(ss)) {
    memcpy(&ss, name, namelen);
    rewrite_sockaddr(&ss);
    return real_connect(s, (const struct sockaddr *)&ss, namelen);
  }
  return real_connect(s, name, namelen);
}
static int WSAAPI hook_WSAConnect(SOCKET s, const struct sockaddr *name, int namelen, LPWSABUF a, LPWSABUF b, LPQOS c, LPQOS d) {
  if (!real_WSAConnect) real_WSAConnect = (WSAConnect_fn)GetProcAddress(GetModuleHandleA("ws2_32.dll"), "WSAConnect");
  struct sockaddr_storage ss;
  if (name && namelen > 0 && namelen <= (int)sizeof(ss)) {
    memcpy(&ss, name, namelen);
    rewrite_sockaddr(&ss);
    return real_WSAConnect(s, (const struct sockaddr *)&ss, namelen, a, b, c, d);
  }
  return real_WSAConnect(s, name, namelen, a, b, c, d);
}
static int WSAAPI hook_sendto(SOCKET s, const char *buf, int len, int flags, const struct sockaddr *to, int tolen) {
  if (!real_sendto) real_sendto = (sendto_fn)GetProcAddress(GetModuleHandleA("ws2_32.dll"), "sendto");
  struct sockaddr_storage ss;
  if (to && tolen > 0 && tolen <= (int)sizeof(ss)) {
    memcpy(&ss, to, tolen);
    rewrite_sockaddr(&ss);
    return real_sendto(s, buf, len, flags, (const struct sockaddr *)&ss, tolen);
  }
  return real_sendto(s, buf, len, flags, to, tolen);
}
static int WSAAPI hook_WSASendTo(SOCKET s, LPWSABUF bufs, DWORD count, LPDWORD sent, DWORD flags,
    const struct sockaddr *to, int tolen, LPWSAOVERLAPPED ov, LPWSAOVERLAPPED_COMPLETION_ROUTINE cb) {
  if (!real_WSASendTo) real_WSASendTo = (WSASendTo_fn)GetProcAddress(GetModuleHandleA("ws2_32.dll"), "WSASendTo");
  struct sockaddr_storage ss;
  if (to && tolen > 0 && tolen <= (int)sizeof(ss)) {
    memcpy(&ss, to, tolen);
    rewrite_sockaddr(&ss);
    return real_WSASendTo(s, bufs, count, sent, flags, (const struct sockaddr *)&ss, tolen, ov, cb);
  }
  return real_WSASendTo(s, bufs, count, sent, flags, to, tolen, ov, cb);
}
static HINTERNET WINAPI hook_WinHttpConnect(HINTERNET session, LPCWSTR host, INTERNET_PORT port, DWORD reserved) {
  if (!real_WinHttpConnect) real_WinHttpConnect = (WinHttpConnect_fn)GetProcAddress(GetModuleHandleA("winhttp.dll"), "WinHttpConnect");
  if (host && (is_ubi_host_w(host) || (g_public_host_w[0] && _wcsicmp(host, g_public_host_w) == 0))) {
    host = g_server_host_w;
    if (port == 80) port = (INTERNET_PORT)g_http_port;
    log_line("redirect WinHttpConnect -> server.txt host");
  }
  return real_WinHttpConnect(session, host, port, reserved);
}

typedef ULONG (WINAPI *GetAdaptersAddresses_fn)(ULONG, ULONG, PVOID, PIP_ADAPTER_ADDRESSES, PULONG);
static GetAdaptersAddresses_fn real_GetAdaptersAddresses;
static ULONG WINAPI hook_GetAdaptersAddresses(ULONG family, ULONG flags, PVOID reserved,
    PIP_ADAPTER_ADDRESSES addrs, PULONG size) {
  if (!real_GetAdaptersAddresses)
    real_GetAdaptersAddresses = (GetAdaptersAddresses_fn)GetProcAddress(GetModuleHandleA("iphlpapi.dll"), "GetAdaptersAddresses");
  if (!real_GetAdaptersAddresses) return 111;
  ULONG r = real_GetAdaptersAddresses(family, flags, reserved, addrs, size);
  if (r == NO_ERROR && addrs && size && *size >= 0x48 && init_identity()) {
    // Present one synthetic Ethernet adapter with our stable MAC; Wine's
    // adapters are WLAN/loopback and the game rejects them for tracking.
    BYTE *raw = (BYTE *)addrs;
    SIZE_T clear = *size < sizeof(IP_ADAPTER_ADDRESSES) ? *size : sizeof(IP_ADAPTER_ADDRESSES);
    if (clear > 0x48) clear = 0x48;
    memset(raw, 0, clear);
    addrs->Length = 0x150;
    addrs->IfIndex = 1;
    addrs->PhysicalAddressLength = 6;
    memcpy(addrs->PhysicalAddress, g_mac, 6);
    addrs->IfType = 6;
    addrs->OperStatus = 1;
    log_line("synthetic ethernet adapter injected");
    return NO_ERROR;
  }
  return r;
}

static void patch_import_table(HMODULE mod, const char *dll_name,
    const char *n1, void *h1, const char *n2, void *h2, const char *n3, void *h3,
    const char *n4, void *h4, const char *n5, void *h5, const char *n6, void *h6,
    const char *n7, void *h7, const char *n8, void *h8) {
  if (!mod) return;
  BYTE *base = (BYTE *)mod;
  IMAGE_DOS_HEADER *dos = (IMAGE_DOS_HEADER *)base;
  if (dos->e_magic != IMAGE_DOS_SIGNATURE) return;
  IMAGE_NT_HEADERS *nt = (IMAGE_NT_HEADERS *)(base + dos->e_lfanew);
  if (nt->Signature != IMAGE_NT_SIGNATURE) return;
  IMAGE_DATA_DIRECTORY impdir = nt->OptionalHeader.DataDirectory[IMAGE_DIRECTORY_ENTRY_IMPORT];
  if (!impdir.VirtualAddress) return;
  IMAGE_IMPORT_DESCRIPTOR *desc = (IMAGE_IMPORT_DESCRIPTOR *)(base + impdir.VirtualAddress);
  for (; desc->Name; desc++) {
    const char *name = (const char *)(base + desc->Name);
    if (_stricmp(name, dll_name) != 0) continue;
    IMAGE_THUNK_DATA32 *orig = desc->OriginalFirstThunk
      ? (IMAGE_THUNK_DATA32 *)(base + desc->OriginalFirstThunk)
      : (IMAGE_THUNK_DATA32 *)(base + desc->FirstThunk);
    IMAGE_THUNK_DATA32 *iat = (IMAGE_THUNK_DATA32 *)(base + desc->FirstThunk);
    for (; orig->u1.AddressOfData; orig++, iat++) {
      const char *imp_name = NULL;
      if (!(orig->u1.Ordinal & IMAGE_ORDINAL_FLAG32))
        imp_name = (const char *)((IMAGE_IMPORT_BY_NAME *)(base + orig->u1.AddressOfData))->Name;
      void *target = NULL;
      void *replacement = NULL;
      struct { const char *name; void *hook; } table[8] = {
        {n1,h1},{n2,h2},{n3,h3},{n4,h4},{n5,h5},{n6,h6},{n7,h7},{n8,h8}
      };
      for (int k = 0; k < 8; k++) {
        if (!table[k].name) continue;
        if (imp_name) {
          if (strcmp(imp_name, table[k].name) == 0) { target = (void *)iat->u1.Function; replacement = table[k].hook; break; }
        }
      }
      if (!imp_name) {
        void *real = (void *)iat->u1.Function;
        for (int k = 0; k < 8; k++) {
          if (!table[k].name) continue;
          void *named = (void *)GetProcAddress(GetModuleHandleA(dll_name), table[k].name);
          if (named && named == real) { replacement = table[k].hook; break; }
        }
      }
      if (replacement) {
        DWORD old;
        if (VirtualProtect(&iat->u1.Function, sizeof(void *), PAGE_READWRITE, &old)) {
          iat->u1.Function = (DWORD)(ULONG_PTR)replacement;
          VirtualProtect(&iat->u1.Function, sizeof(void *), old, &old);
        }
      }
    }
  }
}


/* ---- native online bootstrap ------------------------------------------- */
/* The retail exe's OnlineSDK leaves its OnlineConfig fetch flag clear and
 * points SSO login at dead HTTPS Ubisoft hosts. Patch those URLs in memory
 * and kick the config manager once it is constructed on the heap (mirrors
 * the WebWindows harness patch). */
static void patch_sso_string(BYTE *p, int olen, const char *neu) {
  if (!p || olen <= 0) return;
  DWORD oldp = 0;
  if (VirtualProtect(p, olen, PAGE_READWRITE, &oldp)) {
    memset(p, 0, olen);
    memcpy(p, neu, strlen(neu));
    VirtualProtect(p, olen, oldp, &oldp);
  }
}
static void patch_sso_urls(void) {
  static const char old1[] = "https://uat-mdc.signupservice.ubi.com/PublicSignupService.svc/REST/LogInAndGet";
  static const char old2[] = "https://signupservice.ubi.com/PublicSignupService.svc/REST/LogInAndGet";
  HMODULE exe = GetModuleHandleW(NULL);
  BYTE *base = (BYTE *)exe;
  if (!base) return;
  char neu[128];
  snprintf(neu, sizeof(neu), "http://%s:%u/UbiAccountService.svc/REST/LoginAndGet",
    g_server_host, (unsigned)g_http_port);
  int len = (int)strlen(neu);
  if (len >= (int)strlen(old1)) return;
  int patched = 0;
  if (!memcmp(base + 0x936688, old1, strlen(old1))) { patch_sso_string(base + 0x936688, (int)strlen(old1), neu); patched = 1; }
  if (!memcmp(base + 0x9366d8, old2, strlen(old2))) { patch_sso_string(base + 0x9366d8, (int)strlen(old2), neu); patched = 1; }
  if (patched) log_line("patched SSO login URLs");
}
static DWORD WINAPI online_fetch_thread(LPVOID unused) {
  (void)unused;
  HMODULE exe = GetModuleHandleW(NULL);
  DWORD vtable = (DWORD)(ULONG_PTR)exe + 0x98df18;
  DWORD manager = 0;
  for (int tries = 0; tries < 120 && !manager; tries++) {
    Sleep(250);
    MEMORY_BASIC_INFORMATION mbi;
    BYTE *addr = (BYTE *)0x10000;
    BYTE *limit = (BYTE *)0x80000000;
    static BYTE chunk[65536];
    while (addr < limit && VirtualQuery(addr, &mbi, sizeof(mbi))) {
      BYTE *base = (BYTE *)mbi.BaseAddress;
      BYTE *next = base + mbi.RegionSize;
      if (mbi.State == MEM_COMMIT &&
          (mbi.Protect & (PAGE_READWRITE | PAGE_EXECUTE_READWRITE)) &&
          !(mbi.Protect & PAGE_GUARD)) {
        for (SIZE_T off = 0; off + 4 <= mbi.RegionSize && !manager; off += sizeof(chunk) - 4) {
          SIZE_T want = mbi.RegionSize - off;
          if (want > sizeof(chunk)) want = sizeof(chunk);
          SIZE_T got = 0;
          if (!ReadProcessMemory(GetCurrentProcess(), base + off, chunk, want, &got) || got < 4) {
            continue;
          }
          for (SIZE_T pos = 0; pos + 4 <= got; pos += 4) {
            if (*(DWORD *)(chunk + pos) == vtable) {
              BYTE obj[0x120];
              if (ReadProcessMemory(GetCurrentProcess(), base + off + pos, obj, sizeof(obj), NULL) &&
                  obj[0x118] == 0 && *(DWORD *)(obj + 0x11c) == 0) {
                BYTE one = 1;
                if (WriteProcessMemory(GetCurrentProcess(), base + off + pos + 0x118, &one, 1, NULL)) {
                  manager = (DWORD)(ULONG_PTR)(base + off + pos);
                  log_line("OnlineConfig fetch enabled");
                  break;
                }
              }
            }
          }
        }
      }
      if (manager) break;
      addr = next;
    }
  }
  if (manager) {
    log_line("OnlineConfig fetch requested via flag");
  }
  return 0;
}
static void start_online_bootstrap(void) {
  patch_sso_urls();
  HANDLE h = CreateThread(NULL, 0, online_fetch_thread, NULL, 0, NULL);
  if (h) CloseHandle(h);
}

static void install_hooks(void) {
  if (g_hooks_installed) return;
  g_hooks_installed = 1;
  init_paths();
  write_game_file("OnlineConfigHost.txt", g_server_host);
  HMODULE exe = GetModuleHandleW(NULL);
  patch_import_table(exe, "ws2_32.dll",
    "getaddrinfo", hook_getaddrinfo,
    "GetAddrInfoW", hook_GetAddrInfoW,
    "gethostbyname", hook_gethostbyname,
    "connect", hook_connect,
    "WSAConnect", hook_WSAConnect,
    "sendto", hook_sendto,
    "WSASendTo", hook_WSASendTo,
    NULL, NULL);
  patch_import_table(exe, "winhttp.dll",
    "WinHttpConnect", hook_WinHttpConnect,
    NULL, NULL, NULL, NULL, NULL, NULL, NULL, NULL, NULL, NULL, NULL, NULL, NULL, NULL);
  patch_import_table(exe, "iphlpapi.dll",
    "GetAdaptersAddresses", hook_GetAdaptersAddresses,
    NULL, NULL, NULL, NULL, NULL, NULL, NULL, NULL, NULL, NULL, NULL, NULL, NULL, NULL);
  log_line("uplay_r1_loader online redirect installed");
  start_online_bootstrap();
}

BOOL WINAPI DllMain(HINSTANCE inst, DWORD reason, LPVOID reserved) {
  (void)inst; (void)reserved;
  if (reason == DLL_PROCESS_ATTACH) {
    init_paths();
    load_server_config();
    load_public_host();
    init_identity();
    create_marker();
    install_hooks();
  }
  return TRUE;
}
