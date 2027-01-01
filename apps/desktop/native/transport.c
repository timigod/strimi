// Slices are borrowed for the call. No cookies, headers or bodies go to disk here.
#include <curl/curl.h>
#include <dirent.h>
#include <errno.h>
#include <fcntl.h>
#include <pthread.h>
#include <stdatomic.h>
#include <stdbool.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/stat.h>
#include <unistd.h>

// Workers run requests. One byte in this pipe wakes the window loop, however
// many results or video frames are ready.
static int wake[2] = {-1, -1};
static pthread_once_t wake_once = PTHREAD_ONCE_INIT, curl_once = PTHREAD_ONCE_INIT;
static atomic_bool pending, leaving;

static void open_wake(void) {
    if (pipe(wake)) { wake[0] = wake[1] = -1; return; }
    for (int i = 0; i < 2; i++) {
        fcntl(wake[i], F_SETFL, O_NONBLOCK);
        fcntl(wake[i], F_SETFD, FD_CLOEXEC);
    }
}

int32_t strimi_wake_fd(void) {
    pthread_once(&wake_once, open_wake);
    return wake[0];
}

void strimi_wake(void) {
    pthread_once(&wake_once, open_wake);
    if (wake[1] >= 0 && !atomic_exchange(&pending, true))
        while (write(wake[1], "", 1) < 0 && errno == EINTR) {}
}

void strimi_drain(void) {
    char bytes[64];
    atomic_store(&pending, false);
    while (wake[0] >= 0 && read(wake[0], bytes, sizeof bytes) > 0) {}
}

// Closing the window drops page and artwork requests. The saved place still goes out.
void strimi_leave(void) { atomic_store(&leaving, true); }

static int keep_going(void *wanted, curl_off_t a, curl_off_t b, curl_off_t c, curl_off_t d) {
    (void)a; (void)b; (void)c; (void)d;
    return !wanted && atomic_load(&leaving);
}

static void start_curl(void) { curl_global_init(CURL_GLOBAL_DEFAULT); }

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

// A kept request still finishes while the window closes.
uint64_t strimi_request(bool keep, const char *method, size_t nm, const char *url, size_t nu,
                        const char *auth, size_t na, const char *body, size_t nb,
                        uint8_t *out, size_t cap, uint8_t *cookie, size_t nc, int32_t *status) {
    response r = {out, cookie, cap, nc, 0};
    *status = 0;
    if (na && (memchr(auth, '\r', na) || memchr(auth, '\n', na) || memchr(auth, 0, na))) return 0;
    if (!keep && atomic_load(&leaving)) return 0;
    pthread_once(&curl_once, start_curl);
    // Each worker keeps its connection open between posters.
    static _Thread_local CURL *curl;
    if (curl) curl_easy_reset(curl);
    else if (!(curl = curl_easy_init())) return 0;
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
    curl_easy_setopt(curl, CURLOPT_NOPROGRESS, 0L);
    curl_easy_setopt(curl, CURLOPT_XFERINFOFUNCTION, keep_going);
    curl_easy_setopt(curl, CURLOPT_XFERINFODATA, keep ? &wake : NULL);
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

// Artwork files are named by hash. A partial file never takes the final name.
bool strimi_cache_open(const char *dir, size_t n) {
    char *d = strndup(dir, n);
    struct stat st;
    bool ok = d && (!mkdir(d, 0700) || errno == EEXIST) && !lstat(d, &st) &&
              S_ISDIR(st.st_mode) && st.st_uid == geteuid() && !chmod(d, 0700);
    free(d);
    return ok;
}

uint64_t strimi_cache_read(const char *file, size_t n, uint8_t *out, size_t cap) {
    char *path = strndup(file, n);
    int fd = path ? open(path, O_RDONLY | O_NOFOLLOW | O_CLOEXEC) : -1;
    struct stat st;
    size_t used = 0;
    free(path);
    if (fd < 0) return 0;
    if (!fstat(fd, &st) && S_ISREG(st.st_mode) && st.st_size > 0 && (size_t)st.st_size <= cap) {
        while (used < (size_t)st.st_size) {
            ssize_t got = read(fd, out + used, (size_t)st.st_size - used);
            if (got < 0 && errno == EINTR) continue;
            if (got <= 0) break;
            used += (size_t)got;
        }
        if (used != (size_t)st.st_size) used = 0;
        futimens(fd, NULL);
    }
    close(fd);
    return used;
}

bool strimi_cache_write(const char *file, size_t n, const uint8_t *data, size_t size) {
    char *path = strndup(file, n), *part = malloc(n + 8);
    bool ok = false;
    if (!path || !part) goto done;
    memcpy(part, path, n);
    memcpy(part + n, ".XXXXXX", 8);
    int fd = mkstemp(part);
    if (fd < 0) goto done;
    size_t used = 0;
    while (used < size) {
        ssize_t put = write(fd, data + used, size - used);
        if (put < 0 && errno == EINTR) continue;
        if (put <= 0) break;
        used += (size_t)put;
    }
    ok = !close(fd) && used == size && !rename(part, path);
    if (!ok) unlink(part);
done:
    free(path);
    free(part);
    return ok;
}

typedef struct { char name[256]; off_t size; time_t used; } cached;

static int oldest(const void *a, const void *b) {
    time_t x = ((const cached *)a)->used, y = ((const cached *)b)->used;
    return (x > y) - (x < y);
}

// Remove files that start with a prefix, or the least recently used ones above a limit.
void strimi_cache_trim(const char *dir, size_t n, const char *prefix, size_t np, uint64_t limit) {
    char *d = strndup(dir, n);
    DIR *open_dir = d ? opendir(d) : NULL;
    cached *list = NULL;
    size_t count = 0, room = 0;
    uint64_t total = 0;
    free(d);
    if (!open_dir) return;
    for (struct dirent *e; (e = readdir(open_dir));) {
        struct stat st;
        if (e->d_name[0] == '.' || strlen(e->d_name) >= sizeof list->name ||
            fstatat(dirfd(open_dir), e->d_name, &st, AT_SYMLINK_NOFOLLOW) || !S_ISREG(st.st_mode)) continue;
        if (np) {
            if (!strncmp(e->d_name, prefix, np)) unlinkat(dirfd(open_dir), e->d_name, 0);
            continue;
        }
        if (count == room) {
            cached *more = realloc(list, (room = room ? room * 2 : 256) * sizeof *list);
            if (!more) break;
            list = more;
        }
        strcpy(list[count].name, e->d_name);
        list[count].size = st.st_size;
        list[count++].used = st.st_mtime;
        total += (uint64_t)st.st_size;
    }
    if (count) qsort(list, count, sizeof *list, oldest);
    for (size_t i = 0; i < count && total > limit; i++) {
        if (!unlinkat(dirfd(open_dir), list[i].name, 0)) total -= (uint64_t)list[i].size;
    }
    free(list);
    closedir(open_dir);
}
