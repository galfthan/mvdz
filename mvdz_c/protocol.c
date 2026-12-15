/* Only the frame envelope and a width hint from a leading server data, FORMAT.md 3.1. */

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

/* The mode a frame announces; false for none. */
static bool frame_mode(const uint8_t *frame, size_t len, uint8_t *mode) {
    enum {
        SVC_SERVER_DATA = 11,
        PROTOCOL_VERSION = 28,
        SERVER_DATA_OFFSET = 7,
        FTE_FLOAT_COORDS = 1 << 15,
        MVD1_FLOAT_COORDS = 1 << 0
    };
    static const uint32_t fte_extensions = 'F' | 'T' << 8 | 'E' << 16 | (uint32_t)'X' << 24;
    static const uint32_t mvd1_extensions = 'M' | 'V' << 8 | 'D' << 16 | (uint32_t)'1' << 24;
    uint8_t frame_type = frame[1] & 7;
    bool is_server_data = len >= SERVER_DATA_OFFSET && frame[6] == SVC_SERVER_DATA &&
                          (frame_type == 6 || frame_type == 1);
    if (!is_server_data) {
        return false;
    }
    uint8_t announced = 0;
    for (size_t position = SERVER_DATA_OFFSET;; position += 8) {
        if (len - position < 4) {
            return false;
        }
        uint32_t version = le_uint32(frame + position);
        if (version == PROTOCOL_VERSION) {
            *mode = announced;
            return true;
        }
        if (len - position < 8) {
            return false;
        }
        uint32_t flags = le_uint32(frame + position + 4);
        if (version == fte_extensions && (flags & FTE_FLOAT_COORDS) != 0) {
            announced = 2;
        }
        if (version == mvd1_extensions && (flags & MVD1_FLOAT_COORDS) != 0 && announced < 1) {
            announced = 1;
        }
    }
}
