package mvdz

import "encoding/binary"

// Only the frame envelope and a width hint from a leading server data.

const (
	demSet            = 2
	demMultiple       = 3
	svcTempEntity     = 23
	svcPlayerInfo     = 42
	svcPacketEntities = 47
	svcEntityUpdates  = 86
)

// frameLen is the length of the frame at the start of source, FORMAT.md 3.1;
// false for no frame.
func frameLen(source []byte) (int, bool) {
	if len(source) < 2 {
		return 0, false
	}
	offset := 2
	switch source[1] & 7 {
	case demSet:
		return 10, len(source) >= 10
	case demMultiple:
		offset = 6
	case 1, 4, 5, 6:
	default:
		return 0, false
	}
	if len(source) < offset+4 {
		return 0, false
	}
	payloadLen := binary.LittleEndian.Uint32(source[offset:])
	if uint64(payloadLen) > uint64(len(source)-offset-4) {
		return 0, false
	}
	return offset + 4 + int(payloadLen), true
}

// announcedMode is the mode a frame announces, FORMAT.md 3.1; false for none.
func announcedMode(frame []byte) (mode, bool) {
	const (
		svcServerData         = 11
		protocolVersion       = 28
		fteFloatCoords        = 1 << 15
		mvd1FloatCoords       = 1 << 0
		fte2ReplacementDeltas = 1 << 3
		fteExtensions         = 'F' | 'T'<<8 | 'E'<<16 | 'X'<<24
		fte2Extensions        = 'F' | 'T'<<8 | 'E'<<16 | '2'<<24
		mvd1Extensions        = 'M' | 'V'<<8 | 'D'<<16 | '1'<<24
		serverDataOffset      = 7
	)
	frameType := frame[1] & 7
	if len(frame) < serverDataOffset || frame[6] != svcServerData || frameType != 6 && frameType != 1 {
		return mode{}, false
	}
	body := frame[serverDataOffset:]
	mode := mode{}
	for {
		if len(body) < 4 {
			return mode, false
		}
		version := binary.LittleEndian.Uint32(body)
		if version == protocolVersion {
			return mode, true
		}
		if len(body) < 8 {
			return mode, false
		}
		flags := binary.LittleEndian.Uint32(body[4:])
		body = body[8:]
		if version == fteExtensions && flags&fteFloatCoords != 0 {
			mode.widths = widthsLongAngles
		}
		if version == fte2Extensions && flags&fte2ReplacementDeltas != 0 {
			mode.hasUpdates = true
		}
		if version == mvd1Extensions && flags&mvd1FloatCoords != 0 {
			mode.widths = max(mode.widths, widthsLongCoords)
		}
	}
}

// mode is the mode byte of a coded segment, FORMAT.md 2. hasUpdates is
// whether command 86 exists.
type mode struct {
	widths     widths
	hasUpdates bool
}

// modeFromByte is false for a byte that is no mode.
func modeFromByte(value byte) (mode, bool) {
	if value >= 2*widthsCount {
		return mode{}, false
	}
	return mode{widths: widths(value % widthsCount), hasUpdates: value >= widthsCount}, true
}

func (mode mode) byte() byte {
	if mode.hasUpdates {
		return byte(mode.widths) + widthsCount
	}
	return byte(mode.widths)
}

func (mode mode) coordSize() int {
	if mode.widths == widthsShort {
		return 2
	}
	return 4
}

// angleSize is of entity angles.
func (mode mode) angleSize() int {
	if mode.widths == widthsLongAngles {
		return 2
	}
	return 1
}

// widths are in the order of the mode byte; long angles come with long
// coordinates.
type widths byte

const (
	widthsShort widths = iota
	widthsLongCoords
	widthsLongAngles
	widthsCount = iota
)
