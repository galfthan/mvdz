/* Only the frame envelope and a width hint from a leading server data, FORMAT.md 3.1. */

enum { DEM_SET = 2, DEM_MULTIPLE = 3 };

/* In the order of the mode byte; long angles come with long coordinates. */
typedef enum widths { WIDTHS_SHORT, WIDTHS_LONG_COORDS, WIDTHS_LONG_ANGLES, WIDTHS_COUNT } widths;

/* FORMAT.md 2: the mode byte of a coded segment. */
typedef struct mode {
    widths widths;
    bool has_updates;
} mode;

/* The length of the frame at the start of source; false for no frame. */
static bool frame_len(const uint8_t *source, size_t source_len, size_t *len) {
    if (source_len < 2) {
        return false;
    }
    size_t offset = 2;
    switch (source[1] & 7) {
    case DEM_SET:
        *len = 10;
        return source_len >= 10;
    case DEM_MULTIPLE:
        offset = 6;
        break;
    case 1:
    case 4:
    case 5:
    case 6:
        break;
    default:
        return false;
    }
    if (source_len < offset + 4) {
        return false;
    }
    uint32_t payload_len = le_uint32(source + offset);
    if (payload_len > source_len - offset - 4) {
        return false;
    }
    *len = offset + 4 + payload_len;
    return true;
}

/* The mode a frame announces, FORMAT.md 3.1; false for none. */
static bool announced_mode(const uint8_t *frame, size_t len, mode *announced) {
    enum {
        SVC_SERVER_DATA = 11,
        PROTOCOL_VERSION = 28,
        SERVER_DATA_OFFSET = 7,
        FTE_FLOAT_COORDS = 1 << 15,
        FTE2_REPLACEMENT_DELTAS = 1 << 3,
        MVD1_FLOAT_COORDS = 1 << 0
    };
    static const uint32_t fte_extensions = 'F' | 'T' << 8 | 'E' << 16 | (uint32_t)'X' << 24;
    static const uint32_t fte2_extensions = 'F' | 'T' << 8 | 'E' << 16 | (uint32_t)'2' << 24;
    static const uint32_t mvd1_extensions = 'M' | 'V' << 8 | 'D' << 16 | (uint32_t)'1' << 24;
    uint8_t frame_type = frame[1] & 7;
    bool is_server_data = len >= SERVER_DATA_OFFSET && frame[6] == SVC_SERVER_DATA &&
                          (frame_type == 6 || frame_type == 1);
    if (!is_server_data) {
        return false;
    }
    mode candidate = {WIDTHS_SHORT, false};
    for (size_t position = SERVER_DATA_OFFSET;; position += 8) {
        if (len - position < 4) {
            return false;
        }
        uint32_t version = le_uint32(frame + position);
        if (version == PROTOCOL_VERSION) {
            *announced = candidate;
            return true;
        }
        if (len - position < 8) {
            return false;
        }
        uint32_t flags = le_uint32(frame + position + 4);
        if (version == fte_extensions && (flags & FTE_FLOAT_COORDS) != 0) {
            candidate.widths = WIDTHS_LONG_ANGLES;
        }
        if (version == fte2_extensions && (flags & FTE2_REPLACEMENT_DELTAS) != 0) {
            candidate.has_updates = true;
        }
        bool has_long_coords = version == mvd1_extensions && (flags & MVD1_FLOAT_COORDS) != 0;
        if (has_long_coords && candidate.widths < WIDTHS_LONG_COORDS) {
            candidate.widths = WIDTHS_LONG_COORDS;
        }
    }
}

/* False for a byte that is no mode. */
static bool mode_from_byte(uint8_t byte, mode *parsed) {
    if (byte >= 2 * WIDTHS_COUNT) {
        return false;
    }
    parsed->widths = (widths)(byte % WIDTHS_COUNT);
    parsed->has_updates = byte >= WIDTHS_COUNT;
    return true;
}

static uint8_t mode_byte(mode current) {
    return (uint8_t)(current.widths + (current.has_updates ? WIDTHS_COUNT : 0));
}

static uint32_t mode_coord_size(mode current) {
    return current.widths == WIDTHS_SHORT ? 2 : 4;
}

/* Of entity angles. */
static uint32_t mode_angle_size(mode current) {
    return current.widths == WIDTHS_LONG_ANGLES ? 2 : 1;
}

/* Whether command 86 exists. */
static bool mode_has_updates(mode current) {
    return current.has_updates;
}
