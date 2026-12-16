/* The input of a decode. */
typedef struct file_reader {
    mvdz_read read;
    void *context;
} file_reader;

/* What a decode holds: a segment as read, the segment it decodes to, and the models. */
typedef struct decoder {
    uint8_t *block; /* the segment fields and coded bytes */
    uint8_t *raw;
    walker *state;
    range_coder coder;
    crc32_tables crc32;
} decoder;

static mvdz_error decode_segments(decoder *buffers, file_reader reader, mvdz_write write,
                                  void *write_context);
static mvdz_error check_trailer(file_reader reader, uint64_t raw_total, uint32_t demo_crc32);
static mvdz_error read_exact(file_reader reader, uint8_t *buffer, size_t len);

mvdz_error mvdz_decode(mvdz_read read, void *read_context, mvdz_write write, void *write_context) {
    file_reader reader = {read, read_context};
    uint8_t header[HEADER_SIZE];
    size_t header_len;
    mvdz_error error = read_full(reader.read, reader.context, header, HEADER_SIZE, &header_len);
    if (error.kind == MVDZ_OK) {
        error = check_header(header, header_len);
    }
    if (error.kind != MVDZ_OK) {
        return error;
    }
    decoder buffers;
    new_crc32_tables(&buffers.crc32);
    buffers.block = allocate(SEGMENT_FIELDS_SIZE + MAX_RAW_LEN);
    buffers.raw = allocate(MAX_RAW_LEN);
    buffers.state = allocate(sizeof *buffers.state);
    error = new_range_coder(&buffers.coder);
    bool is_allocated = buffers.block != NULL && buffers.raw != NULL && buffers.state != NULL;
    if (error.kind == MVDZ_OK) {
        error = is_allocated ? decode_segments(&buffers, reader, write, write_context)
                             : out_of_memory();
    }
    free_range_coder(&buffers.coder);
    free(buffers.state);
    free(buffers.raw);
    free(buffers.block);
    return error;
}

/* Segment by segment, then the trailer, FORMAT.md 2 and 8. */
static mvdz_error decode_segments(decoder *buffers, file_reader reader, mvdz_write write,
                                  void *write_context) {
    uint64_t raw_total = 0;
    uint32_t demo_crc32 = 0;
    for (;;) {
        uint8_t len_field[LEN_FIELD_SIZE];
        mvdz_error error = read_exact(reader, len_field, LEN_FIELD_SIZE);
        if (error.kind != MVDZ_OK) {
            return error;
        }
        uint32_t coded_len = le_uint32(len_field);
        if (coded_len == 0) {
            return check_trailer(reader, raw_total, demo_crc32);
        }
        if (coded_len > MAX_RAW_LEN) {
            return corrupt("segment size");
        }
        error = read_exact(reader, buffers->block, SEGMENT_FIELDS_SIZE + coded_len);
        if (error.kind != MVDZ_OK) {
            return error;
        }
        uint32_t raw_len = le_uint32(buffers->block);
        uint32_t segment_crc32 = le_uint32(buffers->block + 8); /* after duration_ms */
        if (raw_len == 0) {
            return corrupt("empty segment");
        }
        if (raw_len > MAX_RAW_LEN) {
            return corrupt("segment too large");
        }
        error = decode_segment(buffers->raw, raw_len, buffers->block + SEGMENT_FIELDS_SIZE,
                               coded_len, buffers->state, &buffers->coder);
        if (error.kind != MVDZ_OK) {
            return error;
        }
        if (crc32_update(&buffers->crc32, 0, buffers->raw, raw_len) != segment_crc32) {
            return corrupt("segment checksum");
        }
        if (!write(write_context, buffers->raw, raw_len)) {
            mvdz_error stopped = {MVDZ_STOPPED, "the write callback stopped the decoding"};
            return stopped;
        }
        raw_total += raw_len;
        demo_crc32 = crc32_update(&buffers->crc32, demo_crc32, buffers->raw, raw_len);
    }
}

/* The trailer after its zero length field: size, duration_ms, crc32, sha256. Duration and
 * SHA-256 are claims, not checked. */
static mvdz_error check_trailer(file_reader reader, uint64_t raw_total, uint32_t demo_crc32) {
    uint8_t trailer[TRAILER_SIZE - LEN_FIELD_SIZE];
    mvdz_error error = read_exact(reader, trailer, sizeof trailer);
    if (error.kind != MVDZ_OK) {
        return error;
    }
    if (le_uint64(trailer) != raw_total || le_uint32(trailer + 16) != demo_crc32) {
        return corrupt("demo size or checksum");
    }
    uint8_t trailing;
    size_t count;
    error = read_full(reader.read, reader.context, &trailing, 1, &count);
    if (error.kind == MVDZ_OK && count != 0) {
        return corrupt("trailing bytes");
    }
    return error;
}

static mvdz_error read_exact(file_reader reader, uint8_t *buffer, size_t len) {
    size_t count;
    mvdz_error error = read_full(reader.read, reader.context, buffer, len, &count);
    if (error.kind == MVDZ_OK && count < len) {
        return corrupt("incomplete file");
    }
    return error;
}
