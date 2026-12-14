package mvdz

import (
	"errors"
	"fmt"
	"math"
	"testing"
)

// FORMAT.md 6.4: the widest buckets wrap, and the mantissa bits come from
// the state, the low 16 first. The only symbol of a table needs no table.
func TestNumericValue(test *testing.T) {
	cases := []struct {
		bucket   uint8
		body     []byte
		expected int32
	}{
		{0, []byte{1, 0, 0, 0}, 0},
		{1, []byte{1, 0, 0, 0}, 1},
		{2, []byte{1, 0, 0, 0}, -1},
		{5, []byte{4, 0, 0b10, 0}, 6},
		{6, []byte{4, 0, 0b01, 0}, -5},
		{63, []byte{0, 0x80, 0xff, 0xff, 0xff, 0x7f}, -1},
		{63, []byte{0, 0x80, 0, 0, 0, 0}, -1 << 31},
		{64, []byte{0, 0x80, 0, 0, 0, 0}, -1 << 31},
		{64, []byte{0, 0x80, 0xff, 0xff, 0xff, 0x7f}, 1},
	}
	for _, valueCase := range cases {
		test.Run(fmt.Sprintf("bucket %d to %d", valueCase.bucket, valueCase.expected), func(test *testing.T) {
			quantized := make([]byte, numericAlphabetSize)
			quantized[valueCase.bucket] = 1
			var model decoderModel
			model.fallback = model.appendTable(quantized)
			if model.fallback != entrySingle|uint32(valueCase.bucket) {
				test.Fatalf("entry %#x", model.fallback)
			}
			decoder, err := newStreamDecoder(&model, valueCase.body)
			if err != nil {
				test.Fatal(err)
			}
			value, isDecoded := decoder.value(0)
			if !isDecoded || value != valueCase.expected || !decoder.isDone() {
				test.Errorf("got %d (decoded %v, done %v)", value, isDecoded, decoder.isDone())
			}
		})
	}
}

// A table of several symbols takes the memory the model reserves; one of a
// single symbol takes none.
func TestDecoderModelTables(test *testing.T) {
	rawModel := func(presentCount int) []byte {
		raw := make([]byte, ownCountSize+numericAlphabetSize)
		for symbol := range presentCount {
			raw[ownCountSize+symbol] = 1
		}
		return raw
	}

	single, err := newDecoderModel(rawModel(1), numericAlphabetSize, &tableMemory{max: 0})
	if err != nil {
		test.Fatal(err)
	}
	if single.fallback != entrySingle || len(single.pool) != 0 {
		test.Errorf("single: entry %#x, pool %d", single.fallback, len(single.pool))
	}

	several, err := newDecoderModel(rawModel(65), numericAlphabetSize, &tableMemory{max: math.MaxInt64})
	if err != nil {
		test.Fatal(err)
	}
	if len(several.pool) != 65 {
		test.Errorf("several: pool %d", len(several.pool))
	}
	reserved := int64(4 * (rangeCount + len(several.pool)))
	if _, err := newDecoderModel(rawModel(65), numericAlphabetSize, &tableMemory{max: reserved}); err != nil {
		test.Errorf("at the reservation: %v", err)
	}
	_, err = newDecoderModel(rawModel(65), numericAlphabetSize, &tableMemory{max: reserved - 1})
	if !errors.Is(err, ErrMemoryLimit) || err.Error() != "mvdz: memory limit: models" {
		test.Errorf("a byte under the reservation: got %v", err)
	}
}

// Every slot of a decoder table gives the symbol, first slot and frequency
// that the encoder's table has, also where ranges are shared and at the
// widest table.
func TestDecoderTablesMatchTheEncoderTables(test *testing.T) {
	state := uint32(1)
	next := func(below uint32) uint32 {
		state = state*1_103_515_245 + 12_345
		return state >> 16 % below
	}
	for _, alphabetSize := range []int{numericAlphabetSize, structuralAlphabetSize} {
		for round := range 200 {
			// from two symbols to all of them, from equal counts to one that dominates
			presentPercent := []uint32{3, 20, 60, 100}[round%4]
			quantized := make([]byte, alphabetSize)
			for symbol := range quantized {
				isPresent := next(100) < presentPercent
				if isPresent {
					quantized[symbol] = byte(1 + next(1+uint32(round)%65))
				}
			}
			quantized[0] = 1
			quantized[alphabetSize-1] = maxQuantized
			var model decoderModel
			entry := model.appendTable(quantized)
			table := newRansTable(quantized)
			symbol := 0
			for slot := range uint32(frequencyTotal) {
				for uint32(table[symbol+1]) <= slot {
					symbol++
				}
				start, frequency := table.find(uint8(symbol))
				expected := uint32(symbol) | start<<firstSlotShift | frequency<<frequencyShift
				if descriptor := model.descriptor(entry, slot); descriptor != expected {
					test.Fatalf("%d symbols, round %d, slot %d: got %#x, want %#x", alphabetSize, round, slot, descriptor, expected)
				}
			}
		}
	}
}

// Context 0 of the numeric stream always codes one value: the only symbol
// of its table. The structural stream has tables of every symbol.
func TestStreamRoundTrip(test *testing.T) {
	numeric := make([]codedValue, 40_000)
	structural := make([]codedValue, 40_000)
	for index := range numeric {
		context := index % 2
		numeric[index] = codedValue{uint16(context), int32(context * (index%3 - 1))}
		structural[index] = codedValue{uint16(context), int32(index * 7 % 256)}
	}
	// mantissas of 16, 17 and 31 bits
	for _, wide := range []int32{65_536, -131_071, 131_072, math.MaxInt32, math.MinInt32} {
		numeric = append(numeric, codedValue{1, wide})
	}
	cases := []struct {
		name         string
		values       []codedValue
		alphabetSize int
		isNumeric    bool
	}{
		{name: "numeric", values: numeric, alphabetSize: numericAlphabetSize, isNumeric: true},
		{name: "structural", values: structural, alphabetSize: structuralAlphabetSize},
	}
	for _, streamCase := range cases {
		test.Run(streamCase.name, func(test *testing.T) {
			tally := streamTally{alphabetSize: streamCase.alphabetSize}
			tally.add(streamCase.values, streamCase.isNumeric)
			model := tally.model(streamTableCost)
			decoderModel, err := newDecoderModel(model.raw, streamCase.alphabetSize, &tableMemory{max: math.MaxInt64})
			if err != nil {
				test.Fatal(err)
			}
			body, isEncoded := encodeStream(model, streamCase.values, streamCase.isNumeric)
			if !isEncoded {
				test.Fatal("a symbol has no code")
			}
			decoder, err := newStreamDecoder(decoderModel, body)
			if err != nil {
				test.Fatal(err)
			}
			for index, coded := range streamCase.values {
				value, isDecoded := int32(0), false
				if streamCase.isNumeric {
					value, isDecoded = decoder.value(coded.context)
				} else {
					var symbol uint8
					symbol, isDecoded = decoder.symbol(coded.context)
					value = int32(symbol)
				}
				if !isDecoded || value != coded.value {
					test.Fatalf("value %d: got %d (decoded %v), want %d", index, value, isDecoded, coded.value)
				}
			}
			if !decoder.isDone() {
				test.Error("the stream is not done")
			}
		})
	}
}
