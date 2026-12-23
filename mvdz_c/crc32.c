/* CRC-32 as in zlib, FORMAT.md 1; crc is 0 for the first block. Slicing-by-8:
 * slices[slice][byte] is the CRC-32 of the byte followed by slice zero bytes. */
typedef struct crc32_tables {
    uint32_t slices[8][256];
} crc32_tables;

static void new_crc32_tables(crc32_tables *tables) {
    for (uint32_t byte = 0; byte < 256; byte++) {
        uint32_t crc = byte;
        for (int bit = 0; bit < 8; bit++) {
            crc = (crc & 1) != 0 ? 0xedb88320u ^ crc >> 1 : crc >> 1;
        }
        tables->slices[0][byte] = crc;
    }
    for (int slice = 1; slice < 8; slice++) {
        for (int byte = 0; byte < 256; byte++) {
            uint32_t previous = tables->slices[slice - 1][byte];
            tables->slices[slice][byte] = previous >> 8 ^ tables->slices[0][previous & 0xff];
        }
    }
}

static uint32_t crc32_update(const crc32_tables *tables, uint32_t crc, const uint8_t *data,
                             size_t len) {
    const uint32_t (*slices)[256] = tables->slices;
    crc = ~crc;
    for (; len >= 8; data += 8, len -= 8) {
        uint32_t low = le_uint32(data) ^ crc;
        uint32_t high = le_uint32(data + 4);
        crc = slices[7][low & 0xff] ^ slices[6][low >> 8 & 0xff] ^ slices[5][low >> 16 & 0xff] ^
              slices[4][low >> 24] ^ slices[3][high & 0xff] ^ slices[2][high >> 8 & 0xff] ^
              slices[1][high >> 16 & 0xff] ^ slices[0][high >> 24];
    }
    for (size_t index = 0; index < len; index++) {
        crc = slices[0][(crc ^ data[index]) & 0xff] ^ crc >> 8;
    }
    return ~crc;
}
