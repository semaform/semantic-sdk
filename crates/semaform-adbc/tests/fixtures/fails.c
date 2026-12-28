// A driver that does not start.
#include <stddef.h>
#include <stdint.h>
#include <stdio.h>

struct AdbcError {
    char *message;
    int32_t vendor_code;
    char sqlstate[5];
    void (*release)(struct AdbcError *);
    void *private_data;
    void *private_driver;
};

__attribute__((constructor)) static void loaded(void) {
    FILE *file = fopen(LOAD_MARK, "a");
    if (file) {
        fputs("loaded\n", file);
        fclose(file);
    }
}

static void release(struct AdbcError *error) { error->release = NULL; }

unsigned char AdbcDriverInit(int version, void *driver, struct AdbcError *error) {
    static char message[] = "SENTINEL-START";
    error->message = message;
    error->vendor_code = 7;
    for (int i = 0; i < 5; i++) {
        error->sqlstate[i] = "28000"[i];
    }
    error->release = release;
    return 5;
}

int build(void) { return BUILD; }
