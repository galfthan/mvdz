/* The encoder, FORMAT.md 3: one segment at a time, cut, walked, decoded and compared, then
 * written. */

enum { RESYNC_FRAME_COUNT = 8 };

/* The demo not yet written: up to a window of MAX_RAW_LEN bytes from unread. */
typedef struct segment_reader {
    mvdz_read read;
    void *context;
    uint8_t *unread;
    size_t unread_len;
    uint8_t mode;
    bool is_eof;
} segment_reader;

/* The start of the unread bytes, as cut by FORMAT.md 3.2 steps 1 and 3. */
typedef struct segment {
    const uint8_t *raw;
    size_t raw_len;
    uint32_t duration_ms;
    uint8_t mode;
    bool is_framed;
} segment;

/* What an encode holds besides the window: a walked copy, a segment as written, its decoding
 * and the models. */
typedef struct encoder {
    uint8_t *walked;
    uint8_t *block; /* the len field, the segment fields and the coded bytes */
    uint8_t *decoded;
    walker *state;
    range_coder coder;
    crc32_tables crc32;
} encoder;

static mvdz_error encode_segments(encoder *buffers, segment_reader *reader, mvdz_write write,
                                  void *write_context);
static mvdz_error segment_reader_fill(segment_reader *reader);
static segment next_segment(segment_reader *reader);
static void segment_reader_advance(segment_reader *reader, size_t len);
static mvdz_error encode_segment(encoder *buffers, segment next);
static mvdz_error encode_walk(encoder *buffers, segment next, size_t *range_len);
static bool has_frames(const uint8_t *source, size_t source_len);

mvdz_error mvdz_encode(mvdz_read read, void *read_context, mvdz_write write, void *write_context) {
    segment_reader reader = {read, read_context, NULL, 0, 0, false};
    reader.unread = allocate(MAX_RAW_LEN);
    encoder buffers;
    new_crc32_tables(&buffers.crc32);
    buffers.walked = allocate(MAX_RAW_LEN);
    buffers.block = allocate(LEN_FIELD_SIZE + SEGMENT_FIELDS_SIZE + MAX_RAW_LEN);
    buffers.decoded = allocate(MAX_RAW_LEN);
    buffers.state = allocate(sizeof *buffers.state);
    mvdz_error error = new_range_coder(&buffers.coder);
    bool is_allocated = reader.unread != NULL && buffers.walked != NULL && buffers.block != NULL &&
                        buffers.decoded != NULL && buffers.state != NULL;
    if (error.kind == MVDZ_OK) {
        error = is_allocated ? encode_segments(&buffers, &reader, write, write_context)
                             : out_of_memory();
    }
    free_range_coder(&buffers.coder);
    free(buffers.state);
    free(buffers.decoded);
    free(buffers.block);
    free(buffers.walked);
    free(reader.unread);
    return error;
}

/* The header, segment by segment, then the trailer, FORMAT.md 2. */
static mvdz_error encode_segments(encoder *buffers, segment_reader *reader, mvdz_write write,
                                  void *write_context) {
    static const uint8_t header[HEADER_SIZE] = {'M', 'V', 'D', 'Z', FORMAT_VERSION, 0, 0, 0};
    mvdz_error stopped = {MVDZ_STOPPED, "the write callback stopped the encoding"};
    if (!write(write_context, header, HEADER_SIZE)) {
        return stopped;
    }
    /* A demo is shorter than 2^61 bytes; the duration wraps, FORMAT.md 2. */
    uint64_t size = 0;
    uint64_t duration_ms = 0;
    uint32_t demo_crc32 = 0;
    sha256_hash demo_sha256;
    sha256_start(&demo_sha256);
    for (;;) {
        mvdz_error error = segment_reader_fill(reader);
        if (error.kind != MVDZ_OK) {
            return error;
        }
        if (reader->unread_len == 0) {
            break;
        }
        segment next = next_segment(reader);
        error = encode_segment(buffers, next);
        if (error.kind != MVDZ_OK) {
            return error;
        }
        size_t block_len = LEN_FIELD_SIZE + SEGMENT_FIELDS_SIZE + le_uint32(buffers->block);
        if (!write(write_context, buffers->block, block_len)) {
            return stopped;
        }
        size += next.raw_len;
        duration_ms += next.duration_ms;
        demo_crc32 = crc32_update(&buffers->crc32, demo_crc32, next.raw, next.raw_len);
        sha256_update(&demo_sha256, next.raw, next.raw_len);
        segment_reader_advance(reader, next.raw_len);
    }
    uint8_t trailer[TRAILER_SIZE] = {0};
    put_le_uint64(trailer + LEN_FIELD_SIZE, size);
    put_le_uint64(trailer + LEN_FIELD_SIZE + 8, duration_ms);
    put_le_uint32(trailer + LEN_FIELD_SIZE + 16, demo_crc32);
    sha256_finish(&demo_sha256, trailer + LEN_FIELD_SIZE + 20);
    return write(write_context, trailer, TRAILER_SIZE) ? ok() : stopped;
}

/* Reads until the window is full or the demo ends. */
static mvdz_error segment_reader_fill(segment_reader *reader) {
    if (reader->is_eof || reader->unread_len == MAX_RAW_LEN) {
        return ok();
    }
    size_t missing = MAX_RAW_LEN - reader->unread_len;
    size_t count;
    mvdz_error error = read_full(reader->read, reader->context, reader->unread + reader->unread_len,
                                 missing, &count);
    reader->unread_len += count;
    reader->is_eof = count < missing;
    return error;
}

/* FORMAT.md 3.2 steps 1 and 3 on a filled window that is not empty. */
static segment next_segment(segment_reader *reader) {
    const uint8_t *window = reader->unread;
    size_t window_len = reader->unread_len;
    segment next = {window, 0, 0, 0, false};
    size_t frame;
    while (frame_len(window + next.raw_len, window_len - next.raw_len, &frame)) {
        uint8_t mode;
        if (frame_mode(window + next.raw_len, frame, &mode)) {
            if (next.raw_len > 0 && reader->mode != mode) {
                break;
            }
            reader->mode = mode;
        }
        next.duration_ms += window[next.raw_len];
        next.raw_len += frame;
    }
    next.mode = reader->mode;
    next.is_framed = next.raw_len != 0;
    if (!next.is_framed) {
        next.raw_len = window_len;
        for (size_t offset = 1; offset < window_len; offset++) {
            if (has_frames(window + offset, window_len - offset)) {
                next.raw_len = offset;
                break;
            }
        }
    }
    return next;
}

static void segment_reader_advance(segment_reader *reader, size_t len) {
    reader->unread_len -= len;
    memmove(reader->unread, reader->unread + len, reader->unread_len);
}

/* Codes a segment into buffers->block, or stores it when coding does not shrink it, FORMAT.md
 * 3.2 step 2. A walk over whole frames cannot fail. The block decodes to the segment. */
static mvdz_error encode_segment(encoder *buffers, segment next) {
    size_t len = next.raw_len;
    size_t range_len = 0;
    bool is_coded = false;
    if (next.is_framed) {
        mvdz_error error = encode_walk(buffers, next, &range_len);
        if (error.kind == MVDZ_CORRUPT) {
            mvdz_error internal = {MVDZ_INTERNAL, "segment walk"};
            return internal;
        }
        if (error.kind != MVDZ_OK) {
            return error;
        }
        is_coded = range_len + 1 < len;
    }
    uint32_t coded_len = (uint32_t)(is_coded ? range_len + 1 : len);
    uint8_t *fields = buffers->block + LEN_FIELD_SIZE;
    uint8_t *coded = fields + SEGMENT_FIELDS_SIZE;
    put_le_uint32(buffers->block, coded_len);
    put_le_uint32(fields, (uint32_t)len);
    put_le_uint32(fields + 4, next.duration_ms);
    put_le_uint32(fields + 8, crc32_update(&buffers->crc32, 0, next.raw, len));
    if (is_coded) {
        coded[0] = next.mode;
    } else {
        memcpy(coded, next.raw, len);
    }
    mvdz_error error = decode_segment(buffers->decoded, (uint32_t)len, coded, coded_len,
                                      buffers->state, &buffers->coder);
    if (error.kind != MVDZ_OK || memcmp(buffers->decoded, next.raw, len) != 0) {
        mvdz_error internal = {MVDZ_INTERNAL, "segment self-check"};
        return internal;
    }
    return ok();
}

/* Walks a copy of the segment, the range bytes going after the mode byte. */
static mvdz_error encode_walk(encoder *buffers, segment next, size_t *range_len) {
    enum { RANGE_OFFSET = LEN_FIELD_SIZE + SEGMENT_FIELDS_SIZE + 1 };
    memcpy(buffers->walked, next.raw, next.raw_len);
    range_coder_start_encode(&buffers->coder, buffers->block + RANGE_OFFSET, MAX_RAW_LEN - 1);
    mvdz_error error =
        walk(buffers->state, buffers->walked, next.raw_len, next.mode, &buffers->coder);
    if (error.kind == MVDZ_OK) {
        error = range_coder_finish(&buffers->coder);
    }
    if (error.kind == MVDZ_OK) {
        *range_len = buffers->coder.interval.output_len;
    }
    return error;
}

/* Whether RESYNC_FRAME_COUNT whole frames start at source, by the length rules alone. */
static bool has_frames(const uint8_t *source, size_t source_len) {
    size_t position = 0;
    for (uint32_t index = 0; index < RESYNC_FRAME_COUNT; index++) {
        size_t len;
        if (!frame_len(source + position, source_len - position, &len)) {
            return false;
        }
        position += len;
    }
    return true;
}
