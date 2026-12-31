// One active player, owned by the UI thread. Resolve the public client ABI at
// runtime so browsing and tests still work on machines without a media engine.
#include <dlfcn.h>
#include <stdbool.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

typedef struct mpv_handle mpv_handle;
typedef struct mpv_render_context mpv_render_context;
typedef struct { int type; void *data; } render_param;
typedef struct { int id, error; uint64_t userdata; void *data; } event;
typedef struct {
    mpv_handle *(*create)(void);
    int (*initialize)(mpv_handle *);
    int (*set_option_string)(mpv_handle *, const char *, const char *);
    int (*command)(mpv_handle *, const char **);
    int (*observe_property)(mpv_handle *, uint64_t, const char *, int);
    event *(*wait_event)(mpv_handle *, double);
    void (*free)(void *);
    int (*get_property)(mpv_handle *, const char *, int, void *);
    int (*render_context_create)(mpv_render_context **, mpv_handle *, render_param *);
    int (*render_context_render)(mpv_render_context *, render_param *);
    void (*render_context_free)(mpv_render_context *);
    void (*terminate_destroy)(mpv_handle *);
} api;

static api mpv;
static void *library;
static mpv_handle *player;
static bool loaded;
static mpv_render_context *renderer;

static bool resolve(void) {
    if (library) return true;
#ifdef __APPLE__
    library = dlopen("/opt/homebrew/lib/libmpv.2.dylib", RTLD_NOW | RTLD_LOCAL);
    if (!library) library = dlopen("@rpath/libmpv.2.dylib", RTLD_NOW | RTLD_LOCAL);
#else
    library = dlopen("libmpv.so.2", RTLD_NOW | RTLD_LOCAL);
#endif
    if (!library) return false;
#define LOAD(name) if (!(mpv.name = dlsym(library, "mpv_" #name))) goto fail
    LOAD(create);
    LOAD(initialize);
    LOAD(set_option_string);
    LOAD(command);
    LOAD(observe_property);
    LOAD(wait_event);
    LOAD(get_property);
    LOAD(free);
    LOAD(terminate_destroy);
    LOAD(render_context_create);
    LOAD(render_context_render);
    LOAD(render_context_free);
#undef LOAD
    return true;
fail:
    dlclose(library);
    library = NULL;
    return false;
}

void strimi_mpv_close(void) {
    if (renderer) mpv.render_context_free(renderer);
    renderer = NULL;
    if (player) mpv.terminate_destroy(player);
    player = NULL;
    loaded = false;
}

static bool option(const char *name, const char *value) {
    return mpv.set_option_string(player, name, value) >= 0;
}

bool strimi_mpv_open(const char *url, size_t n, const char *header, size_t nh,
                     int64_t start, bool headless) {
    strimi_mpv_close();
    if (!n || memchr(url, 0, n) || !resolve() || !(player = mpv.create())) return false;
    char *path = strndup(url, n);
    char *auth = nh ? strndup(header, nh) : NULL;
    bool result = false;
    if (!path || !option("config", "no") || !option("terminal", "no") ||
        !option("load-scripts", "no") || !option("ytdl", "no") ||
        !option("sub-auto", "no") || !option("title", "Strimi") ||
        !option("tls-verify", "yes") || !option("access-references", "no")) goto done;
    if (nh && (!auth || memchr(header, 0, nh) || strpbrk(auth, "\r\n") ||
               !option("http-header-fields", auth))) goto done;
    if (headless) {
        if (!option("vo", "libmpv") || !option("ao", "null")) goto done;
    } else {
#ifdef __APPLE__
        if (!option("vo", "gpu-next") || !option("hwdec", "videotoolbox")) goto done;
#else
        // Keep local playback available on X11 machines without a Vulkan device.
        if (!option("vo", "gpu-next,x11") || !option("gpu-api", "vulkan") ||
            !option("hwdec", "vaapi")) goto done;
#endif
    }
    if (start > 0) {
        char offset[48];
        snprintf(offset, sizeof offset, "%lld.%03lld", (long long)start/1000, (long long)start%1000);
        if (!option("start", offset)) goto done;
    }
    if (mpv.initialize(player) < 0) goto done;
    if (headless) {
        render_param params[] = {{1, "sw"}, {0, NULL}};
        if (mpv.render_context_create(&renderer, player, params) < 0) goto done;
    }
    if (mpv.observe_property(player, 1, "time-pos", 5) < 0 ||
        mpv.observe_property(player, 2, "pause", 3) < 0) goto done;
    const char *args[] = {"loadfile", path, "replace", NULL};
    result = mpv.command(player, args) >= 0;
done:
    free(path);
    free(auth);
    if (!result) strimi_mpv_close();
    return result;
}

bool strimi_mpv_command(const char *key, size_t nk, const char *value, size_t nv) {
    if (!player || !nk || !nv) return false;
    char *name = strndup(key, nk), *v = strndup(value, nv);
    const char *args[] = {name, v, NULL, NULL};
    bool ok = false;
    if (!name || !v) goto done;
    if (!strcmp(name, "seek")) args[2] = "absolute+exact";
    else if (!strcmp(name, "sub-add")) args[2] = "auto";
    else if (!strcmp(name, "aid") || !strcmp(name, "sid")) {
        args[0] = "set"; args[1] = name; args[2] = v;
    } else if (strcmp(name, "cycle")) goto done;
    ok = mpv.command(player, args) >= 0;
done:
    free(name);
    free(v);
    return ok;
}

// Read a single track from the current file. Return -1 at the end and
// zero for a track of another type. Never expose a sidecar file path.
int64_t strimi_mpv_track(uint64_t index, bool subtitle, char *out, size_t capacity) {
    if (!player || !loaded || !capacity) return -1;
    char key[80], *kind = NULL, *language = NULL, *title = NULL;
    int64_t id = 0;
    snprintf(key, sizeof key, "track-list/%llu/type", (unsigned long long)index);
    if (mpv.get_property(player, key, 1, &kind) < 0) return -1;
    bool matches = !strcmp(kind, subtitle ? "sub" : "audio");
    mpv.free(kind);
    if (!matches) return 0;
    snprintf(key, sizeof key, "track-list/%llu/id", (unsigned long long)index);
    if (mpv.get_property(player, key, 4, &id) < 0) return 0;
    snprintf(key, sizeof key, "track-list/%llu/lang", (unsigned long long)index);
    mpv.get_property(player, key, 1, &language);
    snprintf(key, sizeof key, "track-list/%llu/title", (unsigned long long)index);
    mpv.get_property(player, key, 1, &title);
    snprintf(out, capacity, "%lld%s%s%s%s", (long long)id,
        language ? "  " : "", language ? language : "", title ? "  " : "", title ? title : "");
    mpv.free(language);
    mpv.free(title);
    return id;
}

// 0 loading, 1 playing, 2 finished, 3 window closed, -1 playback error.
int32_t strimi_mpv_sample(int64_t *position, int64_t *duration, bool *paused,
                          int64_t *audio, int64_t *sub) {
    if (!player) return -1;
    for (;;) {
        event *e = mpv.wait_event(player, 0);
        if (!e || !e->id) break;
        if (e->id == 1) return 3;
        if (e->id == 7) {
            int reason = e->data ? *(int *)e->data : 4;
            return reason == 0 ? 2 : reason == 4 ? -1 : 3;
        }
        if (e->id == 8) loaded = true;
    }
    if (!loaded) return 0;
    double seconds;
    int flag;
    if (!mpv.get_property(player, "time-pos", 5, &seconds) && seconds >= 0 && seconds < 1e12)
        *position = (int64_t)(seconds * 1000);
    if (!mpv.get_property(player, "duration", 5, &seconds) && seconds >= 0 && seconds < 1e12)
        *duration = (int64_t)(seconds * 1000);
    if (!mpv.get_property(player, "pause", 3, &flag)) *paused = flag != 0;
    if (mpv.get_property(player, "aid", 4, audio) < 0) *audio = 0;
    if (mpv.get_property(player, "sid", 4, sub) < 0) *sub = 0;
    return 1;
}

// The software render API provides deterministic offscreen test frames.
// It is never used as the normal GPU video output.
bool strimi_mpv_frame(uint8_t *pixels, size_t capacity) {
    int size[] = {640, 360}, block = 0;
    size_t stride = 640 * 4;
    if (!renderer || capacity != stride * 360 || (uintptr_t)pixels % 4) return false;
    render_param params[] = {
        {17, size}, {18, "rgb0"}, {19, &stride}, {20, pixels}, {12, &block}, {0, NULL}
    };
    if (mpv.render_context_render(renderer, params) < 0) return false;
    for (size_t i = 3; i < capacity; i += 4) pixels[i] = 255;
    return true;
}
