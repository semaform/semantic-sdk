// A library whose functions leave marks. INIT is the name of its initializer.
#include <stdio.h>

#ifndef INIT
#define INIT AdbcDriverInit
#endif

static void mark(const char *path, const char *what) {
    FILE *file = path ? fopen(path, "a") : NULL;
    if (file) {
        fputs(what, file);
        fclose(file);
    }
}

#ifndef LOAD_MARK
#define LOAD_MARK NULL
#endif
#ifndef INIT_MARK
#define INIT_MARK NULL
#endif
#ifndef OTHER_MARK
#define OTHER_MARK NULL
#endif
#ifndef BUILD
#define BUILD 0
#endif

__attribute__((constructor)) static void loaded(void) { mark(LOAD_MARK, "loaded\n"); }

unsigned char INIT(int version, void *driver, void *error) {
    mark(INIT_MARK, "started\n");
    return 0;
}

// Two functions that must never be called.
unsigned char other(int version, void *driver, void *error) {
    mark(OTHER_MARK, "other\n");
    return 0;
}

unsigned char AdbcOtherInit(int version, void *driver, void *error) {
    mark(OTHER_MARK, "other\n");
    return 0;
}

int build(void) { return BUILD; }
