/* Stream ids, FORMAT.md 3.2: the names there with a stream prefix. */
enum {
    /* Structural streams: rANS symbols, decoded by the walker. */
    STREAM_TIME = 0,
    STREAM_TYPE = 1,
    STREAM_COMMAND = 2,
    STREAM_PLAYER_FLAGS = 3,
    STREAM_PLAYER_FRAME = 4,
    STREAM_PLAYER_WEAPON_FRAME = 5,
    STREAM_ENTITY_BITS = 6,
    STREAM_ENTITY_MORE = 7,
    STREAM_ENTITY_ANGLE = 8,
    STREAM_STAT_INDEX = 9,
    STREAM_STAT_VALUE = 10,
    STREAM_SOUND_CHANNEL = 11,
    STREAM_SOUND_NUMBER = 12,
    STREAM_TEMP_ENTITY_TYPE = 13,
    STREAM_USERCMD = 14,
    STREAM_LZ_LITERAL = 15, /* literal bytes of the blob tokens */

    /* Numeric streams: rANS values, decoded by the walk and the blob tokens. */
    STREAM_PLAYER_ORIGIN = 16,
    STREAM_PLAYER_ANGLE = 17,
    STREAM_ENTITY_ORIGIN = 18,
    STREAM_SOUND_ORIGIN = 19,
    STREAM_TEMP_ENTITY_ORIGIN = 20,
    STREAM_PLAYER_FLOAT_ORIGIN = 21,
    STREAM_ENTITY_FLOAT_ORIGIN = 22,
    STREAM_USERCMD_ANGLE = 23,
    STREAM_LZ_LENGTH = 24,   /* match lengths of the blob tokens, 0 for a literal */
    STREAM_LZ_DISTANCE = 25, /* match distances of the blob tokens */

    /* Blob streams: plain bytes from the blob tokens, consumed by the walker. */
    STREAM_MASK = 26,
    STREAM_HIDDEN_TAG = 27,
    STREAM_HIDDEN_LENGTH = 28,
    STREAM_HIDDEN_TYPE = 29,
    STREAM_PLAYER_NUMBER = 30,
    STREAM_PLAYER_MODEL = 31,
    STREAM_PLAYER_SKIN = 32,
    STREAM_PLAYER_EFFECTS = 33,
    STREAM_ENTITY_HEADER = 34,
    STREAM_ENTITY_GAP = 35,
    STREAM_ENTITY_MODEL = 36,
    STREAM_ENTITY_FRAME = 37,
    STREAM_ENTITY_MISC = 38,
    STREAM_SOUND_MISC = 39,
    STREAM_TEMP_ENTITY_MISC = 40,
    STREAM_RAW = 41,
    STREAM_TAIL = 42,
    STREAM_SET = 43,
    STREAM_HIDDEN_MISC = 44,
    STREAM_SOUND_FLOAT = 45,
    STREAM_TEMP_ENTITY_FLOAT = 46,
    STREAM_GENERIC = 47, /* the id is 47 plus the command byte */

    FIRST_NUMERIC_STREAM = 16,
    FIRST_BLOB_STREAM = 26,
    STREAM_COUNT = 303
};

/* stream_entry is a stream as the stream table of a segment lists it, FORMAT.md 3.1. */
typedef struct stream_entry {
    uint32_t id;
    uint32_t len; /* the body of a structural or numeric stream, the bytes of a blob stream */
} stream_entry;
