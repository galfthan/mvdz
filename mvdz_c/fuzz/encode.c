/* libFuzzer target: any input encodes, and the file decodes back to it. */
#include "../mvdz.h"

#include <stdbool.h>
#include <stdlib.h>
#include <string.h>

/* A file or a demo in memory: appended to by a write, read in order by a read. */
typedef struct bytes_buffer {
    uint8_t *data;
    size_t len;
    size_t position;
} bytes_buffer;

static ptrdiff_t read_bytes_from(void *context, uint8_t *buffer, size_t len) {
    bytes_buffer *input = context;
    size_t unread = input->len - input->position;
    size_t count = len < unread ? len : unread;
    if (count != 0) {
        memcpy(buffer, input->data + input->position, count);
    }
    input->position += count;
    return (ptrdiff_t)count;
}

static bool append_bytes(void *context, const uint8_t *bytes, size_t len) {
    bytes_buffer *output = context;
    uint8_t *data = realloc(output->data, output->len + len);
    if (data == NULL) {
        return false;
    }
    memcpy(data + output->len, bytes, len);
    output->data = data;
    output->len += len;
    return true;
}

int LLVMFuzzerTestOneInput(const uint8_t *demo, size_t demo_size) {
    bytes_buffer input = {(uint8_t *)demo, demo_size, 0};
    bytes_buffer file = {NULL, 0, 0};
    mvdz_error error = mvdz_encode(read_bytes_from, &input, append_bytes, &file);
    bytes_buffer decoded = {NULL, 0, 0};
    if (error.kind == MVDZ_OK) {
        error = mvdz_decode(read_bytes_from, &file, append_bytes, &decoded);
    }
    bool is_round_trip = error.kind == MVDZ_OK && decoded.len == demo_size &&
                         (demo_size == 0 || memcmp(decoded.data, demo, demo_size) == 0);
    free(decoded.data);
    free(file.data);
    if (!is_round_trip) {
        abort();
    }
    return 0;
}
