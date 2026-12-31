// A driver that supports only ADBC 1.0.
#define ADBC_VERSION_1_0_0 1000000
#define ADBC_STATUS_OK 0
#define ADBC_STATUS_NOT_IMPLEMENTED 2

unsigned char AdbcDriverInit(int version, void *driver, void *error) {
    return version == ADBC_VERSION_1_0_0 ? ADBC_STATUS_OK : ADBC_STATUS_NOT_IMPLEMENTED;
}

int build(void) { return BUILD; }
