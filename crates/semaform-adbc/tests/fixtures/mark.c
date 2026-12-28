// Creates the file MARK as soon as the library is loaded.
#include <stdio.h>

__attribute__((constructor)) static void loaded(void) {
#ifdef MARK
    FILE *file = fopen(MARK, "a");
    if (file) {
        fputs("loaded\n", file);
        fclose(file);
    }
#endif
}

int build(void) {
#ifdef BUILD
    return BUILD;
#else
    return 0;
#endif
}
