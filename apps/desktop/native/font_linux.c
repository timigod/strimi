// Linux has no single interface typeface, so the shell carries its own. The
// text engine opens fonts by path: each weight is a sealed file in memory.
#define _GNU_SOURCE
#include <stdint.h>
#include <stdio.h>
#include <sys/mman.h>
#include <unistd.h>

static const unsigned char regular[] = {
#embed "../assets/fonts/Archivo-Regular.ttf"
};
static const unsigned char medium[] = {
#embed "../assets/fonts/Archivo-Medium.ttf"
};
static const unsigned char semibold[] = {
#embed "../assets/fonts/Archivo-SemiBold.ttf"
};
static const unsigned char bold[] = {
#embed "../assets/fonts/Archivo-Bold.ttf"
};

uint64_t strimi_font(uint64_t weight, char *out, size_t cap) {
    static int files[4] = {-1, -1, -1, -1};
    static const struct { const unsigned char *data; size_t size; } fonts[4] = {
        {regular, sizeof regular}, {medium, sizeof medium}, {semibold, sizeof semibold}, {bold, sizeof bold}};
    if (weight > 3) return 0;
    if (files[weight] < 0) {
        int fd = memfd_create("strimi-font", MFD_CLOEXEC);
        if (fd < 0) return 0;
        for (size_t used = 0; used < fonts[weight].size;) {
            ssize_t put = write(fd, fonts[weight].data + used, fonts[weight].size - used);
            if (put <= 0) { close(fd); return 0; }
            used += (size_t)put;
        }
        files[weight] = fd;
    }
    int n = snprintf(out, cap, "/proc/self/fd/%d", files[weight]);
    return n > 0 && (size_t)n < cap ? (uint64_t)n : 0;
}
