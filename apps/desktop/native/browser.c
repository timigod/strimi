// The only URL handed to another application is the desktop approval form.
// Parse the final bytes here, so both platforms enforce the same boundary.
#include <arpa/inet.h>
#include <stdbool.h>
#include <stddef.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

bool strimi_launch_browser(const char *url);

static bool letter_or_digit(char c) {
    return (c >= 'a' && c <= 'z') || (c >= 'A' && c <= 'Z') || (c >= '0' && c <= '9');
}

static bool server(char *host, bool secure) {
    if (*host == '[') {
        size_t len = strlen(host);
        if (host[len - 1] != ']') return false;
        host[len - 1] = 0;
        struct in6_addr ip;
        if (inet_pton(AF_INET6, host + 1, &ip) != 1) return false;
        return secure || IN6_IS_ADDR_LOOPBACK(&ip) || IN6_IS_ADDR_LINKLOCAL(&ip)
            || (ip.s6_addr[0] & 0xfe) == 0xfc;
    }
    struct in_addr ip;
    if (inet_pton(AF_INET, host, &ip) == 1) {
        uint32_t n = ntohl(ip.s_addr);
        return secure || n >> 24 == 127 || n >> 24 == 10 || n >> 20 == 0xac1
            || n >> 16 == 0xc0a8 || n >> 16 == 0xa9fe;
    }
    if (!secure) return !strcmp(host, "localhost");
    size_t label = 0;
    for (const char *c = host; *c; ++c) {
        if (*c == '.') {
            if (!label || c[-1] == '-') return false;
            label = 0;
        } else if ((!letter_or_digit(*c) && (*c != '-' || !label)) || ++label > 63) return false;
    }
    return label && host[strlen(host) - 1] != '-';
}

bool strimi_browser_url(const char *url, size_t len) {
    if (len < 8 || len > 4096 || memchr(url, 0, len)) return false;
    bool secure = !memcmp(url, "https://", 8);
    if (!secure && memcmp(url, "http://", 7)) return false;
    const char *host = url + (secure ? 8 : 7), *end = url + len;
    const char *path = memchr(host, '/', end - host);
    if (!path || path == host || path - host > 260) return false;
    char authority[261];
    memcpy(authority, host, path - host);
    authority[path - host] = 0;
    char *port = strrchr(authority, ':');
    if (port && !strchr(port, ']')) {
        *port++ = 0;
        if (!*port || strlen(port) > 5 || port[strspn(port, "0123456789")]) return false;
        long number = strtol(port, NULL, 10);
        if (number < 1 || number > 65535) return false;
    }
    if (!server(authority, secure)) return false;
    const char suffix[] = "/pair?code=";
    if (end - path < (ptrdiff_t)(sizeof suffix - 1 + 6)) return false;
    const char *pair = end - 6 - (sizeof suffix - 1);
    if (memcmp(pair, suffix, sizeof suffix - 1)) return false;
    for (const char *c = end - 6; c < end; ++c)
        if (*c < '0' || *c > '9') return false;
    for (const char *c = path; c < pair; ++c) {
        if (!letter_or_digit(*c) && !strchr("/._~-", *c)) return false;
        if (*c == '/' && (c[1] == '/' || c[1] == '.')) return false;
    }
    return true;
}

bool strimi_open_browser(const char *url, size_t len) {
    if (!strimi_browser_url(url, len)) return false;
    char *copy = strndup(url, len);
    bool ok = copy && strimi_launch_browser(copy);
    free(copy);
    if (!ok) fputs("Could not open the approval page in a browser.\n", stderr);
    return ok;
}
