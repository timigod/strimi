// Reproduce the process-wide locale change made by the Linux password prompt.
#include <locale.h>
#include <stdint.h>
#include <stdio.h>
#include <string.h>
#include <unistd.h>
#include "../native/strimi_mpv.c"

void strimi_wake(void) {}

int main(int argc, char **argv) {
    if (argc != 2 || !setlocale(LC_ALL, "") || !strcmp(setlocale(LC_NUMERIC, NULL), "C")) return 1;
    if (!strimi_mpv_open(argv[1], strlen(argv[1]), NULL, 0, 0, true)) return 2;
    static uint8_t pixels[640 * 360 * 4] __attribute__((aligned(64)));
    int64_t at = 0, duration = 0, audio = 0, sub = 0, previous = -1;
    bool paused = false;
    int frames = 0;
    for (int i = 0; i < 500 && frames < 4; ++i) {
        int result = strimi_mpv_sample(&at, &duration, &paused, &audio, &sub);
        if (result < 0 || result > 1 || !strimi_mpv_frame(pixels, sizeof pixels)) break;
        if (result == 1 && at > previous) { frames++; previous = at; }
        usleep(10000);
    }
    strimi_mpv_close();
    printf("Locale check: %d advancing frames\n", frames);
    return frames != 4 || strcmp(setlocale(LC_NUMERIC, NULL), "C") != 0;
}
