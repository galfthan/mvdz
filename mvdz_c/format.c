enum {
    FORMAT_VERSION = 1,
    HEADER_SIZE = 8,
    TRAILER_SIZE = 40,
    LEN_FIELD_SIZE = 4,
    /* raw_len, duration_ms and crc32, after the coded length. */
    SEGMENT_FIELDS_SIZE = 4 + 4 + 4,
    MAX_RAW_LEN = 1 << 18,
    SHA256_SIZE = 32
};

/* FORMAT.md 2: header_len bytes were read, fewer than HEADER_SIZE at the end of the file. */
static mvdz_error check_header(const uint8_t *header, size_t header_len) {
    static const uint8_t expected[HEADER_SIZE] = {'M', 'V', 'D', 'Z', FORMAT_VERSION, 0, 0, 0};
    if (header_len < 4 || memcmp(header, expected, 4) != 0) {
        mvdz_error error = {MVDZ_NOT_MVDZ, "not an MVDZ file"};
        return error;
    }
    if (header_len < HEADER_SIZE) {
        return corrupt("truncated header");
    }
    if (memcmp(header, expected, HEADER_SIZE) != 0) {
        mvdz_error error = {MVDZ_UNSUPPORTED_VERSION, "unsupported MVDZ version"};
        return error;
    }
    return ok();
}

/* Reads until buffer holds len bytes or the input ends; *count is the bytes read. */
static mvdz_error read_full(mvdz_read read, void *context, uint8_t *buffer, size_t len,
                            size_t *count) {
    *count = 0;
    while (*count < len) {
        ptrdiff_t read_len = read(context, buffer + *count, len - *count);
        if (read_len < 0) {
            return read_failed("the read callback failed");
        }
        if ((size_t)read_len > len - *count) {
            return read_failed("the read callback returned more than asked");
        }
        if (read_len == 0) {
            break;
        }
        *count += (size_t)read_len;
    }
    return ok();
}
