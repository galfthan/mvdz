static uint16_t le_uint16(const uint8_t *field) {
    return (uint16_t)(field[0] | field[1] << 8);
}

static uint32_t le_uint32(const uint8_t *field) {
    return (uint32_t)field[0] | (uint32_t)field[1] << 8 | (uint32_t)field[2] << 16 |
           (uint32_t)field[3] << 24;
}

static uint64_t le_uint64(const uint8_t *field) {
    return (uint64_t)le_uint32(field) | (uint64_t)le_uint32(field + 4) << 32;
}

static void put_le_uint32(uint8_t *field, uint32_t value) {
    field[0] = (uint8_t)value;
    field[1] = (uint8_t)(value >> 8);
    field[2] = (uint8_t)(value >> 16);
    field[3] = (uint8_t)(value >> 24);
}

static void put_le_uint64(uint8_t *field, uint64_t value) {
    put_le_uint32(field, (uint32_t)value);
    put_le_uint32(field + 4, (uint32_t)(value >> 32));
}
