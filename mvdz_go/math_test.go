package mvdz

import (
	"hash/crc32"
	"testing"
)

// FORMAT.md 1
func TestCRC32CheckValue(test *testing.T) {
	if checksum := crc32.ChecksumIEEE([]byte("123456789")); checksum != 0xCBF43926 {
		test.Errorf("got %#x", checksum)
	}
}

func TestBucket(test *testing.T) {
	cases := []struct {
		value    int32
		expected byte
	}{
		{0, 0}, {1, 1}, {-1, 2}, {2, 3}, {3, 3}, {-3, 4}, {4, 5}, {-128, 16}, {127, 13},
		{1<<31 - 1, 61}, {-(1<<31 - 1), 62}, {-1 << 31, 64},
	}
	for _, bucketCase := range cases {
		if found := bucket(bucketCase.value); found != bucketCase.expected {
			test.Errorf("bucket(%d) = %d, want %d", bucketCase.value, found, bucketCase.expected)
		}
	}
}

func TestGridAngles(test *testing.T) {
	// 0.0, 45/8192, 91 * 45/8192, 45.0, 90.0, 32767 * 45/8192, -180.0, -45/8192
	cases := []struct {
		grid     uint16
		expected uint32
	}{
		{0, 0}, {1, 0x3bb40000}, {91, 0x3efff000}, {8192, 0x42340000}, {16384, 0x42b40000},
		{32767, 0x4333fe98}, {0x8000, 0xc3340000}, {0xffff, 0xbbb40000},
	}
	for _, angleCase := range cases {
		if angleBits := gridToFloat32Bits(angleCase.grid); angleBits != angleCase.expected {
			test.Errorf("gridToFloat32Bits(%d) = %#x, want %#x", angleCase.grid, angleBits, angleCase.expected)
		}
	}
	for grid := range 1 << 16 {
		if found, isOnGrid := gridFromFloat32Bits(gridToFloat32Bits(uint16(grid))); !isOnGrid || int(found) != grid {
			test.Errorf("gridFromFloat32Bits(gridToFloat32Bits(%d)) = %d, %t", grid, found, isOnGrid)
		}
	}
	// -0.0, +180.0, 1.2345, one bit off 45/8192, the smallest subnormal, infinity, NaN
	offGrid := []uint32{0x80000000, 0x43340000, 0x3f9e0419, 0x3bb40001, 1, 0x7f800000, 0x7fc00000}
	for _, angleBits := range offGrid {
		if _, isOnGrid := gridFromFloat32Bits(angleBits); isOnGrid {
			test.Errorf("gridFromFloat32Bits(%#x) is on the grid", angleBits)
		}
	}
}
