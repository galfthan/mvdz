/* Unit tests and the vectors of ../vectors. Includes the unity file to reach the
 * statics. Usage: test [VECTORS_DIRECTORY] */
#include "../mvdz.c"

#include <stdarg.h>
#include <stdio.h>
#include <time.h>

enum { MAX_LINE_LEN = 1024, HEX_SHA256_SIZE = 2 * SHA256_SIZE + 1 };

typedef struct file_bytes {
    uint8_t *data;
    size_t len;
} file_bytes;

/* The input of read_bytes_from: a file in memory, read in order. */
typedef struct bytes_input {
    const uint8_t *data;
    size_t len;
    size_t position;
    size_t max_read_len; /* 0: no limit */
} bytes_input;

static int failure_count;

static void test_crc32_check_value(void);
static void test_sha256(void);
static void test_bucket(void);
static void test_sign_extend(void);
static void test_grid_angles(void);
static void test_range_coder(void);
static void test_header(void);
static void test_vectors(const char *vectors_directory);
static void test_vector(const char *vectors_directory, char *line);
static void test_decode_stops(const char *vectors_directory);
static mvdz_error decode_whole(uint8_t **demo, size_t *demo_size, const uint8_t *file,
                               size_t file_len);
static void test_encode(const char *name, const uint8_t *demo, size_t demo_size,
                        const file_bytes *file);
static void test_encode_stops(void);
static void test_short_reads(const char *vectors_directory);
static void test_read_errors(void);
static void test_slow_row(const char *vectors_directory);
static ptrdiff_t read_failing(void *context, uint8_t *buffer, size_t len);
static ptrdiff_t read_too_much(void *context, uint8_t *buffer, size_t len);
static ptrdiff_t read_bytes_from(void *context, uint8_t *buffer, size_t len);
static bool collect_segment(void *context, const uint8_t *bytes, size_t len);
static bool refuse_segment(void *context, const uint8_t *bytes, size_t len);
static void expect(bool is_passing, const char *format, ...);
static file_bytes read_file(const char *directory, const char *name);
static void hex_sha256(const uint8_t *data, size_t len, char *hex);
static const char *kind_prefix(mvdz_error_kind kind);

int main(int argument_count, char **arguments) {
    const char *vectors_directory = argument_count > 1 ? arguments[1] : "../vectors";
    test_crc32_check_value();
    test_sha256();
    test_bucket();
    test_sign_extend();
    test_grid_angles();
    test_range_coder();
    test_header();
    test_vectors(vectors_directory);
    test_decode_stops(vectors_directory);
    test_encode_stops();
    test_short_reads(vectors_directory);
    test_read_errors();
    test_slow_row(vectors_directory);
    if (failure_count != 0) {
        printf("FAILED: %d\n", failure_count);
        return 1;
    }
    printf("ok\n");
    return 0;
}

/* FORMAT.md 1 */
static void test_crc32_check_value(void) {
    crc32_tables tables;
    new_crc32_tables(&tables);
    const uint8_t digits[] = "123456789";
    uint32_t whole = crc32_update(&tables, 0, digits, 9);
    uint32_t in_parts = crc32_update(&tables, crc32_update(&tables, 0, digits, 4), digits + 4, 5);
    expect(whole == 0xCBF43926, "crc32: got %#x", (unsigned)whole);
    expect(in_parts == whole, "crc32 in parts: got %#x", (unsigned)in_parts);
}

static void test_sha256(void) {
    /* FIPS 180-4 examples: one block, two blocks; then a rest that fills its block */
    static const struct {
        const char *message;
        const char *expected;
    } cases[] = {
        {"", "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"},
        {"abc", "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"},
        {"abcdbcdecdefdefgefghfghighijhijkijkljklmklmnlmnomnopnopq",
         "248d6a61d20638b8e5c026930c3e6039a33ce45964ff2167f6ecedd419db06c1"},
        {"0123456789012345678901234567890123456789012345678901234567890123",
         "9674d9e078535b7cec43284387a6ee39956188e735a85452b0050b55341cda56"},
    };
    for (size_t index = 0; index < sizeof cases / sizeof cases[0]; index++) {
        char hex[HEX_SHA256_SIZE];
        hex_sha256((const uint8_t *)cases[index].message, strlen(cases[index].message), hex);
        expect(strcmp(hex, cases[index].expected) == 0, "sha256(%s): got %s", cases[index].message,
               hex);
    }
}

/* FORMAT.md 4.3 */
static void test_bucket(void) {
    static const struct {
        int32_t value;
        uint32_t expected;
    } cases[] = {{0, 0}, {1, 1},  {-1, 2},         {2, 3},
                 {3, 3}, {-4, 6}, {INT32_MAX, 61}, {INT32_MIN, 64}};
    for (size_t index = 0; index < sizeof cases / sizeof cases[0]; index++) {
        uint32_t got = bucket(cases[index].value);
        expect(got == cases[index].expected, "bucket(%ld) = %u", (long)cases[index].value,
               (unsigned)got);
    }
}

static void test_sign_extend(void) {
    expect(sign_extend(0xffff, 16) == -1, "sign_extend(0xffff, 16)");
    expect(sign_extend(0x17fff, 16) == 32767, "sign_extend(0x17fff, 16)");
    expect(sign_extend(0x80, 8) == -128, "sign_extend(0x80, 8)");
    expect(sign_extend(UINT32_C(0x80000000), 32) == INT32_MIN, "sign_extend(2^31, 32)");
    expect(difference(1, 65535, 2) == 2, "difference(1, 65535, 2)");
}

/* FORMAT.md 7.4 */
static void test_grid_angles(void) {
    /* 0.0, 45/8192, 91 * 45/8192, 45.0, 90.0, 32767 * 45/8192, -180.0, -45/8192 */
    static const struct {
        uint16_t grid;
        uint32_t expected;
    } cases[] = {
        {0, 0},
        {1, 0x3bb40000},
        {91, 0x3efff000},
        {8192, 0x42340000},
        {16384, 0x42b40000},
        {32767, 0x4333fe98},
        {0x8000, 0xc3340000},
        {0xffff, 0xbbb40000},
    };
    for (size_t index = 0; index < sizeof cases / sizeof cases[0]; index++) {
        uint32_t bits = grid_to_f32_bits(cases[index].grid);
        expect(bits == cases[index].expected, "grid_to_f32_bits(%u) = %#x, want %#x",
               (unsigned)cases[index].grid, (unsigned)bits, (unsigned)cases[index].expected);
        uint16_t grid = 0;
        expect(grid_from_f32_bits(bits, &grid) && grid == cases[index].grid,
               "grid_from_f32_bits(%#x) = %u", (unsigned)bits, (unsigned)grid);
    }
    /* -0.0, 1.0, NaN and +180 are off the grid */
    static const uint32_t off_grid[] = {0x80000000, 0x3f800000, 0x7fc00000, 0x43340000};
    for (size_t index = 0; index < sizeof off_grid / sizeof off_grid[0]; index++) {
        uint16_t grid;
        expect(!grid_from_f32_bits(off_grid[index], &grid), "grid_from_f32_bits(%#x)",
               (unsigned)off_grid[index]);
    }
}

/* FORMAT.md 4: an empty row escapes to eight bits; the byte is then a hit. */
static void test_range_coder(void) {
    static const uint8_t zeros[5] = {0, 0, 0, 0, 0};
    range_coder coder;
    mvdz_error error = new_range_coder(&coder);
    expect(error.kind == MVDZ_OK, "new_range_coder");
    if (error.kind != MVDZ_OK) {
        free_range_coder(&coder);
        return;
    }
    uint8_t first = 1;
    uint8_t second = 1;
    error = range_coder_start(&coder, zeros, 3);
    expect(error.kind == MVDZ_CORRUPT && strcmp(error.message, "range state") == 0,
           "three state bytes");
    error = range_coder_start(&coder, zeros, 4);
    error = range_coder_symbol(&coder, FIELD_TIME, 0, 0, &first);
    expect(error.kind == MVDZ_CORRUPT && strcmp(error.message, "range input") == 0,
           "a missing byte: %s", error.message != NULL ? error.message : "ok");
    range_coder_start(&coder, zeros, 5);
    error = range_coder_symbol(&coder, FIELD_TIME, 0, 0, &first);
    if (error.kind == MVDZ_OK) {
        error = range_coder_symbol(&coder, FIELD_TIME, 0, 0, &second);
    }
    if (error.kind == MVDZ_OK) {
        error = range_coder_finish(&coder);
    }
    expect(error.kind == MVDZ_OK && first == 0 && second == 0, "zeros decode to zeros");
    error = row_add(&coder.fallback[FIELD_TIME], &coder, 0);
    expect(error.kind == MVDZ_CORRUPT && strcmp(error.message, "duplicate symbol") == 0,
           "a byte twice in a row");
    free_range_coder(&coder);
}

/* FORMAT.md 2 and 8 */
static void test_header(void) {
    static const struct {
        const char *file;
        size_t len;
        mvdz_error_kind kind;
    } cases[] = {
        {"", 0, MVDZ_NOT_MVDZ},
        {"MVD", 3, MVDZ_NOT_MVDZ},
        {"MVDX\x01\x00\x00\x00", 8, MVDZ_NOT_MVDZ},
        {"\x1f\x8b\x08\x00", 4, MVDZ_NOT_MVDZ},
        {"MVDZ", 4, MVDZ_CORRUPT},
        {"MVDZ\x01\x00\x00", 7, MVDZ_CORRUPT},
        {"MVDZ\x02\x00\x00\x00", 8, MVDZ_UNSUPPORTED_VERSION},
        {"MVDZ\x01\x00\x00\x01", 8, MVDZ_UNSUPPORTED_VERSION},
        {"MVDZ\x01\x00\x00\x00", 8, MVDZ_CORRUPT},
    };
    for (size_t index = 0; index < sizeof cases / sizeof cases[0]; index++) {
        uint8_t *demo;
        size_t demo_size;
        mvdz_error error =
            decode_whole(&demo, &demo_size, (const uint8_t *)cases[index].file, cases[index].len);
        expect(error.kind == cases[index].kind && demo == NULL, "header case %d: kind %d",
               (int)index, (int)error.kind);
    }
}

/* Valid files must decode to the SHA-256 of the manifest; hostile files must be
 * refused with its message. */
static void test_vectors(const char *vectors_directory) {
    file_bytes manifest = read_file(vectors_directory, "MANIFEST.tsv");
    int vector_count = 0;
    size_t line_start = 0;
    for (size_t position = 0; position < manifest.len; position++) {
        if (manifest.data[position] != '\n') {
            continue;
        }
        size_t line_len = position - line_start;
        char line[MAX_LINE_LEN];
        bool is_vector = line_len != 0 && manifest.data[line_start] != '#';
        if (is_vector && line_len < MAX_LINE_LEN) {
            memcpy(line, manifest.data + line_start, line_len);
            line[line_len] = '\0';
            test_vector(vectors_directory, line);
            vector_count++;
        }
        line_start = position + 1;
    }
    expect(vector_count >= 40, "vectors: only %d in the manifest", vector_count);
    free(manifest.data);
}

/* line: file, decoded_sha256 or "error: <message>", decoded_size, how it was made. */
static void test_vector(const char *vectors_directory, char *line) {
    char *name = strtok(line, "\t");
    char *outcome = strtok(NULL, "\t");
    char *size_column = strtok(NULL, "\t");
    if (size_column == NULL) {
        expect(false, "manifest line of %s", name != NULL ? name : "?");
        return;
    }
    file_bytes file = read_file(vectors_directory, name);
    uint8_t *demo;
    size_t demo_size;
    mvdz_error error = decode_whole(&demo, &demo_size, file.data, file.len);

    static const char error_prefix[] = "error: ";
    bool is_hostile = strncmp(outcome, error_prefix, strlen(error_prefix)) == 0;
    if (is_hostile) {
        char message[MAX_LINE_LEN] = "ok";
        if (error.kind != MVDZ_OK) {
            snprintf(message, sizeof message, "%s%s", kind_prefix(error.kind), error.message);
        }
        expect(strcmp(message, outcome + strlen(error_prefix)) == 0 && demo == NULL,
               "%s: got %s, want %s", name, message, outcome);
    } else if (error.kind != MVDZ_OK) {
        expect(false, "%s: %s%s", name, kind_prefix(error.kind), error.message);
    } else {
        char hex[HEX_SHA256_SIZE];
        hex_sha256(demo, demo_size, hex);
        bool is_equal = demo_size == strtoul(size_column, NULL, 10) && strcmp(hex, outcome) == 0;
        expect(is_equal, "%s: got %lu bytes with SHA-256 %s, want %s bytes with %s", name,
               (unsigned long)demo_size, hex, size_column, outcome);
        test_encode(name, demo, demo_size, &file);
    }
    free(demo);
    free(file.data);
}

static void test_decode_stops(const char *vectors_directory) {
    file_bytes file = read_file(vectors_directory, "duel.normal.mvdz");
    int call_count = 0;
    bytes_input input = {file.data, file.len, 0, 0};
    mvdz_error error = mvdz_decode(read_bytes_from, &input, refuse_segment, &call_count);
    expect(error.kind == MVDZ_STOPPED && call_count == 1, "stop: kind %d after %d calls",
           (int)error.kind, call_count);
    free(file.data);
}

/* The demo encodes to the vector, but for the hand-made one, and decodes back. */
static void test_encode(const char *name, const uint8_t *demo, size_t demo_size,
                        const file_bytes *file) {
    file_bytes encoded = {NULL, 0};
    bytes_input input = {demo, demo_size, 0, 0};
    mvdz_error error = mvdz_encode(read_bytes_from, &input, collect_segment, &encoded);
    expect(error.kind == MVDZ_OK, "%s: encode: %s", name, error.message);
    bool is_hand_made = strstr(name, ".normal.") == NULL;
    bool is_equal = encoded.len == file->len && memcmp(encoded.data, file->data, file->len) == 0;
    expect(is_hand_made || is_equal, "%s: encoded to %lu bytes, not the %lu of the vector", name,
           (unsigned long)encoded.len, (unsigned long)file->len);
    uint8_t *decoded;
    size_t decoded_size;
    error = decode_whole(&decoded, &decoded_size, encoded.data, encoded.len);
    bool is_round_trip = error.kind == MVDZ_OK && decoded_size == demo_size &&
                         (demo_size == 0 || memcmp(decoded, demo, demo_size) == 0);
    expect(is_round_trip, "%s: encoded file does not decode back", name);
    free(decoded);
    free(encoded.data);
}

static void test_encode_stops(void) {
    static const uint8_t demo[10] = {0, 2};
    int call_count = 0;
    bytes_input input = {demo, sizeof demo, 0, 0};
    mvdz_error error = mvdz_encode(read_bytes_from, &input, refuse_segment, &call_count);
    expect(error.kind == MVDZ_STOPPED && call_count == 1, "encode stop: kind %d after %d calls",
           (int)error.kind, call_count);
}

/* Reads of a few bytes give the same demo and file as whole reads. */
static void test_short_reads(const char *vectors_directory) {
    file_bytes file = read_file(vectors_directory, "duel.normal.mvdz");
    file_bytes demo = {NULL, 0};
    bytes_input input = {file.data, file.len, 0, 7};
    mvdz_error error = mvdz_decode(read_bytes_from, &input, collect_segment, &demo);
    expect(error.kind == MVDZ_OK && demo.len == 2027927, "short reads: decoded %lu bytes, %s",
           (unsigned long)demo.len, error.message);
    file_bytes encoded = {NULL, 0};
    bytes_input demo_input = {demo.data, demo.len, 0, 1000};
    error = mvdz_encode(read_bytes_from, &demo_input, collect_segment, &encoded);
    bool is_equal = encoded.len == file.len && memcmp(encoded.data, file.data, file.len) == 0;
    expect(error.kind == MVDZ_OK && is_equal, "short reads: encoded %lu bytes, %s",
           (unsigned long)encoded.len, error.message);
    free(encoded.data);
    free(demo.data);
    free(file.data);
}

static void test_read_errors(void) {
    mvdz_read reads[2] = {read_failing, read_too_much};
    for (uint32_t index = 0; index < 2; index++) {
        file_bytes output = {NULL, 0};
        mvdz_error decoded = mvdz_decode(reads[index], NULL, collect_segment, &output);
        mvdz_error encoded = mvdz_encode(reads[index], NULL, collect_segment, &output);
        expect(decoded.kind == MVDZ_IO && encoded.kind == MVDZ_IO, "read %u: kinds %d and %d",
               (unsigned)index, (int)decoded.kind, (int)encoded.kind);
        free(output.data);
    }
}

/* The format bounds work per segment only: a generous bound catches a quadratic decoder. */
static void test_slow_row(const char *vectors_directory) {
    file_bytes file = read_file(vectors_directory, "slow-row.normal.mvdz");
    clock_t start = clock();
    uint8_t *demo;
    size_t demo_size;
    mvdz_error error = decode_whole(&demo, &demo_size, file.data, file.len);
    double seconds = (double)(clock() - start) / CLOCKS_PER_SEC;
    expect(error.kind == MVDZ_OK && demo_size == MAX_RAW_LEN && seconds < 10,
           "slow row: %lu bytes in %.1f s", (unsigned long)demo_size, seconds);
    free(demo);
    free(file.data);
}

/* The demo as one buffer, freed with free(); NULL after an error. */
static mvdz_error decode_whole(uint8_t **demo, size_t *demo_size, const uint8_t *file,
                               size_t file_len) {
    file_bytes collected = {NULL, 0};
    bytes_input input = {file, file_len, 0, 0};
    mvdz_error error = mvdz_decode(read_bytes_from, &input, collect_segment, &collected);
    if (error.kind != MVDZ_OK) {
        free(collected.data);
        collected.data = NULL;
        collected.len = 0;
    }
    *demo = collected.data;
    *demo_size = collected.len;
    return error;
}

static ptrdiff_t read_bytes_from(void *context, uint8_t *buffer, size_t len) {
    bytes_input *input = context;
    size_t unread = input->len - input->position;
    size_t count = len < unread ? len : unread;
    if (input->max_read_len != 0 && count > input->max_read_len) {
        count = input->max_read_len;
    }
    if (count != 0) {
        memcpy(buffer, input->data + input->position, count);
    }
    input->position += count;
    return (ptrdiff_t)count;
}

static ptrdiff_t read_failing(void *context, uint8_t *buffer, size_t len) {
    (void)context;
    (void)buffer;
    (void)len;
    return -1;
}

static ptrdiff_t read_too_much(void *context, uint8_t *buffer, size_t len) {
    (void)context;
    memset(buffer, 0, len);
    return (ptrdiff_t)len + 1;
}

static bool collect_segment(void *context, const uint8_t *bytes, size_t len) {
    file_bytes *collected = context;
    uint8_t *data = realloc(collected->data, collected->len + len);
    if (data == NULL) {
        return false;
    }
    memcpy(data + collected->len, bytes, len);
    collected->data = data;
    collected->len += len;
    return true;
}

static bool refuse_segment(void *context, const uint8_t *bytes, size_t len) {
    int *call_count = context;
    (*call_count)++;
    (void)bytes;
    (void)len;
    return false;
}

static void expect(bool is_passing, const char *format, ...) {
    if (is_passing) {
        return;
    }
    failure_count++;
    va_list arguments;
    va_start(arguments, format);
    vprintf(format, arguments);
    va_end(arguments);
    printf("\n");
}

/* Exits if the file cannot be read. */
static file_bytes read_file(const char *directory, const char *name) {
    enum { CHUNK_LEN = 1 << 16 };
    char path[MAX_LINE_LEN];
    snprintf(path, sizeof path, "%s/%s", directory, name);
    FILE *stream = fopen(path, "rb");
    if (stream == NULL) {
        printf("cannot open %s\n", path);
        exit(1);
    }
    file_bytes file = {NULL, 0};
    for (;;) {
        uint8_t *data = realloc(file.data, file.len + CHUNK_LEN);
        if (data == NULL) {
            printf("out of memory\n");
            exit(1);
        }
        file.data = data;
        size_t count = fread(file.data + file.len, 1, CHUNK_LEN, stream);
        file.len += count;
        if (count < CHUNK_LEN) {
            break;
        }
    }
    fclose(stream);
    return file;
}

static void hex_sha256(const uint8_t *data, size_t len, char *hex) {
    uint8_t digest[SHA256_SIZE];
    sha256_hash hash;
    sha256_start(&hash);
    if (len != 0) { /* data is NULL for an empty demo */
        sha256_update(&hash, data, len / 3);
        sha256_update(&hash, data + len / 3, len - len / 3);
    }
    sha256_finish(&hash, digest);
    for (uint32_t index = 0; index < SHA256_SIZE; index++) {
        snprintf(hex + 2 * index, 3, "%02x", (unsigned)digest[index]);
    }
}

static const char *kind_prefix(mvdz_error_kind kind) {
    switch (kind) {
    case MVDZ_CORRUPT:
        return "corrupt: ";
    case MVDZ_MEMORY_LIMIT:
        return "memory limit: ";
    default:
        return "";
    }
}
