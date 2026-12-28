// A library that uses the initializer of another one and has none itself.
unsigned char AdbcDriverInit(int version, void *driver, void *error);

unsigned char uses(void) { return AdbcDriverInit(0, 0, 0); }
