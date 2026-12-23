package mvdz

import (
	"errors"
	"math"
	"math/rand/v2"
	"testing"
)

func TestSymbolsAndSignedExtremes(test *testing.T) {
	random := rand.New(rand.NewPCG(1, 2))
	values := []int32{0, 1, -1, 65536, -131071, 131072, math.MaxInt32, math.MinInt32}
	for range 40000 {
		values = append(values, int32(random.Uint32()))
	}
	encoder := newRangeEncoder()
	for index, value := range values {
		if _, err := encoder.symbol(fieldPlain, index, byte(value)); err != nil {
			test.Fatal(err)
		}
		if _, err := encoder.residual(fieldUserAngle, index%5, value); err != nil {
			test.Fatal(err)
		}
	}
	rangeBytes, _ := encoder.finish()
	decoder, err := newRangeDecoder(rangeBytes)
	if err != nil {
		test.Fatal(err)
	}
	for index, value := range values {
		if symbol, err := decoder.symbol(fieldPlain, index, 0); err != nil || symbol != byte(value) {
			test.Fatalf("symbol %d: got %d and %v, want %d", index, symbol, err, byte(value))
		}
		if residual, err := decoder.residual(fieldUserAngle, index%5, 0); err != nil || residual != value {
			test.Fatalf("residual %d: got %d and %v, want %d", index, residual, err, value)
		}
	}
	if _, err := decoder.finish(); err != nil {
		test.Error(err)
	}
}

func TestRangeLimits(test *testing.T) {
	if _, err := newRangeDecoder(make([]byte, 3)); !errors.Is(err, ErrCorrupt) {
		test.Errorf("three state bytes: %v", err)
	}
	for _, body := range [][]byte{make([]byte, 5), {0, 0, 0, 1}} {
		decoder, err := newRangeDecoder(body)
		if err != nil {
			test.Fatal(err)
		}
		if _, err := decoder.finish(); !errors.Is(err, ErrCorrupt) {
			test.Errorf("%x: ends", body)
		}
	}
	decoder, err := newRangeDecoder([]byte{255, 255, 255, 255, 255, 255, 255, 255})
	if err != nil {
		test.Fatal(err)
	}
	if _, err := decoder.symbol(fieldCommand, 0, 0); !errors.Is(err, ErrCorrupt) {
		test.Errorf("a slot past the total: %v", err)
	}
	full := &rangeCoder{}
	current := &row{}
	for symbol := range 256 {
		if _, err := current.add(full, byte(symbol)); err != nil {
			test.Fatal(err)
		}
	}
	if _, err := current.add(full, 255); !errors.Is(err, ErrCorrupt) {
		test.Errorf("a duplicate: %v", err)
	}
	encoder := newRangeEncoder()
	if _, err := encoder.symbol(fieldPlayerAngle, 0, 65); err != nil {
		test.Fatal(err)
	}
	rangeBytes, _ := encoder.finish()
	if decoder, err = newRangeDecoder(rangeBytes); err != nil {
		test.Fatal(err)
	}
	if _, err := decoder.residual(fieldPlayerAngle, 0, 0); !errors.Is(err, ErrCorrupt) {
		test.Errorf("bucket 65: %v", err)
	}
}
