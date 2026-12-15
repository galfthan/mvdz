package mvdz

import "math/bits"

// bucket is the residual bucket of FORMAT.md 4.3: 0 for zero, else twice the
// bit length of the magnitude, less one, plus one for a negative value.
func bucket(value int32) byte {
	if value == 0 {
		return 0
	}
	magnitude := uint32(value)
	sign := 0
	if value < 0 {
		magnitude = -magnitude
		sign = 1
	}
	return byte(2*bits.Len32(magnitude) - 1 + sign)
}

// gridFromFloat32Bits is the inverse of gridToFloat32Bits, FORMAT.md 7.4;
// false for -0.0, NaN, +180 and anything else off the grid.
func gridFromFloat32Bits(angleBits uint32) (uint16, bool) {
	// The float is significand * 2^(exponent - 150): 8192 times it is
	// significand >> shift.
	const shiftBias = 150 - 13
	exponent := (angleBits >> 23) & 0xff
	if exponent > shiftBias {
		return 0, false
	}
	significand := (angleBits & 0x7fffff) | 1<<23
	magnitude := uint16((significand >> (shiftBias - exponent)) / 45)
	grid := magnitude
	if angleBits>>31 != 0 {
		grid = -magnitude
	}
	return grid, gridToFloat32Bits(grid) == angleBits
}

// gridToFloat32Bits is the float bits of grid * 45/8192, FORMAT.md 7.4. It is
// exact: |grid| * 45 has at most 21 bits.
func gridToFloat32Bits(grid uint16) uint32 {
	value := int32(int16(grid))
	if value == 0 {
		return 0
	}
	sign := uint32(0)
	if value < 0 {
		sign = 1
		value = -value
	}
	magnitude := uint32(value) * 45
	width := uint32(bits.Len32(magnitude))
	// magnitude * 2^-13 with its highest bit as the implicit one: 127 + width - 1 - 13
	exponent := width + 113
	fraction := (magnitude << (24 - width)) & 0x7fffff
	return sign<<31 | exponent<<23 | fraction
}
