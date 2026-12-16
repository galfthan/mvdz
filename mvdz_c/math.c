static uint32_t bit_length(uint32_t value) {
    uint32_t width = 0;
    while (value != 0) {
        value >>= 1;
        width++;
    }
    return width;
}

/* The magnitude of a two's complement value: 2^31 for INT32_MIN. */
static uint32_t magnitude(int32_t value) {
    uint32_t bits = (uint32_t)value;
    return value < 0 ? 0 - bits : bits;
}

/* FORMAT.md 4.3 */
static uint32_t bucket(int32_t value) {
    if (value == 0) {
        return 0;
    }
    return 2 * bit_length(magnitude(value)) - 1 + (value < 0 ? 1u : 0u);
}

/* The low size_bits of bits as a signed value, by sign extension without signed shifts. */
static int32_t sign_extend(uint32_t bits, uint32_t size_bits) {
    uint32_t sign = UINT32_C(1) << (size_bits - 1);
    uint32_t low = size_bits == 32 ? bits : bits & ((sign << 1) - 1);
    uint32_t extended = (low ^ sign) - sign;
    return (int32_t)extended;
}

/* The f32 bits of grid * 45/8192, FORMAT.md 7.4. It is exact: |grid| * 45 has at most
 * 21 bits. */
static uint32_t grid_to_f32_bits(uint16_t grid) {
    if (grid == 0) {
        return 0;
    }
    bool is_negative = grid >= 0x8000;
    uint32_t grid_magnitude = is_negative ? 0x10000u - grid : grid;
    uint32_t product = grid_magnitude * 45;
    uint32_t width = bit_length(product);
    uint32_t exponent = width + 113;
    uint32_t fraction = (product << (24 - width)) & 0x7fffff;
    return (is_negative ? UINT32_C(1) << 31 : 0) | exponent << 23 | fraction;
}

/* The inverse of grid_to_f32_bits, FORMAT.md 7.4; false for -0.0, NaN, +180 and anything else
 * off the grid. */
static bool grid_from_f32_bits(uint32_t angle_bits, uint16_t *grid) {
    /* The float is significand * 2^(exponent - 150): 8192 times it is significand >> shift. */
    enum { SHIFT_BIAS = 150 - 13 };
    uint32_t exponent = angle_bits >> 23 & 255;
    if (exponent > SHIFT_BIAS) {
        return false;
    }
    uint32_t shift = SHIFT_BIAS - exponent;
    uint32_t significand = (angle_bits & 0x7fffff) | UINT32_C(1) << 23;
    uint16_t grid_magnitude = shift < 32 ? (uint16_t)((significand >> shift) / 45) : 0;
    uint16_t candidate =
        angle_bits >> 31 != 0 ? (uint16_t)(0x10000u - grid_magnitude) : grid_magnitude;
    if (grid_to_f32_bits(candidate) != angle_bits) {
        return false;
    }
    *grid = candidate;
    return true;
}
