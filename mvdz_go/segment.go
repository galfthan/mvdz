package mvdz

import (
	"bytes"
	"encoding/binary"
	"errors"
	"fmt"
	"hash/crc32"
	"io"
)

// segmentReader cuts the demo into segments, FORMAT.md 3.
type segmentReader struct {
	input  io.Reader
	unread []byte
	mode   byte
	isEOF  bool
}

// segment is a part of the demo and how to code it.
type segment struct {
	raw        []byte
	mode       byte
	durationMs uint32
	isFramed   bool
}

// nextSegment is io.EOF after the demo.
func (reader *segmentReader) nextSegment() (segment, error) {
	if !reader.isEOF && len(reader.unread) < maxRawLen {
		window := make([]byte, maxRawLen)
		filled := copy(window, reader.unread)
		count, err := io.ReadFull(reader.input, window[filled:])
		if err == io.EOF || err == io.ErrUnexpectedEOF {
			reader.isEOF = true
		} else if err != nil {
			return segment{}, err
		}
		reader.unread = window[:filled+count]
	}
	if len(reader.unread) == 0 {
		return segment{}, io.EOF
	}
	rawLen := 0
	durationMs := uint32(0)
	for {
		frameLen, isFrame := frameLen(reader.unread[rawLen:])
		if !isFrame {
			break
		}
		frame := reader.unread[rawLen : rawLen+frameLen]
		if newMode, isAnnounced := mode(frame); isAnnounced {
			if rawLen > 0 && reader.mode != newMode {
				break
			}
			reader.mode = newMode
		}
		durationMs += uint32(frame[0])
		rawLen += frameLen
	}
	isFramed := rawLen != 0
	if !isFramed {
		rawLen = len(reader.unread)
		for offset := 1; offset < len(reader.unread); offset++ {
			if hasFrames(reader.unread[offset:]) {
				rawLen = offset
				break
			}
		}
	}
	raw := reader.unread[:rawLen:rawLen]
	reader.unread = reader.unread[rawLen:]
	return segment{raw: raw, mode: reader.mode, durationMs: durationMs, isFramed: isFramed}, nil
}

// encode codes a segment, or stores it when the walk fails or does not
// shrink it; FORMAT.md 3.2. The result decodes to the segment.
func (segment segment) encode() ([]byte, error) {
	coded := segment.raw
	if segment.isFramed {
		walked := bytes.Clone(segment.raw)
		coder := newRangeEncoder()
		err := walk(walked, segment.mode, coder)
		if err != nil && !errors.Is(err, ErrCorrupt) {
			return nil, err
		}
		if err == nil {
			rangeBytes, _ := coder.finish()
			if len(rangeBytes)+1 < len(segment.raw) {
				coded = append([]byte{segment.mode}, rangeBytes...)
			}
		}
	}
	block := appendSegment(nil, segment.raw, segment.durationMs, coded)
	decoded, err := decodeSegment(block[lenFieldSize:])
	if err != nil || !bytes.Equal(decoded, segment.raw) {
		return nil, fmt.Errorf("%w: segment self-check", ErrInternal)
	}
	return block, nil
}

// decodeSegment is FORMAT.md 2: fields the segment fields, then the coded
// bytes.
func decodeSegment(fields []byte) ([]byte, error) {
	rawLen := binary.LittleEndian.Uint32(fields)
	segmentCRC32 := binary.LittleEndian.Uint32(fields[8:])
	if rawLen == 0 {
		return nil, corrupt("empty segment")
	}
	if rawLen > maxRawLen {
		return nil, corrupt("segment too large")
	}
	coded := fields[segmentFieldsSize:]
	raw := make([]byte, rawLen)
	if len(coded) == len(raw) {
		copy(raw, coded)
	} else {
		if len(coded) == 0 {
			return nil, corrupt("mode")
		}
		mode := coded[0]
		if mode > 2 || len(coded) > len(raw) {
			return nil, corrupt("segment mode")
		}
		coder, err := newRangeDecoder(coded[1:])
		if err != nil {
			return nil, err
		}
		if err := walk(raw, mode, coder); err != nil {
			return nil, err
		}
		if _, err := coder.finish(); err != nil {
			return nil, err
		}
	}
	if crc32.ChecksumIEEE(raw) != segmentCRC32 {
		return nil, corrupt("segment checksum")
	}
	return raw, nil
}

// hasFrames is whether eight whole frames start source.
func hasFrames(source []byte) bool {
	for range 8 {
		frameLen, isFrame := frameLen(source)
		if !isFrame {
			return false
		}
		source = source[frameLen:]
	}
	return true
}
