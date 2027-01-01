// The desktop may already have GTK 3. The path field works without it.
#include <dlfcn.h>
#include <stdbool.h>
#include <stdint.h>
#include <string.h>

typedef void *widget;
static struct {
    int (*init_check)(int *, char ***);
    widget (*file_chooser_dialog_new)(const char *, widget, int, const char *, ...);
    char *(*file_chooser_get_filename)(widget);
    widget (*dialog_new_with_buttons)(const char *, widget, int, const char *, ...);
    widget (*dialog_get_content_area)(widget);
    widget (*entry_new)(void);
    void (*entry_set_visibility)(widget, int);
    void (*entry_set_activates_default)(widget, int);
    void (*dialog_set_default_response)(widget, int);
    const char *(*entry_get_text)(widget);
    void (*container_add)(widget, widget);
    void (*widget_show_all)(widget);
    int (*dialog_run)(widget);
    void (*widget_destroy)(widget);
    int (*events_pending)(void);
    int (*main_iteration)(void);
    void (*release)(void *);
} gtk;

static bool ready(void) {
    static void *lib;
    if (lib) return true;
    lib = dlopen("libgtk-3.so.0", RTLD_NOW | RTLD_LOCAL);
    if (!lib) return false;
#define BIND(name) if (!(gtk.name = dlsym(lib, "gtk_" #name))) goto failed
    BIND(init_check);
    BIND(file_chooser_dialog_new);
    BIND(file_chooser_get_filename);
    BIND(dialog_new_with_buttons);
    BIND(dialog_get_content_area);
    BIND(entry_new);
    BIND(entry_set_visibility);
    BIND(entry_set_activates_default);
    BIND(dialog_set_default_response);
    BIND(entry_get_text);
    BIND(container_add);
    BIND(widget_show_all);
    BIND(dialog_run);
    BIND(widget_destroy);
    BIND(events_pending);
    BIND(main_iteration);
#undef BIND
    gtk.release = dlsym(lib, "g_free");
    if (gtk.release && gtk.init_check(NULL, NULL)) return true;
failed:
    dlclose(lib);
    lib = NULL;
    return false;
}

static size_t finish(widget dialog, const char *value, char *out, size_t cap) {
    size_t n = value ? strlen(value) : 0;
    if (n > cap) n = 0;
    if (n) memcpy(out, value, n);
    gtk.widget_destroy(dialog);
    while (gtk.events_pending()) gtk.main_iteration();
    return n;
}

uint64_t strimi_pick(bool folder, char *out, size_t cap) {
    if (!ready()) return 0;
    widget d = gtk.file_chooser_dialog_new(folder ? "Open folder" : "Open file",
        NULL, folder ? 2 : 0, "Cancel", -6, "Open", -3, NULL);
    char *path = gtk.dialog_run(d) == -3 ? gtk.file_chooser_get_filename(d) : NULL;
    size_t n = finish(d, path, out, cap);
    gtk.release(path);
    return n;
}

uint64_t strimi_password(char *out, size_t cap) {
    if (!ready()) return 0;
    widget d = gtk.dialog_new_with_buttons("Server password", NULL, 1, "Cancel", -6, "Sign in", -3, NULL);
    widget field = gtk.entry_new();
    gtk.entry_set_visibility(field, 0);
    gtk.entry_set_activates_default(field, 1);
    gtk.dialog_set_default_response(d, -3);
    gtk.container_add(gtk.dialog_get_content_area(d), field);
    gtk.widget_show_all(d);
    const char *value = gtk.dialog_run(d) == -3 ? gtk.entry_get_text(field) : NULL;
    return finish(d, value, out, cap);
}

// Nothing can be dropped on a Linux window yet. The open button covers it.
uint64_t strimi_dropped(char *out, size_t cap) { (void)out; (void)cap; return 0; }
void strimi_accept_drops(void) {}
