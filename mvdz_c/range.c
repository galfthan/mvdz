/* One adaptive range stream per segment, FORMAT.md 4. The same code runs in both directions:
 * encoding takes each symbol from source, decoding ignores source and returns the symbol read. */

/* Model families, never serialized: the order is free. */
typedef enum field {
    FIELD_TIME,
    FIELD_TYPE,
    FIELD_LENGTH,
    FIELD_MASK,
    FIELD_COMMAND,
    FIELD_PLAYER,
    FIELD_FLAGS,
    FIELD_FRAME,
    FIELD_PLAYER_ORIGIN,
    FIELD_PLAYER_ANGLE,
    FIELD_HEADER,
    FIELD_GAP,
    FIELD_BITS,
    FIELD_MORE,
    FIELD_ENTITY_FRAME,
    FIELD_ENTITY_ORIGIN,
    FIELD_ENTITY_ANGLE,
    FIELD_STAT_INDEX,
    FIELD_STAT_VALUE,
    FIELD_CHANNEL,
    FIELD_SOUND,
    FIELD_SOUND_ORIGIN,
    FIELD_EFFECT,
    FIELD_TEMP_ORIGIN,
    FIELD_USER,
    FIELD_USER_BYTE,
    FIELD_USER_ANGLE,
    FIELD_UPDATE_TIME,
    FIELD_UPDATE_INDEX,
    FIELD_UPDATE_EXTRA,
    FIELD_UPDATE_FIELDS,
    FIELD_UPDATE_BYTE,
    FIELD_SPEED,
    FIELD_PLAIN,
    FIELD_COUNT
} field;

enum {
    /* The rows of a track field: (2 * 16 + 15) * 24 + 23 + 1. */
    AXIS_CONTEXT_COUNT = 1152,
    /* The rows of the plain field: the two previous plain bytes. */
    PLAIN_CONTEXT_COUNT = 1 << 16,
    MIN_WIDTH = 1 << 24
};

/* A row's entries are in range_coder.entries: each is the byte below its frequency. */
typedef struct row {
    uint32_t total;
    uint32_t start;
    uint16_t len;
    uint16_t capacity;
} row;

/* The coder state of FORMAT.md 4.1: value is the encoder's low word, or the decoder's offset
 * from low. The encoder counts output past output_capacity without keeping it: such a segment
 * is stored anyway. */
typedef struct interval {
    bool is_encode;
    const uint8_t *input;
    size_t input_len;
    uint8_t *output;
    size_t output_len;
    size_t output_capacity;
    uint32_t value;
    uint32_t width;
} interval;

typedef struct range_coder {
    row *rows; /* of all fields, field by field */
    uint32_t row_offsets[FIELD_COUNT];
    uint32_t row_total;
    row fallback[FIELD_COUNT];
    uint32_t *entries;
    size_t entry_len;
    size_t entry_capacity;
    interval interval;
} range_coder;

static void range_coder_reset(range_coder *coder);
static mvdz_error range_coder_symbol(range_coder *coder, field field_id, uint32_t context,
                                     uint8_t source, uint8_t *symbol);
static uint32_t context_count(field field_id);
static mvdz_error row_code(row *current, range_coder *coder, uint8_t source, bool *is_hit,
                           uint8_t *symbol);
static mvdz_error row_add(row *current, range_coder *coder, uint8_t symbol);
static mvdz_error interval_bits(interval *state, uint32_t count, uint32_t source, uint32_t *bits);
static mvdz_error interval_narrow(interval *state, uint32_t offset, uint32_t width);
static void interval_carry(interval *state);
static void interval_push(interval *state, uint8_t byte);

static mvdz_error new_range_coder(range_coder *coder) {
    memset(coder, 0, sizeof *coder);
    for (uint32_t field_id = 0; field_id < FIELD_COUNT; field_id++) {
        coder->row_offsets[field_id] = coder->row_total;
        coder->row_total += context_count((field)field_id);
    }
    coder->rows = allocate(coder->row_total * sizeof *coder->rows);
    return coder->rows != NULL ? ok() : out_of_memory();
}

static void free_range_coder(range_coder *coder) {
    free(coder->rows);
    free(coder->entries);
}

/* Empties the models and starts decoding body, FORMAT.md 4.1. */
static mvdz_error range_coder_start(range_coder *coder, const uint8_t *body, size_t body_len) {
    if (body_len < 4) {
        return corrupt("range state");
    }
    range_coder_reset(coder);
    coder->interval.value = (uint32_t)body[0] << 24 | (uint32_t)body[1] << 16 |
                            (uint32_t)body[2] << 8 | (uint32_t)body[3];
    coder->interval.width = UINT32_MAX;
    coder->interval.input = body + 4;
    coder->interval.input_len = body_len - 4;
    return ok();
}

/* Empties the models and starts encoding into output. */
static void range_coder_start_encode(range_coder *coder, uint8_t *output, size_t output_capacity) {
    range_coder_reset(coder);
    coder->interval.is_encode = true;
    coder->interval.output = output;
    coder->interval.output_capacity = output_capacity;
    coder->interval.width = UINT32_MAX;
}

/* Ends the encoder's range bytes with its low word, or checks the decoder's end. */
static mvdz_error range_coder_finish(range_coder *coder) {
    interval *state = &coder->interval;
    if (state->is_encode) {
        for (uint32_t shift = 32; shift != 0; shift -= 8) {
            interval_push(state, (uint8_t)(state->value >> (shift - 8)));
        }
        return ok();
    }
    if (state->value != 0 || state->input_len != 0) {
        return corrupt("range end");
    }
    return ok();
}

static void range_coder_reset(range_coder *coder) {
    memset(coder->rows, 0, coder->row_total * sizeof *coder->rows);
    memset(coder->fallback, 0, sizeof coder->fallback);
    coder->entry_len = 0;
    memset(&coder->interval, 0, sizeof coder->interval);
}

/* FORMAT.md 4.3 */
static mvdz_error range_coder_residual(range_coder *coder, field field_id, uint32_t context,
                                       int32_t source, int32_t *residual) {
    uint32_t source_magnitude = magnitude(source);
    uint8_t symbol;
    mvdz_error error =
        range_coder_symbol(coder, field_id, context, (uint8_t)bucket(source), &symbol);
    if (error.kind != MVDZ_OK) {
        return error;
    }
    if (symbol > 64) {
        return corrupt("residual bucket");
    }
    if (symbol == 0) {
        *residual = 0;
        return ok();
    }
    uint32_t exponent = (symbol - 1u) / 2;
    uint32_t value;
    error =
        interval_bits(&coder->interval, exponent < 16 ? exponent : 16, source_magnitude, &value);
    if (error.kind == MVDZ_OK && exponent > 16) {
        uint32_t high = 0;
        error = interval_bits(&coder->interval, exponent - 16, source_magnitude >> 16, &high);
        value |= high << 16;
    }
    if (error.kind != MVDZ_OK) {
        return error;
    }
    if (exponent == 31 && (symbol != 64 || value != 0)) {
        return corrupt("residual magnitude");
    }
    uint32_t bits = value | UINT32_C(1) << exponent;
    *residual = (int32_t)((symbol & 1) != 0 ? bits : 0 - bits);
    return ok();
}

/* FORMAT.md 4.2: the context row, the field's fallback row, then eight bits. */
static mvdz_error range_coder_symbol(range_coder *coder, field field_id, uint32_t context,
                                     uint8_t source, uint8_t *symbol) {
    if (context >= context_count(field_id)) {
        return corrupt("context");
    }
    row *current = &coder->rows[coder->row_offsets[field_id] + context];
    bool is_hit;
    uint8_t found;
    mvdz_error error = row_code(current, coder, source, &is_hit, &found);
    if (error.kind != MVDZ_OK) {
        return error;
    }
    if (is_hit) {
        *symbol = found;
        return ok();
    }
    row *fallback = &coder->fallback[field_id];
    error = row_code(fallback, coder, source, &is_hit, &found);
    if (error.kind == MVDZ_OK && !is_hit) {
        uint32_t bits;
        error = interval_bits(&coder->interval, 8, source, &bits);
        found = (uint8_t)bits;
        if (error.kind == MVDZ_OK) {
            error = row_add(fallback, coder, found);
        }
    }
    if (error.kind == MVDZ_OK) {
        error = row_add(current, coder, found);
    }
    if (error.kind == MVDZ_OK) {
        *symbol = found;
    }
    return error;
}

/* FORMAT.md 4.2: each field has a row per context the walk can form. */
static uint32_t context_count(field field_id) {
    static const uint32_t counts[FIELD_COUNT] = {
        [FIELD_TIME] = 4096,
        [FIELD_TYPE] = 512,
        [FIELD_LENGTH] = 3,
        [FIELD_MASK] = 4,
        [FIELD_COMMAND] = 4096,
        [FIELD_PLAYER] = 256,
        [FIELD_FLAGS] = 512,
        [FIELD_FRAME] = 2048,
        [FIELD_PLAYER_ORIGIN] = AXIS_CONTEXT_COUNT,
        [FIELD_PLAYER_ANGLE] = AXIS_CONTEXT_COUNT,
        [FIELD_HEADER] = 1,
        [FIELD_GAP] = 256,
        [FIELD_BITS] = 256,
        [FIELD_MORE] = 258,
        [FIELD_ENTITY_FRAME] = 1,
        [FIELD_ENTITY_ORIGIN] = AXIS_CONTEXT_COUNT,
        [FIELD_ENTITY_ANGLE] = AXIS_CONTEXT_COUNT,
        [FIELD_STAT_INDEX] = 1,
        [FIELD_STAT_VALUE] = 256,
        [FIELD_CHANNEL] = 4,
        [FIELD_SOUND] = 8,
        [FIELD_SOUND_ORIGIN] = 256,
        [FIELD_EFFECT] = 1,
        [FIELD_TEMP_ORIGIN] = 15,
        [FIELD_USER] = 1024,
        [FIELD_USER_BYTE] = 2560,
        [FIELD_USER_ANGLE] = AXIS_CONTEXT_COUNT,
        [FIELD_UPDATE_TIME] = 16 * 24,
        [FIELD_UPDATE_INDEX] = 4,
        [FIELD_UPDATE_EXTRA] = 4,
        [FIELD_UPDATE_FIELDS] = 1024,
        [FIELD_UPDATE_BYTE] = 2560,
        [FIELD_SPEED] = AXIS_CONTEXT_COUNT,
        [FIELD_PLAIN] = PLAIN_CONTEXT_COUNT,
    };
    return counts[field_id];
}

static mvdz_error row_code(row *current, range_coder *coder, uint8_t source, bool *is_hit,
                           uint8_t *symbol) {
    if (current->total == 0) {
        *is_hit = false;
        return ok();
    }
    interval *state = &coder->interval;
    uint32_t unit = state->width / current->total;
    uint32_t *entries = coder->entries + current->start;
    uint32_t start = 0;
    for (uint32_t index = 0; index < current->len; index++) {
        uint32_t frequency = entries[index] >> 8;
        uint32_t end = start + frequency;
        bool is_found =
            state->is_encode ? (uint8_t)entries[index] == source : state->value < unit * end;
        if (is_found) {
            mvdz_error error = interval_narrow(state, unit * start, unit * frequency);
            if (error.kind != MVDZ_OK) {
                return error;
            }
            entries[index] += 2 << 8;
            current->total += 2;
            *symbol = (uint8_t)entries[index];
            *is_hit = true;
            return ok();
        }
        start = end;
    }
    mvdz_error error = interval_narrow(state, unit * start, unit * (current->total - start));
    if (error.kind == MVDZ_OK) {
        *is_hit = false;
    }
    return error;
}

static mvdz_error row_add(row *current, range_coder *coder, uint8_t symbol) {
    for (uint32_t index = 0; index < current->len; index++) {
        if ((uint8_t)coder->entries[current->start + index] == symbol) {
            return corrupt("duplicate symbol");
        }
    }
    if (current->len == current->capacity) {
        size_t capacity = current->capacity != 0 ? 2u * current->capacity : 2;
        if (coder->entry_capacity - coder->entry_len < capacity) {
            size_t entry_capacity = 2 * coder->entry_capacity + capacity;
            if (entry_capacity > SIZE_MAX / sizeof *coder->entries) {
                return out_of_memory();
            }
            uint32_t *grown = realloc(coder->entries, entry_capacity * sizeof *coder->entries);
            if (grown == NULL) {
                return out_of_memory();
            }
            coder->entries = grown;
            coder->entry_capacity = entry_capacity;
        }
        if (current->len != 0) {
            memcpy(coder->entries + coder->entry_len, coder->entries + current->start,
                   current->len * sizeof *coder->entries);
        }
        current->start = (uint32_t)coder->entry_len;
        current->capacity = (uint16_t)capacity;
        coder->entry_len += capacity;
    }
    coder->entries[current->start + current->len] = (uint32_t)symbol | 1u << 8;
    current->len++;
    current->total += 2;
    return ok();
}

/* bits(count) of FORMAT.md 4.1: count is at most 16. The encoder codes the low bits of source. */
static mvdz_error interval_bits(interval *state, uint32_t count, uint32_t source, uint32_t *bits) {
    uint32_t unit = state->width >> count;
    uint32_t value = state->is_encode ? source & ((UINT32_C(1) << count) - 1) : state->value / unit;
    if (value >= UINT32_C(1) << count) {
        return corrupt("range bits");
    }
    mvdz_error error = interval_narrow(state, unit * value, unit);
    if (error.kind == MVDZ_OK) {
        *bits = value;
    }
    return error;
}

static mvdz_error interval_narrow(interval *state, uint32_t offset, uint32_t width) {
    if (state->is_encode) {
        uint32_t low = state->value + offset;
        if (low < offset) {
            interval_carry(state);
        }
        state->value = low;
    } else {
        state->value -= offset;
        if (state->value >= width) {
            return corrupt("range interval");
        }
    }
    state->width = width;
    while (state->width < MIN_WIDTH) {
        if (state->is_encode) {
            interval_push(state, (uint8_t)(state->value >> 24));
            state->value <<= 8;
            state->width <<= 8;
            continue;
        }
        if (state->input_len == 0) {
            return corrupt("range input");
        }
        state->value = state->value << 8 | *state->input;
        state->input++;
        state->input_len--;
        state->width <<= 8;
    }
    return ok();
}

/* Adds the carry of the low word to the output bytes. Output past the capacity is useless. */
static void interval_carry(interval *state) {
    if (state->output_len > state->output_capacity) {
        return;
    }
    for (size_t index = state->output_len; index-- > 0;) {
        state->output[index]++;
        if (state->output[index] != 0) {
            return;
        }
    }
}

static void interval_push(interval *state, uint8_t byte) {
    if (state->output_len < state->output_capacity) {
        state->output[state->output_len] = byte;
    }
    state->output_len++;
}
