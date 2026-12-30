package mvdz

import (
	"encoding/binary"
	"sync"
)

// field is a model family, FORMAT.md 4. The values are not serialized.
type field int

const (
	fieldTime field = iota
	fieldType
	fieldLength
	fieldMask
	fieldCommand
	fieldPlayer
	fieldFlags
	fieldFrame
	fieldPlayerOrigin
	fieldPlayerAngle
	fieldHeader
	fieldGap
	fieldBits
	fieldMore
	fieldEntityFrame
	fieldEntityOrigin
	fieldEntityAngle
	fieldStatIndex
	fieldStatValue
	fieldChannel
	fieldSound
	fieldSoundOrigin
	fieldEffect
	fieldTempOrigin
	fieldUser
	fieldUserByte
	fieldUserAngle
	fieldUpdateTime
	fieldUpdateIndex
	fieldUpdateExtra
	fieldUpdateFields
	fieldUpdateByte
	fieldSpeed
	fieldPlain
)

// axisContextCount is the count of the contexts of axis, FORMAT.md 6.
const axisContextCount = (2*16+15)*24 + 23 + 1

// contextCount is the table of FORMAT.md 4.2.
var contextCount = [fieldPlain + 1]int{
	fieldTime:         4096,
	fieldType:         512,
	fieldLength:       3,
	fieldMask:         4,
	fieldCommand:      4096,
	fieldPlayer:       256,
	fieldFlags:        512,
	fieldFrame:        2048,
	fieldPlayerOrigin: axisContextCount,
	fieldPlayerAngle:  axisContextCount,
	fieldHeader:       1,
	fieldGap:          256,
	fieldBits:         256,
	fieldMore:         258,
	fieldEntityFrame:  1,
	fieldEntityOrigin: axisContextCount,
	fieldEntityAngle:  axisContextCount,
	fieldStatIndex:    1,
	fieldStatValue:    256,
	fieldChannel:      4,
	fieldSound:        8,
	fieldSoundOrigin:  256,
	fieldEffect:       1,
	fieldTempOrigin:   15,
	fieldUser:         1024,
	fieldUserByte:     2560,
	fieldUserAngle:    axisContextCount,
	fieldUpdateTime:   16 * 24,
	fieldUpdateIndex:  4,
	fieldUpdateExtra:  4,
	fieldUpdateFields: 1024,
	fieldUpdateByte:   2560,
	fieldSpeed:        axisContextCount,
	fieldPlain:        1 << 16,
}

// rangeCoder is the one adaptive range stream of a segment, FORMAT.md 4. The
// same code runs in both directions: encoding takes each symbol from source,
// decoding ignores source and returns the symbol read.
type rangeCoder struct {
	isEncode bool
	fallback [fieldPlain + 1]row
	models   [fieldPlain + 1][]row
	// The entries of all rows: a byte below its frequency.
	entries  []uint32
	interval interval
}

// coders keeps the models of finished segments: a segment of a few bytes
// would otherwise allocate and clear megabytes of rows.
var coders = sync.Pool{New: func() any { return new(rangeCoder) }}

// newRangeEncoder is given back with release once its range bytes are copied.
func newRangeEncoder() *rangeCoder {
	coder := emptyCoder()
	coder.isEncode = true
	coder.interval = interval{output: coder.interval.output[:0], width: 1<<32 - 1}
	return coder
}

// newRangeDecoder is given back with release.
func newRangeDecoder(body []byte) (*rangeCoder, error) {
	if len(body) < 4 {
		return nil, corrupt("range state")
	}
	coder := emptyCoder()
	coder.interval = interval{
		input: body[4:],
		value: binary.BigEndian.Uint32(body),
		width: 1<<32 - 1,
	}
	return coder, nil
}

func emptyCoder() *rangeCoder {
	coder := coders.Get().(*rangeCoder)
	coder.isEncode = false
	coder.fallback = [fieldPlain + 1]row{}
	for index := range coder.models {
		coder.models[index] = coder.models[index][:0]
	}
	coder.entries = coder.entries[:0]
	return coder
}

func (coder *rangeCoder) release() {
	coders.Put(coder)
}

// finish gives the encoder's range bytes, or checks the decoder's end.
func (coder *rangeCoder) finish() ([]byte, error) {
	if coder.isEncode {
		return binary.BigEndian.AppendUint32(coder.interval.output, coder.interval.value), nil
	}
	if coder.interval.value != 0 || len(coder.interval.input) != 0 {
		return nil, corrupt("range end")
	}
	return nil, nil
}

// symbol is FORMAT.md 4.2: the row of the context, the fallback row of the
// field, then eight bits.
func (coder *rangeCoder) symbol(field field, context int, source byte) (byte, error) {
	if context >= contextCount[field] {
		return 0, corrupt("context")
	}
	rows := coder.models[field]
	if context >= len(rows) {
		rows = append(rows, make([]row, context+1-len(rows))...)
		coder.models[field] = rows
	}
	current := &rows[context]
	symbol, isHit, err := current.code(coder, source)
	if err != nil || isHit {
		return symbol, err
	}
	fallback := &coder.fallback[field]
	symbol, isHit, err = fallback.code(coder, source)
	if err != nil {
		return 0, err
	}
	if !isHit {
		bits, err := coder.interval.bits(coder.isEncode, 8, uint32(source))
		if err != nil {
			return 0, err
		}
		if symbol, err = fallback.add(coder, byte(bits)); err != nil {
			return 0, err
		}
	}
	return current.add(coder, symbol)
}

// residual is FORMAT.md 4.3.
func (coder *rangeCoder) residual(field field, context int, source int32) (int32, error) {
	magnitude := uint32(source)
	if source < 0 {
		magnitude = -magnitude
	}
	symbol, err := coder.symbol(field, context, bucket(source))
	if err != nil {
		return 0, err
	}
	if symbol > 64 {
		return 0, corrupt("residual bucket")
	}
	if symbol == 0 {
		return 0, nil
	}
	exponent := uint32(symbol-1) / 2
	value, err := coder.interval.bits(coder.isEncode, min(exponent, 16), magnitude)
	if err != nil {
		return 0, err
	}
	if exponent > 16 {
		high, err := coder.interval.bits(coder.isEncode, exponent-16, magnitude>>16)
		if err != nil {
			return 0, err
		}
		value |= high << 16
	}
	if exponent == 31 && (symbol != 64 || value != 0) {
		return 0, corrupt("residual magnitude")
	}
	signed := int32(value | 1<<exponent)
	if symbol&1 == 0 {
		signed = -signed
	}
	return signed, nil
}

// row keeps byte counts in order of first appearance, FORMAT.md 4.2. Its
// entries are coder.entries[start : start+len].
type row struct {
	total    uint32
	start    uint32
	len      uint16
	capacity uint16
}

// code codes a byte of the row or the escape; false for the escape, which
// an empty row codes without an interval operation.
func (current *row) code(coder *rangeCoder, source byte) (byte, bool, error) {
	if current.total == 0 {
		return 0, false, nil
	}
	interval := &coder.interval
	unit := interval.width / current.total
	entries := coder.entries[current.start : current.start+uint32(current.len)]
	start := uint32(0)
	for index, entry := range entries {
		frequency := entry >> 8
		end := start + frequency
		isHit := interval.value < unit*end
		if coder.isEncode {
			isHit = byte(entry) == source
		}
		if isHit {
			if err := interval.narrow(coder.isEncode, unit*start, unit*frequency); err != nil {
				return 0, false, err
			}
			entries[index] += 2 << 8
			current.total += 2
			return byte(entry), true, nil
		}
		start = end
	}
	return 0, false, interval.narrow(coder.isEncode, unit*start, unit*(current.total-start))
}

// add appends a byte the row escaped, with count 1.
func (current *row) add(coder *rangeCoder, symbol byte) (byte, error) {
	start, count := current.start, uint32(current.len)
	if !coder.isEncode {
		for _, entry := range coder.entries[start : start+count] {
			if byte(entry) == symbol {
				return 0, corrupt("duplicate symbol")
			}
		}
	}
	if current.len == current.capacity {
		current.capacity = max(current.capacity*2, 2)
		current.start = uint32(len(coder.entries))
		coder.entries = append(coder.entries, coder.entries[start:start+count]...)
		coder.entries = append(coder.entries, make([]uint32, uint32(current.capacity)-count)...)
	}
	coder.entries[current.start+count] = uint32(symbol) | 1<<8
	current.len++
	current.total += 2
	return symbol, nil
}

// interval is the coder state of FORMAT.md 4.1: value is the encoder's low
// word, or the decoder's offset from low.
type interval struct {
	input  []byte
	output []byte
	value  uint32
	width  uint32
}

// bits codes count uniform bits, FORMAT.md 4.1.
func (interval *interval) bits(isEncode bool, count uint32, source uint32) (uint32, error) {
	unit := interval.width >> count
	value := source & (1<<count - 1)
	if !isEncode {
		value = interval.value / unit
	}
	if value >= 1<<count {
		return 0, corrupt("range bits")
	}
	return value, interval.narrow(isEncode, unit*value, unit)
}

// narrow keeps the slots from offset, width wide, and renormalizes.
func (interval *interval) narrow(isEncode bool, offset, width uint32) error {
	if isEncode {
		low := interval.value + offset
		if low < offset {
			for index := len(interval.output) - 1; index >= 0; index-- {
				interval.output[index]++
				if interval.output[index] != 0 {
					break
				}
			}
		}
		interval.value = low
	} else {
		interval.value -= offset
		if interval.value >= width {
			return corrupt("range interval")
		}
	}
	interval.width = width
	for interval.width < 1<<24 {
		if isEncode {
			interval.output = append(interval.output, byte(interval.value>>24))
			interval.value <<= 8
		} else {
			if len(interval.input) == 0 {
				return corrupt("range input")
			}
			interval.value = interval.value<<8 | uint32(interval.input[0])
			interval.input = interval.input[1:]
		}
		interval.width <<= 8
	}
	return nil
}
