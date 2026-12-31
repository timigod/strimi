// Slices are borrowed for the call. No cookies, headers or bodies go to disk here.
#include <curl/curl.h>
#include <errno.h>
#include <fcntl.h>
#include <stdbool.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/stat.h>
#include <unistd.h>

typedef struct {
    uint8_t *out, *cookie;
    size_t cap, cookie_cap, used;
} response;

static size_t receive(char *p, size_t size, size_t n, void *data) {
    response *r = data;
    size_t count = size * n;
    if (count > r->cap - r->used) return 0;
    memcpy(r->out + r->used, p, count);
    r->used += count;
    return count;
}

static size_t headers(char *p, size_t size, size_t n, void *data) {
    response *r = data;
    size_t count = size * n;
    if (count > 12 && !strncasecmp(p, "Set-Cookie: ", 12)) {
        p += 12;
        char *end = memchr(p, ';', count - 12);
        if (end && end - p > 15 && (size_t)(end - p) < r->cookie_cap &&
            !memcmp(p, "strimi_session=", 15)) {
            memcpy(r->cookie, p, end - p);
            r->cookie[end - p] = 0;
        }
    }
    return count;
}

uint64_t strimi_request(const char *method, size_t nm, const char *url, size_t nu,
                        const char *auth, size_t na, const char *body, size_t nb,
                        uint8_t *out, size_t cap, uint8_t *cookie, size_t nc, int32_t *status) {
    response r = {out, cookie, cap, nc, 0};
    *status = 0;
    if (na && (memchr(auth, '\r', na) || memchr(auth, '\n', na) || memchr(auth, 0, na))) return 0;
    CURL *curl = curl_easy_init();
    if (!curl) return 0;
    char *verb = strndup(method, nm), *target = strndup(url, nu);
    char *header = na ? strndup(auth, na) : NULL;
    struct curl_slist *list = curl_slist_append(NULL, "Content-Type: application/json");
    if (!verb || !target || !list || (na && !header)) goto done;
    if (header) {
        struct curl_slist *added = curl_slist_append(list, header);
        if (!added) goto done;
        list = added;
    }
    curl_easy_setopt(curl, CURLOPT_PROTOCOLS_STR, "http,https");
    curl_easy_setopt(curl, CURLOPT_URL, target);
    curl_easy_setopt(curl, CURLOPT_CUSTOMREQUEST, verb);
    curl_easy_setopt(curl, CURLOPT_HTTPHEADER, list);
    curl_easy_setopt(curl, CURLOPT_CONNECTTIMEOUT, 5L);
    curl_easy_setopt(curl, CURLOPT_TIMEOUT, 15L);
    curl_easy_setopt(curl, CURLOPT_NOSIGNAL, 1L);
    curl_easy_setopt(curl, CURLOPT_WRITEFUNCTION, receive);
    curl_easy_setopt(curl, CURLOPT_WRITEDATA, &r);
    curl_easy_setopt(curl, CURLOPT_HEADERFUNCTION, headers);
    curl_easy_setopt(curl, CURLOPT_HEADERDATA, &r);
    if (nb) {
        curl_easy_setopt(curl, CURLOPT_POSTFIELDSIZE, (long)nb);
        curl_easy_setopt(curl, CURLOPT_POSTFIELDS, body);
    }
    if (curl_easy_perform(curl) == CURLE_OK) {
        long code = 0;
        curl_easy_getinfo(curl, CURLINFO_RESPONSE_CODE, &code);
        *status = (int32_t)code;
    }
done:
    curl_easy_cleanup(curl);
    curl_slist_free_all(list);
    free(verb);
    free(target);
    free(header);
    return *status ? r.used : 0;
}

bool strimi_protect(const char *dir, size_t nd, const char *file, size_t nf) {
    char *d = strndup(dir, nd), *p = strndup(file, nf);
    struct stat st;
    bool ok = false;
    if (!d || !p || (mkdir(d, 0700) && errno != EEXIST) || lstat(d, &st) ||
        !S_ISDIR(st.st_mode) || st.st_uid != geteuid() || chmod(d, 0700)) goto done;
    int fd = open(p, O_CREAT | O_RDWR | O_NOFOLLOW | O_NONBLOCK, 0600);
    if (fd < 0) goto done;
    ok = !fstat(fd, &st) && S_ISREG(st.st_mode) && st.st_uid == geteuid() &&
         st.st_nlink == 1 && !fchmod(fd, 0600);
    close(fd);
done:
    free(d);
    free(p);
    return ok;
}
