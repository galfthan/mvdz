/* The walk, FORMAT.md 5 to 7, in both directions: encoding reads the symbols from the segment,
 * decoding fills the segment from the range stream. */

enum {
    HIDDEN_KIND = 7,
    SVC_STAT_UPDATE = 3,
    SVC_SOUND = 6,
    SVC_TEMP_ENTITY = 23,
    SVC_PLAYER_INFO = 42,
    SVC_PACKET_ENTITIES = 47,
    SVC_DELTA_PACKET_ENTITIES = 48,
    SVC_ENTITY_UPDATES = 86,
    UPDATE_COUNT = 2048,
    USERCMD_HEADER_SIZE = 6,
    USERCMD_SIZE = 29,
    MAX_TEMP_ENTITY_EFFECT = 13,
    /* model, skin, effects, weapon frame: plain bytes after the axes */
    PLAYER_EXTRA_FLAGS = 1 << 6 | 1 << 7 | 1 << 10 | 1 << 11,
    MAX_INTERVAL = 32767
};

enum {
    UPDATE_HEAD_NUMBER = (1 << 14) - 1,
    UPDATE_HEAD_IS_LONG = 1 << 14,
    UPDATE_HEAD_IS_REMOVAL = 1 << 15
};

enum {
    UPDATE_FIELD_FRAME = 1 << 0,
    UPDATE_FIELD_ORIGIN_XY = 1 << 1,
    UPDATE_FIELD_ORIGIN_Z = 1 << 2,
    UPDATE_FIELD_ANGLES_XZ = 1 << 3,
    UPDATE_FIELD_ANGLE_Y = 1 << 4,
    UPDATE_FIELD_EFFECTS = 1 << 5,
    UPDATE_FIELD_PREDICTION = 1 << 6,
    UPDATE_FIELD_WIDE_INDICES = 1 << 9,
    UPDATE_FIELD_MODEL = 1 << 10,
    UPDATE_FIELD_SKIN = 1 << 11,
    UPDATE_FIELD_COLOR_MAP = 1 << 12,
    UPDATE_FIELD_SOLID = 1 << 13,
    UPDATE_FIELD_FLAGS = 1 << 14,
    UPDATE_FIELD_ALPHA = 1 << 16,
    UPDATE_FIELD_SCALE = 1 << 17,
    UPDATE_FIELD_BONES = 1 << 18,
    UPDATE_FIELD_DRAW_FLAGS = 1 << 19,
    UPDATE_FIELD_TAG = 1 << 20,
    UPDATE_FIELD_LIGHT = 1 << 21,
    UPDATE_FIELD_TRAIL = 1 << 22,
    UPDATE_FIELD_COLOR_MOD = 1 << 24,
    UPDATE_FIELD_GLOW = 1 << 25,
    UPDATE_FIELD_FATNESS = 1 << 26,
    UPDATE_FIELD_MODEL_2 = 1 << 27,
    UPDATE_FIELD_GRAVITY = 1 << 28,
    UPDATE_FIELD_WIDE_EFFECTS = 1 << 29,
    UPDATE_FIELD_ONE_BYTE =
        UPDATE_FIELD_COLOR_MAP | UPDATE_FIELD_FLAGS | UPDATE_FIELD_ALPHA | UPDATE_FIELD_SCALE
};

/* bone data and two bits without a layout */
static const uint32_t UPDATE_FIELD_UNSIZED =
    UPDATE_FIELD_BONES | UINT32_C(1) << 30 | UINT32_C(1) << 31;

enum {
    PREDICTION_FLAG_MOVES = (1 << 3) - 1,
    PREDICTION_FLAG_MOVE_TYPE = 1 << 3,
    PREDICTION_FLAG_SPEED_XY = 1 << 4,
    PREDICTION_FLAG_SPEED_Z = 1 << 5,
    PREDICTION_FLAG_MSEC = 1 << 6,
    PREDICTION_FLAG_WEAPON_FRAME = 1 << 7
};

/* The index in update.bytes after the two bytes of each of the three moves. */
enum { UPDATE_BYTE_FLAGS = 6, UPDATE_BYTE_MOVE_TYPE, UPDATE_BYTE_MSEC, UPDATE_BYTE_WEAPON_FRAME };

typedef struct track {
    uint32_t last;
    int32_t velocity;
    int32_t residual;
} track;

typedef struct player {
    uint8_t flags[2];
    uint8_t frame;
    uint32_t age;
    int32_t time;
    int32_t interval;
    track tracks[6];
} player;

typedef struct entity {
    uint8_t frame;
    track tracks[6];
} entity;

typedef struct user {
    uint8_t fields[10];
    track angles[3];
} user;

typedef struct update {
    uint8_t fields[4];
    uint8_t frame;
    uint8_t bytes[UPDATE_BYTE_WEAPON_FRAME + 1];
    track tracks[6];
    track speeds[3];
} update;

typedef struct updates {
    update slots[UPDATE_COUNT];
    uint8_t follower[UPDATE_COUNT + 1];
    track time;
} updates;

/* The walk state of one segment: zero at its start. updates is last: it is zeroed and used
 * only with has_updates. */
typedef struct walker {
    uint8_t *raw;
    size_t raw_len;
    size_t position;
    range_coder *coder;
    bool is_encode;
    bool has_updates;
    uint32_t coord_size;
    uint32_t angle_size;
    int32_t time;
    uint32_t first[8];
    player players[256];
    entity entities[512];
    user users[256];
    uint8_t stats[32][256];
    uint8_t follower[513];
    uint8_t bits_history[256];
    uint8_t last_player;
    uint32_t last_user;
    uint8_t last_header;
    uint16_t history;
    uint32_t point[3];
    updates updates;
} walker;

static mvdz_error walker_payload(walker *state, uint32_t kind, uint32_t target, size_t payload_end);
static mvdz_error walker_body(walker *state, uint8_t command, uint32_t target);
static mvdz_error walker_player(walker *state);
static mvdz_error walker_entities(walker *state);
static mvdz_error walker_sound(walker *state);
static mvdz_error walker_temp_entity(walker *state);
static mvdz_error walker_updates(walker *state);
static mvdz_error walker_update(walker *state, update *current, uint32_t number);
static mvdz_error walker_prediction(walker *state, update *current);
static mvdz_error walker_update_byte(walker *state, update *current, uint32_t index,
                                     uint8_t *value);
static mvdz_error walker_usercmd(walker *state);
static mvdz_error walker_axis(walker *state, track *current, field field_id, uint32_t axis,
                              uint32_t size, bool is_sent, int32_t change);
static mvdz_error walker_predicted(walker *state, field field_id, uint32_t context, uint32_t size,
                                   uint32_t prediction, uint32_t *value, int32_t *residual);
static mvdz_error walker_plain(walker *state, size_t len);
static mvdz_error walker_word(walker *state, field field_id, uint32_t context, uint32_t size,
                              uint32_t *value);
static mvdz_error walker_byte(walker *state, field field_id, uint32_t context, uint8_t *value);
static mvdz_error walker_delta(walker *state, field field_id, uint32_t context, uint8_t previous,
                               uint8_t *value);
static mvdz_error walker_take(walker *state, size_t len, uint8_t **bytes);
static uint8_t next_command(const uint8_t *rest, size_t rest_len, uint32_t kind,
                            const walker *state);
static bool is_usercmd(const uint8_t *rest, size_t rest_len);
static bool command_len(const uint8_t *rest, size_t rest_len, const walker *state, size_t *len);
static bool entities_len(const uint8_t *body, size_t body_len, size_t position, uint32_t coord_size,
                         uint32_t angle_size, size_t *len);
static bool updates_len(const uint8_t *body, size_t body_len, uint32_t coord_size,
                        uint32_t angle_size, size_t *len);
static bool update_len(const uint8_t *record, size_t record_len, uint32_t coord_size,
                       uint32_t angle_size, size_t *len);
static bool prediction_len(const uint8_t *block, size_t block_len, size_t *len);
static uint32_t effects_size(uint32_t fields);
static uint32_t tail_len(uint32_t fields, uint32_t index_size);
static bool has_light(uint8_t draw_flags);
static bool is_long(uint8_t byte);
static uint32_t flag_count(uint32_t flags, uint32_t flag);
static bool fixed_body_len(uint8_t command, uint32_t coord_size, size_t *len);
static int32_t difference(uint32_t value, uint32_t prediction, uint32_t size);
static uint32_t popcount(uint32_t value);

/* FORMAT.md 5.2: codes raw, or fills it from the coder, the walker's state reset first. */
static mvdz_error walk(walker *state, uint8_t *raw, size_t raw_len, mode segment_mode,
                       range_coder *coder) {
    bool has_updates = mode_has_updates(segment_mode);
    memset(state, 0, has_updates ? sizeof *state : offsetof(walker, updates));
    state->has_updates = has_updates;
    state->raw = raw;
    state->raw_len = raw_len;
    state->coder = coder;
    state->is_encode = coder->interval.is_encode;
    state->coord_size = mode_coord_size(segment_mode);
    state->angle_size = mode_angle_size(segment_mode);
    uint8_t last_type = 0;
    uint8_t last_time = 0;
    while (state->position < state->raw_len) {
        mvdz_error error =
            walker_byte(state, FIELD_TIME, last_type + 256u * (last_time & 15u), &last_time);
        if (error.kind == MVDZ_OK) {
            error = walker_byte(state, FIELD_TYPE, last_type + 256u * (last_time != 0 ? 1u : 0u),
                                &last_type);
        }
        if (error.kind != MVDZ_OK) {
            return error;
        }
        state->time += last_time;
        uint32_t kind = last_type & 7u;
        if (kind == DEM_SET) {
            error = walker_plain(state, 8);
            if (error.kind != MVDZ_OK) {
                return error;
            }
            continue;
        }
        if (kind == 0 || kind == HIDDEN_KIND) {
            return corrupt("frame type");
        }
        if (kind == DEM_MULTIPLE) {
            uint32_t mask;
            error = walker_word(state, FIELD_MASK, 0, 4, &mask);
            if (error.kind != MVDZ_OK) {
                return error;
            }
            if (mask == 0) {
                kind = HIDDEN_KIND;
            }
        }
        uint8_t *length;
        error = walker_take(state, 4, &length);
        if (error.kind != MVDZ_OK) {
            return error;
        }
        size_t start = state->position;
        size_t payload_end = 0;
        if (state->is_encode) {
            uint32_t payload_len = le_uint32(length);
            if (payload_len > state->raw_len - start) {
                return corrupt("payload length");
            }
            payload_end = start + payload_len;
        }
        error = walker_payload(state, kind, last_type >> 3, payload_end);
        if (error.kind != MVDZ_OK) {
            return error;
        }
        if (state->is_encode && state->position != payload_end) {
            return corrupt("short command");
        }
        put_le_uint32(length, (uint32_t)(state->position - start));
    }
    return ok();
}

/* FORMAT.md 5.3. The encoder reads up to payload_end. */
static mvdz_error walker_payload(walker *state, uint32_t kind, uint32_t target,
                                 size_t payload_end) {
    uint32_t saved = state->first[kind];
    uint32_t previous = 0;
    for (;;) {
        uint8_t source = 0;
        if (state->is_encode) {
            if (state->position > payload_end) {
                return corrupt("short command");
            }
            source = next_command(state->raw + state->position, payload_end - state->position, kind,
                                  state);
        }
        uint8_t command;
        mvdz_error error = range_coder_symbol(state->coder, FIELD_COMMAND,
                                              (kind * 8 + saved) * 64 + previous, source, &command);
        if (error.kind != MVDZ_OK) {
            return error;
        }
        if (previous == 0) {
            state->first[kind] = command & 7u;
        }
        if (command == 0) {
            return ok();
        }
        if (command == 255) {
            size_t source_len = state->is_encode ? payload_end - state->position : 0;
            uint32_t suffix_len = 0;
            for (uint32_t index = 0; index < 3; index++) {
                uint8_t byte;
                error = range_coder_symbol(state->coder, FIELD_LENGTH, index,
                                           (uint8_t)(source_len >> (8 * index)), &byte);
                if (error.kind != MVDZ_OK) {
                    return error;
                }
                suffix_len |= (uint32_t)byte << (8 * index);
            }
            if (suffix_len == 0) {
                return corrupt("empty suffix");
            }
            return walker_plain(state, suffix_len);
        }
        previous = command;
        if (kind == HIDDEN_KIND) {
            error = command == 1 ? walker_usercmd(state) : corrupt("hidden command");
        } else {
            error = walker_body(state, command, target);
        }
        if (error.kind != MVDZ_OK) {
            return error;
        }
    }
}

/* FORMAT.md 5.4 */
static mvdz_error walker_body(walker *state, uint8_t command, uint32_t target) {
    uint8_t *command_byte;
    mvdz_error error = walker_take(state, 1, &command_byte);
    if (error.kind != MVDZ_OK) {
        return error;
    }
    *command_byte = command;
    switch (command) {
    case SVC_PLAYER_INFO:
        return walker_player(state);
    case SVC_DELTA_PACKET_ENTITIES:
        error = walker_delta(state, FIELD_HEADER, 0, state->last_header, &state->last_header);
        return error.kind == MVDZ_OK ? walker_entities(state) : error;
    case SVC_PACKET_ENTITIES:
        return walker_entities(state);
    case SVC_STAT_UPDATE: {
        uint8_t index;
        error = walker_byte(state, FIELD_STAT_INDEX, 0, &index);
        if (error.kind != MVDZ_OK) {
            return error;
        }
        uint8_t *value = &state->stats[target][index];
        return walker_delta(state, FIELD_STAT_VALUE, index, *value, value);
    }
    case SVC_SOUND:
        return walker_sound(state);
    case SVC_TEMP_ENTITY:
        return walker_temp_entity(state);
    case SVC_ENTITY_UPDATES:
        return walker_updates(state);
    default: {
        size_t len;
        return fixed_body_len(command, state->coord_size, &len) ? walker_plain(state, len)
                                                                : corrupt("command");
    }
    }
}

/* FORMAT.md 7.1 */
static mvdz_error walker_player(walker *state) {
    mvdz_error error = walker_byte(state, FIELD_PLAYER, state->last_player, &state->last_player);
    if (error.kind != MVDZ_OK) {
        return error;
    }
    player *current = &state->players[state->last_player];
    for (uint32_t index = 0; index < 2 && error.kind == MVDZ_OK; index++) {
        error = walker_byte(state, FIELD_FLAGS, index * 256 + current->flags[index],
                            &current->flags[index]);
    }
    uint8_t frame;
    if (error.kind == MVDZ_OK) {
        error = walker_delta(state, FIELD_FRAME, current->frame + 256 * current->age,
                             current->frame, &frame);
    }
    if (error.kind != MVDZ_OK) {
        return error;
    }
    uint32_t flags = le_uint16(current->flags);
    if (current->frame == frame) {
        current->age = current->age < 7 ? current->age + 1 : 7;
    } else {
        current->age = 0;
    }
    current->frame = frame;
    int32_t elapsed = state->time - current->time;
    int32_t interval_ms = elapsed < MAX_INTERVAL ? elapsed : MAX_INTERVAL;
    for (uint32_t axis = 0; axis < 6; axis++) {
        bool is_origin = axis < 3;
        field field_id = is_origin ? FIELD_PLAYER_ORIGIN : FIELD_PLAYER_ANGLE;
        uint32_t size = is_origin ? state->coord_size : 2;
        track *current_track = &current->tracks[axis];
        int32_t change = current_track->velocity;
        bool is_scaled = size == 2 && current->interval != 0;
        if (is_scaled) {
            change = change * interval_ms / current->interval;
        }
        error = walker_axis(state, current_track, field_id, axis % 3, size,
                            (flags & (1u << axis)) != 0, change);
        if (error.kind != MVDZ_OK) {
            return error;
        }
    }
    current->time = state->time;
    current->interval = interval_ms;
    return walker_plain(state, popcount(flags & PLAYER_EXTRA_FLAGS));
}

/* FORMAT.md 7.2 */
static mvdz_error walker_entities(walker *state) {
    static const uint32_t angle_bits[3] = {0, 12, 1};
    uint32_t last_number = 512;
    for (;;) {
        uint8_t low;
        mvdz_error error = walker_delta(state, FIELD_GAP, state->follower[last_number],
                                        (uint8_t)last_number, &low);
        if (error.kind != MVDZ_OK) {
            return error;
        }
        state->follower[last_number] = (uint8_t)(low - (uint8_t)last_number);
        uint8_t high;
        error = walker_byte(state, FIELD_BITS, state->bits_history[low], &high);
        if (error.kind != MVDZ_OK) {
            return error;
        }
        uint32_t head = low | (uint32_t)high << 8;
        if (head == 0) {
            return ok();
        }
        uint32_t number = head & 511;
        last_number = number;
        state->bits_history[low] = high;
        uint32_t flags = head & ~UINT32_C(511);
        uint8_t byte = 0;
        if ((flags & 1u << 15) != 0) {
            error = walker_byte(state, FIELD_MORE, high, &byte);
            flags |= byte;
        }
        uint32_t more = 0;
        if (error.kind == MVDZ_OK && (flags & 1u << 7) != 0) {
            error = walker_byte(state, FIELD_MORE, 256, &byte);
            more = byte;
            if (error.kind == MVDZ_OK && (more & 1u << 7) != 0) {
                byte = 0;
                error = walker_byte(state, FIELD_MORE, 257, &byte);
                more |= (uint32_t)byte << 8;
            }
        }
        if (error.kind == MVDZ_OK && (flags & 1u << 2) != 0) {
            error = walker_plain(state, 1);
        } else if (error.kind == MVDZ_OK && (more & 1u << 3) != 0) {
            error = walker_plain(state, 2);
        }
        entity *current = &state->entities[number];
        if (error.kind == MVDZ_OK && (flags & 1u << 13) != 0) {
            error = walker_delta(state, FIELD_ENTITY_FRAME, 0, current->frame, &current->frame);
        }
        if (error.kind == MVDZ_OK) {
            error = walker_plain(state, popcount(flags >> 3 & 7));
        }
        for (uint32_t axis = 0; axis < 3 && error.kind == MVDZ_OK; axis++) {
            track *origin = &current->tracks[axis];
            error = walker_axis(state, origin, FIELD_ENTITY_ORIGIN, axis, state->coord_size,
                                (flags & 1u << (9 + axis)) != 0, origin->velocity);
            if (error.kind == MVDZ_OK) {
                error = walker_axis(state, &current->tracks[axis + 3], FIELD_ENTITY_ANGLE, axis,
                                    state->angle_size, (flags & 1u << angle_bits[axis]) != 0, 0);
            }
        }
        if (error.kind == MVDZ_OK) {
            error = walker_plain(state, popcount(more & 7) + ((more & 1u << 10) != 0 ? 3u : 0u));
        }
        if (error.kind != MVDZ_OK) {
            return error;
        }
    }
}

/* FORMAT.md 7.3 */
static mvdz_error walker_sound(walker *state) {
    uint32_t channel;
    mvdz_error error = walker_word(state, FIELD_CHANNEL, 0, 2, &channel);
    if (error.kind == MVDZ_OK) {
        error = walker_plain(state, popcount(channel >> 14));
    }
    uint8_t sound;
    if (error.kind == MVDZ_OK) {
        error = walker_byte(state, FIELD_SOUND, channel & 7, &sound);
    }
    if (error.kind != MVDZ_OK) {
        return error;
    }
    uint32_t number = channel >> 3 & 1023;
    const track *tracks = number >= 1 && number <= 32 ? state->players[number - 1].tracks
                                                      : state->entities[number & 511].tracks;
    for (uint32_t axis = 0; axis < 3 && error.kind == MVDZ_OK; axis++) {
        uint32_t value;
        int32_t residual;
        error = walker_predicted(state, FIELD_SOUND_ORIGIN, sound, state->coord_size,
                                 tracks[axis].last, &value, &residual);
    }
    return error;
}

/* FORMAT.md 7.3 */
static mvdz_error walker_temp_entity(walker *state) {
    uint8_t effect;
    mvdz_error error = walker_byte(state, FIELD_EFFECT, 0, &effect);
    if (error.kind != MVDZ_OK) {
        return error;
    }
    if (effect > MAX_TEMP_ENTITY_EFFECT) {
        return corrupt("unsupported field");
    }
    if (effect == 2 || effect == 12) {
        error = walker_plain(state, 1);
    }
    int32_t residual;
    if (error.kind == MVDZ_OK && (effect == 5 || effect == 6 || effect == 9)) {
        uint32_t number;
        error = walker_word(state, FIELD_CHANNEL, 2, 2, &number);
        if (error.kind != MVDZ_OK) {
            return error;
        }
        for (uint32_t axis = 0; axis < 3 && error.kind == MVDZ_OK; axis++) {
            bool is_player = number >= 1 && number <= 32;
            uint32_t prediction = is_player ? state->players[number - 1].tracks[axis].last : 0;
            error = walker_predicted(state, FIELD_TEMP_ORIGIN, 0, state->coord_size, prediction,
                                     &state->point[axis], &residual);
        }
    }
    for (uint32_t axis = 0; axis < 3 && error.kind == MVDZ_OK; axis++) {
        error = walker_predicted(state, FIELD_TEMP_ORIGIN, effect + 1u, state->coord_size,
                                 state->point[axis], &state->point[axis], &residual);
    }
    return error;
}

/* FORMAT.md 7.5 */
static mvdz_error walker_updates(walker *state) {
    if (!state->has_updates) {
        return corrupt("command");
    }
    updates *current = &state->updates;
    mvdz_error error =
        walker_axis(state, &current->time, FIELD_UPDATE_TIME, 0, 4, true, current->time.velocity);
    uint32_t last_slot = UPDATE_COUNT;
    uint8_t last_high = 0;
    while (error.kind == MVDZ_OK) {
        uint8_t *last = &current->follower[last_slot];
        uint8_t low;
        error = walker_delta(state, FIELD_GAP, *last, (uint8_t)last_slot, &low);
        if (error.kind != MVDZ_OK) {
            return error;
        }
        *last = (uint8_t)(low - (uint8_t)last_slot);
        uint32_t context = (low < (uint8_t)last_slot ? 1u : 0u) + (low == 0 ? 2u : 0u);
        uint8_t high;
        error = walker_delta(state, FIELD_UPDATE_INDEX, context, last_high, &high);
        if (error.kind != MVDZ_OK) {
            return error;
        }
        uint32_t head = low | (uint32_t)high << 8;
        if (head == 0) {
            return ok();
        }
        last_high = (uint8_t)(high & ~((UPDATE_HEAD_IS_REMOVAL | UPDATE_HEAD_IS_LONG) >> 8));
        uint32_t number = head & UPDATE_HEAD_NUMBER;
        if ((head & UPDATE_HEAD_IS_LONG) != 0) {
            uint8_t extra;
            error = walker_byte(state, FIELD_UPDATE_EXTRA, 0, &extra);
            if (error.kind != MVDZ_OK) {
                return error;
            }
            number |= (uint32_t)extra << 14;
        }
        last_slot = number % UPDATE_COUNT;
        if ((head & UPDATE_HEAD_IS_REMOVAL) != 0) {
            continue;
        }
        error = walker_update(state, &current->slots[last_slot], number);
    }
    return error;
}

static mvdz_error walker_update(walker *state, update *current, uint32_t number) {
    /* by axis */
    static const uint32_t origins[3] = {UPDATE_FIELD_ORIGIN_XY, UPDATE_FIELD_ORIGIN_XY,
                                        UPDATE_FIELD_ORIGIN_Z};
    static const uint32_t angles[3] = {UPDATE_FIELD_ANGLES_XZ, UPDATE_FIELD_ANGLE_Y,
                                       UPDATE_FIELD_ANGLES_XZ};
    static const uint32_t angle_axes[3] = {0, 2, 1};
    mvdz_error error = ok();
    uint32_t fields = 0;
    for (uint32_t index = 0; index < 4 && error.kind == MVDZ_OK; index++) {
        bool is_chained = index == 0 || (fields & 1u << (8 * index - 1)) != 0;
        if (!is_chained) {
            break;
        }
        uint8_t *byte = &current->fields[index];
        error = walker_byte(state, FIELD_UPDATE_FIELDS, 256 * index + *byte, byte);
        fields |= (uint32_t)*byte << (8 * index);
    }
    if (error.kind != MVDZ_OK) {
        return error;
    }
    if ((fields & UPDATE_FIELD_UNSIZED) != 0) {
        return corrupt("unsupported field");
    }
    uint32_t index_size = 1 + flag_count(fields, UPDATE_FIELD_WIDE_INDICES);
    if ((fields & UPDATE_FIELD_FRAME) != 0) {
        error = walker_delta(state, FIELD_FRAME, current->frame, current->frame, &current->frame);
        if (error.kind == MVDZ_OK) {
            error = walker_plain(state, index_size - 1);
        }
    }
    bool is_player = number >= 1 && number <= 32;
    for (uint32_t axis = 0; axis < 3 && error.kind == MVDZ_OK; axis++) {
        track *origin = &current->tracks[axis];
        error =
            walker_axis(state, origin, is_player ? FIELD_PLAYER_ORIGIN : FIELD_ENTITY_ORIGIN, axis,
                        state->coord_size, (fields & origins[axis]) != 0, origin->velocity);
    }
    bool has_prediction = (fields & UPDATE_FIELD_PREDICTION) != 0;
    uint32_t angle_size = has_prediction ? 2 : state->angle_size;
    for (uint32_t index = 0; index < 3 && error.kind == MVDZ_OK; index++) {
        uint32_t axis = angle_axes[index];
        error = walker_axis(state, &current->tracks[3 + axis],
                            is_player ? FIELD_PLAYER_ANGLE : FIELD_ENTITY_ANGLE, axis, angle_size,
                            (fields & angles[axis]) != 0, 0);
    }
    if (error.kind == MVDZ_OK) {
        error = walker_plain(state, effects_size(fields));
    }
    if (error.kind == MVDZ_OK && has_prediction) {
        error = walker_prediction(state, current);
    }
    if (error.kind == MVDZ_OK) {
        uint32_t index_count =
            flag_count(fields, UPDATE_FIELD_MODEL) + flag_count(fields, UPDATE_FIELD_SKIN);
        error = walker_plain(state, index_count * index_size +
                                        popcount(fields & UPDATE_FIELD_ONE_BYTE) +
                                        2 * flag_count(fields, UPDATE_FIELD_SOLID));
    }
    uint8_t extra = 0;
    if (error.kind == MVDZ_OK && (fields & UPDATE_FIELD_DRAW_FLAGS) != 0) {
        error = walker_byte(state, FIELD_UPDATE_EXTRA, 1, &extra);
        if (error.kind == MVDZ_OK) {
            error = walker_plain(state, has_light(extra) ? 1 : 0);
        }
    }
    if (error.kind == MVDZ_OK && (fields & UPDATE_FIELD_TAG) != 0) {
        error = walker_plain(state, 1);
        if (error.kind == MVDZ_OK) {
            error = walker_byte(state, FIELD_UPDATE_EXTRA, 2, &extra);
        }
        if (error.kind == MVDZ_OK) {
            error = walker_plain(state, is_long(extra) ? 2 : 1);
        }
    }
    if (error.kind == MVDZ_OK) {
        error = walker_plain(state, 10 * flag_count(fields, UPDATE_FIELD_LIGHT));
    }
    if (error.kind == MVDZ_OK && (fields & UPDATE_FIELD_TRAIL) != 0) {
        error = walker_plain(state, 1);
        if (error.kind == MVDZ_OK) {
            error = walker_byte(state, FIELD_UPDATE_EXTRA, 3, &extra);
        }
        bool has_emitter = is_long(extra);
        if (error.kind == MVDZ_OK) {
            error = walker_plain(state, has_emitter ? 2 : 0);
        }
    }
    if (error.kind != MVDZ_OK) {
        return error;
    }
    return walker_plain(state, tail_len(fields, index_size));
}

static mvdz_error walker_prediction(walker *state, update *current) {
    /* by axis */
    static const uint8_t speeds[3] = {PREDICTION_FLAG_SPEED_XY, PREDICTION_FLAG_SPEED_XY,
                                      PREDICTION_FLAG_SPEED_Z};
    uint8_t flags;
    mvdz_error error = walker_update_byte(state, current, UPDATE_BYTE_FLAGS, &flags);
    if (error.kind != MVDZ_OK) {
        return error;
    }
    uint8_t byte;
    for (uint32_t index = 0; index < UPDATE_BYTE_FLAGS && error.kind == MVDZ_OK; index++) {
        if ((flags & 1u << (index / 2)) != 0) {
            error = walker_update_byte(state, current, index, &byte);
        }
    }
    if (error.kind == MVDZ_OK && (flags & PREDICTION_FLAG_MOVE_TYPE) != 0) {
        error = walker_update_byte(state, current, UPDATE_BYTE_MOVE_TYPE, &byte);
    }
    for (uint32_t axis = 0; axis < 3 && error.kind == MVDZ_OK; axis++) {
        track *speed = &current->speeds[axis];
        error = walker_axis(state, speed, FIELD_SPEED, axis, 2, (flags & speeds[axis]) != 0,
                            speed->velocity);
    }
    if (error.kind == MVDZ_OK && (flags & PREDICTION_FLAG_MSEC) != 0) {
        error = walker_update_byte(state, current, UPDATE_BYTE_MSEC, &byte);
    }
    if (error.kind == MVDZ_OK && (flags & PREDICTION_FLAG_WEAPON_FRAME) != 0) {
        error = walker_update_byte(state, current, UPDATE_BYTE_WEAPON_FRAME, &byte);
        if (error.kind == MVDZ_OK) {
            error = walker_plain(state, is_long(byte) ? 1 : 0);
        }
    }
    return error;
}

static mvdz_error walker_update_byte(walker *state, update *current, uint32_t index,
                                     uint8_t *value) {
    uint8_t *byte = &current->bytes[index];
    mvdz_error error = walker_byte(state, FIELD_UPDATE_BYTE, 256 * index + *byte, byte);
    if (error.kind == MVDZ_OK) {
        *value = *byte;
    }
    return error;
}

/* FORMAT.md 7.4 */
static mvdz_error walker_usercmd(walker *state) {
    static const uint8_t header[USERCMD_HEADER_SIZE] = {23, 0, 0, 0, 1, 0};
    uint8_t *bytes;
    mvdz_error error = walker_take(state, USERCMD_HEADER_SIZE, &bytes);
    if (error.kind != MVDZ_OK) {
        return error;
    }
    memcpy(bytes, header, USERCMD_HEADER_SIZE);
    uint8_t number;
    error = walker_byte(state, FIELD_USER, state->last_user, &number);
    if (error.kind != MVDZ_OK) {
        return error;
    }
    state->last_user = (state->last_user << 5 | (number & 31u)) & 1023;
    user *current = &state->users[number];
    for (uint32_t index = 0; index < 10 && error.kind == MVDZ_OK; index++) {
        for (uint32_t axis = 0; index == 2 && axis < 3 && error.kind == MVDZ_OK; axis++) {
            track *angle = &current->angles[axis];
            error = walker_axis(state, angle, FIELD_USER_ANGLE, axis, 4, true, angle->velocity);
        }
        if (error.kind == MVDZ_OK) {
            error = walker_byte(state, FIELD_USER_BYTE, index * 256 + current->fields[index],
                                &current->fields[index]);
        }
    }
    return error;
}

/* FORMAT.md 6 */
static mvdz_error walker_axis(walker *state, track *current, field field_id, uint32_t axis,
                              uint32_t size, bool is_sent, int32_t change) {
    if (!is_sent) {
        current->velocity = 0;
        current->residual = 0;
        return ok();
    }
    uint32_t velocity_bit_length = bit_length(magnitude(current->velocity));
    uint32_t residual_bucket = bucket(current->residual);
    uint32_t context = (axis * 16 + (velocity_bit_length < 15 ? velocity_bit_length : 15)) * 24 +
                       (residual_bucket < 23 ? residual_bucket : 23);
    uint32_t prediction = current->last + (uint32_t)change;
    uint32_t value;
    int32_t residual;
    mvdz_error error =
        walker_predicted(state, field_id, context, size, prediction, &value, &residual);
    if (error.kind != MVDZ_OK) {
        return error;
    }
    current->velocity = difference(value, current->last, field_id == FIELD_USER_ANGLE ? 2 : size);
    current->last = value;
    current->residual = residual;
    return ok();
}

/* FORMAT.md 6: writes the value in size bytes, a user angle as its grid float. */
static mvdz_error walker_predicted(walker *state, field field_id, uint32_t context, uint32_t size,
                                   uint32_t prediction, uint32_t *value, int32_t *residual) {
    uint8_t *bytes;
    mvdz_error error = walker_take(state, size, &bytes);
    if (error.kind != MVDZ_OK) {
        return error;
    }
    bool is_grid = field_id == FIELD_USER_ANGLE;
    uint32_t width = is_grid ? 2 : size;
    int32_t source = 0;
    if (state->is_encode) {
        uint32_t source_value = 0;
        for (uint32_t index = 0; index < size; index++) {
            source_value |= (uint32_t)bytes[index] << (8 * index);
        }
        uint16_t grid;
        if (is_grid && !grid_from_f32_bits(source_value, &grid)) {
            return corrupt("usercmd grid");
        }
        source = difference(is_grid ? grid : source_value, prediction, width);
    }
    int32_t decoded;
    error = range_coder_residual(state->coder, field_id, context, source, &decoded);
    if (error.kind != MVDZ_OK) {
        return error;
    }
    if (decoded != difference((uint32_t)decoded, 0, width)) {
        return corrupt("residual width");
    }
    uint32_t result = (prediction + (uint32_t)decoded) & (UINT32_MAX >> (32 - width * 8));
    uint32_t bits = is_grid ? grid_to_f32_bits((uint16_t)result) : result;
    for (uint32_t index = 0; index < size; index++) {
        bytes[index] = (uint8_t)(bits >> (8 * index));
    }
    *value = result;
    *residual = decoded;
    return ok();
}

/* plain(n) of FORMAT.md 5.1 */
static mvdz_error walker_plain(walker *state, size_t len) {
    uint8_t *bytes;
    mvdz_error error = walker_take(state, len, &bytes);
    for (size_t index = 0; index < len && error.kind == MVDZ_OK; index++) {
        uint8_t source = state->is_encode ? bytes[index] : 0;
        error =
            range_coder_symbol(state->coder, FIELD_PLAIN, state->history, source, &bytes[index]);
        if (error.kind == MVDZ_OK) {
            state->history = (uint16_t)(state->history << 8 | bytes[index]);
        }
    }
    return error;
}

static mvdz_error walker_word(walker *state, field field_id, uint32_t context, uint32_t size,
                              uint32_t *value) {
    uint32_t word = 0;
    for (uint32_t index = 0; index < size; index++) {
        uint8_t byte;
        mvdz_error error = walker_byte(state, field_id, context + index, &byte);
        if (error.kind != MVDZ_OK) {
            return error;
        }
        word |= (uint32_t)byte << (8 * index);
    }
    *value = word;
    return ok();
}

static mvdz_error walker_byte(walker *state, field field_id, uint32_t context, uint8_t *value) {
    return walker_delta(state, field_id, context, 0, value);
}

static mvdz_error walker_delta(walker *state, field field_id, uint32_t context, uint8_t previous,
                               uint8_t *value) {
    if (state->position == state->raw_len) {
        return corrupt("byte");
    }
    uint8_t source = state->is_encode ? (uint8_t)(state->raw[state->position] - previous) : 0;
    uint8_t symbol;
    mvdz_error error = range_coder_symbol(state->coder, field_id, context, source, &symbol);
    if (error.kind != MVDZ_OK) {
        return error;
    }
    uint8_t byte = (uint8_t)(symbol + previous);
    state->raw[state->position++] = byte;
    *value = byte;
    return ok();
}

static mvdz_error walker_take(walker *state, size_t len, uint8_t **bytes) {
    if (len > state->raw_len - state->position) {
        return corrupt("field length");
    }
    *bytes = state->raw + state->position;
    state->position += len;
    return ok();
}

/* The command the encoder chooses at the start of rest, the unread bytes of the payload,
 * FORMAT.md 5.3: the command if its whole layout fits in rest and passes its tests, else 255. */
static uint8_t next_command(const uint8_t *rest, size_t rest_len, uint32_t kind,
                            const walker *state) {
    if (rest_len == 0) {
        return 0;
    }
    if (kind == HIDDEN_KIND) {
        return is_usercmd(rest, rest_len) ? 1 : 255;
    }
    size_t len;
    bool is_walkable = command_len(rest, rest_len, state, &len) && len <= rest_len;
    return is_walkable ? rest[0] : 255;
}

static bool is_usercmd(const uint8_t *rest, size_t rest_len) {
    static const uint8_t usercmd_header[USERCMD_HEADER_SIZE] = {23, 0, 0, 0, 1, 0};
    if (rest_len < USERCMD_SIZE || memcmp(rest, usercmd_header, USERCMD_HEADER_SIZE) != 0) {
        return false;
    }
    for (uint32_t offset = 9; offset < 21; offset += 4) {
        uint16_t grid;
        if (!grid_from_f32_bits(le_uint32(rest + offset), &grid)) {
            return false;
        }
    }
    return true;
}

/* The length of the command at the start of rest with its body, as the walk reads it; false
 * for an unknown command, a failed test or a packet that runs past rest. */
static bool command_len(const uint8_t *rest, size_t rest_len, const walker *state, size_t *len) {
    uint32_t coord_size = state->coord_size;
    uint32_t angle_size = state->angle_size;
    const uint8_t *body = rest + 1;
    size_t body_len = rest_len - 1;
    size_t layout_len;
    switch (rest[0]) {
    case SVC_PLAYER_INFO: {
        if (body_len < 3) {
            return false;
        }
        uint32_t flags = body[1] | (uint32_t)body[2] << 8;
        layout_len = 4 + popcount(flags & 7u) * coord_size + popcount(flags & 070u) * 2 +
                     popcount(flags & PLAYER_EXTRA_FLAGS);
        break;
    }
    case SVC_PACKET_ENTITIES:
    case SVC_DELTA_PACKET_ENTITIES:
        if (!entities_len(body, body_len, rest[0] == SVC_DELTA_PACKET_ENTITIES ? 1 : 0, coord_size,
                          angle_size, &layout_len)) {
            return false;
        }
        break;
    case SVC_SOUND:
        if (body_len < 2) {
            return false;
        }
        layout_len = 3 + popcount(body[1] >> 6) + 3 * (size_t)coord_size;
        break;
    case SVC_TEMP_ENTITY: {
        if (body_len < 1 || body[0] > MAX_TEMP_ENTITY_EFFECT) {
            return false;
        }
        size_t beam_len = 0;
        if (body[0] == 2 || body[0] == 12) {
            beam_len = 1;
        } else if (body[0] == 5 || body[0] == 6 || body[0] == 9) {
            beam_len = 2 + 3 * (size_t)coord_size;
        }
        layout_len = 1 + beam_len + 3 * (size_t)coord_size;
        break;
    }
    case SVC_ENTITY_UPDATES:
        if (!state->has_updates ||
            !updates_len(body, body_len, coord_size, angle_size, &layout_len)) {
            return false;
        }
        break;
    default:
        if (!fixed_body_len(rest[0], coord_size, &layout_len)) {
            return false;
        }
    }
    *len = 1 + layout_len;
    return true;
}

/* FORMAT.md 7.2: the bytes of the updates from position through the terminator; false if they
 * run past body. */
static bool entities_len(const uint8_t *body, size_t body_len, size_t position, uint32_t coord_size,
                         uint32_t angle_size, size_t *len) {
    for (;;) {
        if (body_len < 2 || position > body_len - 2) {
            return false;
        }
        uint32_t flags = body[position] | (uint32_t)body[position + 1] << 8;
        position += 2;
        if (flags == 0) {
            *len = position;
            return true;
        }
        flags &= ~511u;
        if ((flags & 1u << 15) != 0) {
            if (position >= body_len) {
                return false;
            }
            flags |= body[position++];
        }
        uint32_t more = 0;
        if ((flags & 1u << 7) != 0) {
            if (position >= body_len) {
                return false;
            }
            more = body[position++];
            if ((more & 1u << 7) != 0) {
                if (position >= body_len) {
                    return false;
                }
                more |= (uint32_t)body[position++] << 8;
            }
        }
        if ((flags & 1u << 2) != 0) {
            position += 1;
        } else if ((more & 1u << 3) != 0) {
            position += 2;
        }
        position += popcount(flags & (1u << 13 | 7u << 3)) +
                    popcount(flags & 7u << 9) * (size_t)coord_size +
                    popcount(flags & (1u << 12 | 3u)) * (size_t)angle_size + popcount(more & 7u) +
                    ((more & 1u << 10) != 0 ? 3 : 0);
    }
}

/* FORMAT.md 7.5: the bytes of the time and the records through the terminator; false if they
 * run past body or have a field without a layout. */
static bool updates_len(const uint8_t *body, size_t body_len, uint32_t coord_size,
                        uint32_t angle_size, size_t *len) {
    enum { TIME_SIZE = 4 };
    size_t position = TIME_SIZE;
    for (;;) {
        if (body_len < 2 || position > body_len - 2) {
            return false;
        }
        uint32_t head = body[position] | (uint32_t)body[position + 1] << 8;
        position += 2;
        if (head == 0) {
            *len = position;
            return true;
        }
        position += flag_count(head, UPDATE_HEAD_IS_LONG);
        if ((head & UPDATE_HEAD_IS_REMOVAL) != 0) {
            continue;
        }
        size_t record_len;
        if (position > body_len || !update_len(body + position, body_len - position, coord_size,
                                               angle_size, &record_len)) {
            return false;
        }
        position += record_len;
    }
}

/* The length of a record after its head, which may run past record; false if a byte the
 * length depends on does. */
static bool update_len(const uint8_t *record, size_t record_len, uint32_t coord_size,
                       uint32_t angle_size, size_t *len) {
    size_t position = 0;
    uint32_t fields = 0;
    for (uint32_t index = 0; index < 4; index++) {
        bool is_chained = index == 0 || (fields & 1u << (8 * index - 1)) != 0;
        if (!is_chained) {
            break;
        }
        if (position >= record_len) {
            return false;
        }
        fields |= (uint32_t)record[position++] << (8 * index);
    }
    if ((fields & UPDATE_FIELD_UNSIZED) != 0) {
        return false;
    }
    uint32_t index_size = 1 + flag_count(fields, UPDATE_FIELD_WIDE_INDICES);
    bool has_prediction = (fields & UPDATE_FIELD_PREDICTION) != 0;
    if (has_prediction) {
        angle_size = 2;
    }
    uint32_t origin_count =
        2 * flag_count(fields, UPDATE_FIELD_ORIGIN_XY) + flag_count(fields, UPDATE_FIELD_ORIGIN_Z);
    uint32_t angle_count =
        2 * flag_count(fields, UPDATE_FIELD_ANGLES_XZ) + flag_count(fields, UPDATE_FIELD_ANGLE_Y);
    position += flag_count(fields, UPDATE_FIELD_FRAME) * index_size + origin_count * coord_size +
                angle_count * angle_size + effects_size(fields);
    if (has_prediction) {
        size_t block_len;
        if (position > record_len ||
            !prediction_len(record + position, record_len - position, &block_len)) {
            return false;
        }
        position += block_len;
    }
    uint32_t index_count =
        flag_count(fields, UPDATE_FIELD_MODEL) + flag_count(fields, UPDATE_FIELD_SKIN);
    position += index_count * index_size + popcount(fields & UPDATE_FIELD_ONE_BYTE) +
                2 * flag_count(fields, UPDATE_FIELD_SOLID);
    if ((fields & UPDATE_FIELD_DRAW_FLAGS) != 0) {
        if (position >= record_len) {
            return false;
        }
        position += has_light(record[position]) ? 2 : 1;
    }
    if ((fields & UPDATE_FIELD_TAG) != 0) {
        if (position + 1 >= record_len) {
            return false;
        }
        position += is_long(record[position + 1]) ? 4 : 3;
    }
    position += 10 * flag_count(fields, UPDATE_FIELD_LIGHT);
    if ((fields & UPDATE_FIELD_TRAIL) != 0) {
        if (position + 1 >= record_len) {
            return false;
        }
        position += is_long(record[position + 1]) ? 4 : 2;
    }
    *len = position + tail_len(fields, index_size);
    return true;
}

static bool prediction_len(const uint8_t *block, size_t block_len, size_t *len) {
    if (block_len == 0) {
        return false;
    }
    uint32_t flags = block[0];
    size_t flags_len = 1 + 2 * popcount(flags & PREDICTION_FLAG_MOVES) +
                       flag_count(flags, PREDICTION_FLAG_MOVE_TYPE) +
                       4 * flag_count(flags, PREDICTION_FLAG_SPEED_XY) +
                       2 * flag_count(flags, PREDICTION_FLAG_SPEED_Z) +
                       flag_count(flags, PREDICTION_FLAG_MSEC);
    if ((flags & PREDICTION_FLAG_WEAPON_FRAME) == 0) {
        *len = flags_len;
        return true;
    }
    if (flags_len >= block_len) {
        return false;
    }
    *len = flags_len + (is_long(block[flags_len]) ? 2 : 1);
    return true;
}

static uint32_t effects_size(uint32_t fields) {
    bool has_effects = (fields & UPDATE_FIELD_EFFECTS) != 0;
    if ((fields & UPDATE_FIELD_WIDE_EFFECTS) != 0) {
        return has_effects ? 4 : 2;
    }
    return has_effects ? 1 : 0;
}

/* The plain bytes that end a record. */
static uint32_t tail_len(uint32_t fields, uint32_t index_size) {
    return 3 * flag_count(fields, UPDATE_FIELD_COLOR_MOD) +
           5 * flag_count(fields, UPDATE_FIELD_GLOW) + flag_count(fields, UPDATE_FIELD_FATNESS) +
           flag_count(fields, UPDATE_FIELD_MODEL_2) * index_size +
           2 * flag_count(fields, UPDATE_FIELD_GRAVITY);
}

static bool has_light(uint8_t draw_flags) {
    return (draw_flags & 7) >= 6;
}

/* The top bit of a byte announces one more byte, or an emitter after a trail. */
static bool is_long(uint8_t byte) {
    return (byte & 1u << 7) != 0;
}

static uint32_t flag_count(uint32_t flags, uint32_t flag) {
    return (flags & flag) != 0 ? 1 : 0;
}

/* FORMAT.md 5.4: the length of a body of fixed length, all plain bytes but command 3. */
static bool fixed_body_len(uint8_t command, uint32_t coord_size, size_t *len) {
    switch (command) {
    case 1:
    case 27:
    case 28:
    case 34:
    case 35:
        *len = 0;
        return true;
    case 24:
    case 32:
    case 44:
        *len = 1;
        return true;
    case SVC_STAT_UPDATE:
    case 39:
    case 53:
        *len = 2;
        return true;
    case 14:
    case 36:
        *len = 3;
        return true;
    case 37:
    case 38:
        *len = 5;
        return true;
    case 19:
        *len = 2 + 3 * (size_t)coord_size;
        return true;
    default:
        return false;
    }
}

/* The signed difference of two values of size bytes. */
static int32_t difference(uint32_t value, uint32_t prediction, uint32_t size) {
    return sign_extend(value - prediction, 8 * size);
}

static uint32_t popcount(uint32_t value) {
    uint32_t count = 0;
    for (; value != 0; value &= value - 1) {
        count++;
    }
    return count;
}
