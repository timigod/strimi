// One active player, owned by the UI thread. Resolve the public client ABI at
// runtime so browsing and tests still work on machines without a media engine.
// Frames are drawn on their own thread and handed to the window, which shows the
// newest one. Nothing here opens a window.
#include <dlfcn.h>
#include <locale.h>
#include <pthread.h>
#include <stdbool.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#ifdef __GLIBC__
#include <malloc.h>
#endif
#ifdef __APPLE__
#define GL_SILENCE_DEPRECATION
#include <IOSurface/IOSurface.h>
#include <OpenGL/OpenGL.h>
#include <OpenGL/CGLIOSurface.h>
#include <OpenGL/gl3.h>
#endif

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
    void (*render_context_set_update_callback)(mpv_render_context *, void (*)(void *), void *);
    uint64_t (*render_context_update)(mpv_render_context *);
    void (*terminate_destroy)(mpv_handle *);
} api;

static api mpv;
static void *library;
static mpv_handle *player;
static bool loaded;
static mpv_render_context *renderer;

void strimi_wake(void);

enum { surfaces = 4, widest = 3840 };
enum { starting, drawing, broken };

static struct {
    pthread_mutex_t lock;
    pthread_cond_t turn;
    pthread_t thread;
    bool running, due, stop, fresh, software;
    int state, want_w, want_h, w, h;
    uint8_t *back, *ready;
    size_t back_cap, ready_cap;
#ifdef __APPLE__
    IOSurfaceRef surface[surfaces];
    int shown;
#endif
} video = {.lock = PTHREAD_MUTEX_INITIALIZER, .turn = PTHREAD_COND_INITIALIZER,
           .want_w = 1280, .want_h = 800};

static bool resolve(void) {
    if (library) return true;
#ifdef __APPLE__
    // Follow the image selected by the linker, including the packaged copy.
    extern mpv_handle *mpv_create(void);
    Dl_info image;
    if (!dladdr((const void *)mpv_create, &image)) return false;
    library = dlopen(image.dli_fname, RTLD_NOW | RTLD_LOCAL);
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
    LOAD(render_context_set_update_callback);
    LOAD(render_context_update);
#undef LOAD
    return true;
fail:
    dlclose(library);
    library = NULL;
    return false;
}

static void frame_due(void *unused) {
    (void)unused;
    pthread_mutex_lock(&video.lock);
    video.due = true;
    pthread_cond_signal(&video.turn);
    pthread_mutex_unlock(&video.lock);
}

static void started(int state) {
    pthread_mutex_lock(&video.lock);
    video.state = state;
    pthread_cond_broadcast(&video.turn);
    pthread_mutex_unlock(&video.lock);
}

// Wait for a new frame or a new size. Returns false when playback stops.
static bool next_frame(mpv_render_context *output, int *w, int *h) {
    for (;;) {
        pthread_mutex_lock(&video.lock);
        while (!video.due && !video.stop && video.want_w == *w && video.want_h == *h)
            pthread_cond_wait(&video.turn, &video.lock);
        bool stop = video.stop, resized = video.want_w != *w || video.want_h != *h;
        video.due = false;
        *w = video.want_w;
        *h = video.want_h;
        pthread_mutex_unlock(&video.lock);
        if (stop) return false;
        if ((mpv.render_context_update(output) & 1) || resized) return true;
    }
}

static bool draw_software(mpv_render_context *output, uint8_t *pixels, int w, int h, bool wait) {
    int size[] = {w, h}, block = wait;
    size_t stride = (size_t)w * 4;
    render_param params[] = {
        {17, size}, {18, "rgb0"}, {19, &stride}, {20, pixels}, {12, &block}, {0, NULL}
    };
    if (mpv.render_context_render(output, params) < 0) return false;
    for (size_t i = 3, n = stride * (size_t)h; i < n; i += 4) pixels[i] = 255;
    return true;
}

static void software_output(void) {
    mpv_render_context *output = NULL;
    render_param params[] = {{1, "sw"}, {0, NULL}};
    if (mpv.render_context_create(&output, player, params) < 0) { started(broken); return; }
    mpv.render_context_set_update_callback(output, frame_due, NULL);
    started(drawing);
    for (int w = 0, h = 0; next_frame(output, &w, &h);) {
        size_t need = (size_t)w * (size_t)h * 4;
        if (video.back_cap < need) {
            void *room = NULL;
            if (posix_memalign(&room, 64, need)) continue;
            free(video.back);
            video.back = room;
            video.back_cap = need;
        }
        if (!draw_software(output, video.back, w, h, true)) continue;
        pthread_mutex_lock(&video.lock);
        uint8_t *pixels = video.ready;
        size_t cap = video.ready_cap;
        video.ready = video.back;
        video.ready_cap = video.back_cap;
        video.back = pixels;
        video.back_cap = cap;
        video.w = w;
        video.h = h;
        video.fresh = true;
        pthread_mutex_unlock(&video.lock);
        strimi_wake();
    }
    mpv.render_context_free(output);
}

#ifdef __APPLE__
static void *gl_symbol(void *unused, const char *name) {
    (void)unused;
    static void *gl;
    if (!gl) gl = dlopen("/System/Library/Frameworks/OpenGL.framework/OpenGL", RTLD_LAZY | RTLD_LOCAL);
    return gl ? dlsym(gl, name) : NULL;
}

static IOSurfaceRef make_surface(int w, int h) {
    const void *keys[] = {kIOSurfaceWidth, kIOSurfaceHeight, kIOSurfaceBytesPerElement, kIOSurfacePixelFormat};
    int numbers[] = {w, h, 4, 'BGRA'};
    const void *values[4];
    for (int i = 0; i < 4; i++) values[i] = CFNumberCreate(NULL, kCFNumberIntType, &numbers[i]);
    CFDictionaryRef spec = CFDictionaryCreate(NULL, keys, values, 4,
        &kCFTypeDictionaryKeyCallBacks, &kCFTypeDictionaryValueCallBacks);
    IOSurfaceRef made = spec ? IOSurfaceCreate(spec) : NULL;
    if (spec) CFRelease(spec);
    for (int i = 0; i < 4; i++) CFRelease(values[i]);
    return made;
}

// Draw straight into memory shared with the window. Returns false before the
// first frame if this Mac cannot, so the software path can take over.
static bool shared_output(void) {
    CGLPixelFormatAttribute want[] = {kCGLPFAOpenGLProfile, (CGLPixelFormatAttribute)kCGLOGLPVersion_3_2_Core,
        kCGLPFAAccelerated, kCGLPFAAllowOfflineRenderers, 0};
    CGLPixelFormatObj format = NULL;
    CGLContextObj context = NULL;
    GLint count = 0;
    if (CGLChoosePixelFormat(want, &format, &count) || !format) return false;
    CGLError failed = CGLCreateContext(format, NULL, &context);
    CGLDestroyPixelFormat(format);
    if (failed || !context) return false;
    CGLSetCurrentContext(context);
    struct { void *(*find)(void *, const char *); void *data; } init = {gl_symbol, NULL};
    mpv_render_context *output = NULL;
    render_param params[] = {{1, "opengl"}, {2, &init}, {0, NULL}};
    if (mpv.render_context_create(&output, player, params) < 0) {
        CGLSetCurrentContext(NULL);
        CGLDestroyContext(context);
        return false;
    }
    mpv.render_context_set_update_callback(output, frame_due, NULL);
    started(drawing);
    GLuint texture[surfaces], target[surfaces];
    glGenTextures(surfaces, texture);
    glGenFramebuffers(surfaces, target);
    int made_w = 0, made_h = 0, turn = 0;
    for (int w = 0, h = 0; next_frame(output, &w, &h);) {
        if (w != made_w || h != made_h) {
            bool whole = true;
            pthread_mutex_lock(&video.lock);
            video.fresh = false;
            for (int i = 0; i < surfaces; i++) {
                if (video.surface[i]) CFRelease(video.surface[i]);
                video.surface[i] = make_surface(w, h);
                whole = whole && video.surface[i];
            }
            pthread_mutex_unlock(&video.lock);
            for (int i = 0; whole && i < surfaces; i++) {
                glBindTexture(GL_TEXTURE_RECTANGLE, texture[i]);
                whole = !CGLTexImageIOSurface2D(context, GL_TEXTURE_RECTANGLE, GL_RGBA, w, h,
                    GL_BGRA, GL_UNSIGNED_INT_8_8_8_8_REV, video.surface[i], 0);
                glBindFramebuffer(GL_FRAMEBUFFER, target[i]);
                glFramebufferTexture2D(GL_FRAMEBUFFER, GL_COLOR_ATTACHMENT0, GL_TEXTURE_RECTANGLE, texture[i], 0);
                whole = whole && glCheckFramebufferStatus(GL_FRAMEBUFFER) == GL_FRAMEBUFFER_COMPLETE;
            }
            made_w = whole ? w : 0;
            made_h = whole ? h : 0;
            if (!whole) { fprintf(stderr, "video output: could not share a frame\n"); continue; }
        }
        struct { int fbo, w, h, format; } place = {(int)target[turn], w, h, GL_RGBA8};
        int flip = 0;
        render_param frame[] = {{3, &place}, {4, &flip}, {0, NULL}};
        if (mpv.render_context_render(output, frame) < 0) continue;
        glFinish();
        pthread_mutex_lock(&video.lock);
        video.shown = turn;
        video.w = w;
        video.h = h;
        video.fresh = true;
        pthread_mutex_unlock(&video.lock);
        turn = (turn + 1) % surfaces;
        strimi_wake();
    }
    mpv.render_context_free(output);
    glDeleteFramebuffers(surfaces, target);
    glDeleteTextures(surfaces, texture);
    pthread_mutex_lock(&video.lock);
    for (int i = 0; i < surfaces; i++) {
        if (video.surface[i]) CFRelease(video.surface[i]);
        video.surface[i] = NULL;
    }
    pthread_mutex_unlock(&video.lock);
    CGLSetCurrentContext(NULL);
    CGLDestroyContext(context);
    return true;
}
#endif

static void *draw_frames(void *unused) {
    (void)unused;
#ifdef __APPLE__
    if (!video.software && shared_output()) return NULL;
#endif
    software_output();
    return NULL;
}

static bool start_output(void) {
    const char *choice = getenv("STRIMI_VIDEO_OUTPUT");
    video.software = choice && !strcmp(choice, "software");
    video.state = starting;
    video.stop = video.due = video.fresh = false;
    if (pthread_create(&video.thread, NULL, draw_frames, NULL)) return false;
    video.running = true;
    pthread_mutex_lock(&video.lock);
    while (video.state == starting) pthread_cond_wait(&video.turn, &video.lock);
    bool ok = video.state == drawing;
    pthread_mutex_unlock(&video.lock);
    return ok;
}

static void stop_output(void) {
    if (!video.running) return;
    pthread_mutex_lock(&video.lock);
    video.stop = true;
    pthread_cond_broadcast(&video.turn);
    pthread_mutex_unlock(&video.lock);
    pthread_join(video.thread, NULL);
    free(video.back);
    free(video.ready);
    video.back = video.ready = NULL;
    video.back_cap = video.ready_cap = 0;
    video.running = video.fresh = false;
}

// The size of the window in pixels. A very large window is drawn smaller and scaled up.
void strimi_mpv_resize(int64_t w, int64_t h) {
    if (w < 16 || h < 16 || w > 32768 || h > 32768) return;
    int64_t limit = widest;
#ifndef __APPLE__
    limit = 1920;
#endif
    if (w > limit) { h = h * limit / w; w = limit; }
    pthread_mutex_lock(&video.lock);
    video.want_w = (int)w;
    video.want_h = (int)(h < 16 ? 16 : h);
    pthread_cond_signal(&video.turn);
    pthread_mutex_unlock(&video.lock);
}

// Copy the newest frame once. False when there is nothing new to show.
bool strimi_mpv_take(uint8_t *out, size_t cap, int64_t *w, int64_t *h) {
    pthread_mutex_lock(&video.lock);
    size_t need = (size_t)video.w * (size_t)video.h * 4;
    bool ok = video.fresh && video.ready && need && need <= cap;
    if (ok) {
        memcpy(out, video.ready, need);
        *w = video.w;
        *h = video.h;
        video.fresh = false;
    }
    pthread_mutex_unlock(&video.lock);
    return ok;
}

// The newest frame as a retained shared surface, or zero.
uint64_t strimi_mpv_surface(void) {
    uint64_t out = 0;
#ifdef __APPLE__
    pthread_mutex_lock(&video.lock);
    IOSurfaceRef s = video.fresh ? video.surface[video.shown] : NULL;
    if (s) {
        CFRetain(s);
        out = (uint64_t)(uintptr_t)s;
        video.fresh = false;
    }
    pthread_mutex_unlock(&video.lock);
#endif
    return out;
}

void strimi_mpv_release(uint64_t surface) {
#ifdef __APPLE__
    if (surface) CFRelease((IOSurfaceRef)(uintptr_t)surface);
#else
    (void)surface;
#endif
}

void strimi_mpv_close(void) {
    stop_output();
    if (renderer) mpv.render_context_free(renderer);
    renderer = NULL;
    if (player) mpv.terminate_destroy(player);
    player = NULL;
    loaded = false;
#ifdef __GLIBC__
    // Hand the film's large buffers back at once instead of keeping them for later.
    malloc_trim(0);
#endif
}

static bool option(const char *name, const char *value) {
    return mpv.set_option_string(player, name, value) >= 0;
}

// Pictures of the player are drawn without a sound.
static bool quiet;
void strimi_mpv_silent(bool on) { quiet = on; }

bool strimi_mpv_open(const char *url, size_t n, const char *header, size_t nh,
                     int64_t start, bool headless) {
    strimi_mpv_close();
    if (!n || memchr(url, 0, n) || !resolve()) return false;
    setlocale(LC_NUMERIC, "C");
    if (!(player = mpv.create())) return false;
    char *path = strndup(url, n);
    char *auth = nh ? strndup(header, nh) : NULL;
    bool result = false;
    if (!path || !option("config", "no") || !option("terminal", "no") ||
        !option("load-scripts", "no") || !option("ytdl", "no") ||
        !option("sub-auto", "no") || !option("title", "Strimi") ||
        !option("tls-verify", "yes") || !option("access-references", "no")) goto done;
    if (nh && (!auth || memchr(header, 0, nh) || strpbrk(auth, "\r\n") ||
               !option("http-header-fields", auth))) goto done;
    // Name the sound stream so a mixer never shows an address.
    if (!option("vo", "libmpv") || !option("force-media-title", "Strimi")) goto done;
    if ((headless || quiet) && !option("ao", "null")) goto done;
    if (!headless) {
#ifdef __APPLE__
        if (!option("hwdec", "videotoolbox,videotoolbox-copy")) goto done;
#else
        if (!option("hwdec", "auto-copy-safe")) goto done;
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
    } else if (!start_output()) goto done;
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
    else if (!strcmp(name, "aid") || !strcmp(name, "sid") ||
             !strcmp(name, "volume") || !strcmp(name, "sub-pos") || !strcmp(name, "sub-margin-y")) {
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

// A short technical summary: height, width, video codec, transfer, sound codec, channels.
uint64_t strimi_mpv_details(char *out, size_t cap) {
    if (!player || !loaded || !cap) return 0;
    const char *names[] = {"video-params/h", "video-params/w", "video-format", "video-params/gamma",
                           "audio-codec-name", "audio-params/channel-count"};
    size_t used = 0;
    for (size_t i = 0; i < sizeof names / sizeof *names; i++) {
        char *value = NULL;
        if (mpv.get_property(player, names[i], 1, &value) < 0) value = NULL;
        int n = snprintf(out + used, cap - used, "%s%s", i ? "|" : "", value ? value : "");
        mpv.free(value);
        if (n < 0 || (size_t)n >= cap - used) return 0;
        used += (size_t)n;
    }
    return used;
}

// Whether playback is waiting for the network, and the current sound level.
void strimi_mpv_mood(bool *waiting, bool *muted, int64_t *volume) {
    int flag = 0;
    double level = 0;
    if (!player) return;
    *waiting = !loaded || (!mpv.get_property(player, "paused-for-cache", 3, &flag) && flag);
    if (!mpv.get_property(player, "mute", 3, &flag)) *muted = flag != 0;
    if (!mpv.get_property(player, "volume", 5, &level)) *volume = (int64_t)(level + 0.5);
}

// One small offscreen frame for tests, drawn on the calling thread.
bool strimi_mpv_frame(uint8_t *pixels, size_t capacity) {
    if (!renderer || capacity != 640 * 360 * 4 || (uintptr_t)pixels % 4) return false;
    return draw_software(renderer, pixels, 640, 360, false);
}
