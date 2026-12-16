package mvdz

import (
	"bytes"
	"encoding/binary"
	"errors"
	"fmt"
	"hash/crc32"
	"io"
)

// segmentReader cuts the demo into segments, FORMAT.md 3.2. The walk of step
// 2 runs in segment.encode.
type segmentReader struct {
	input  io.Reader
	window []byte // the unread bytes at its start
	unread int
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
	if reader.window == nil {
		reader.window = make([]byte, maxRawLen)
	}
	if !reader.isEOF && reader.unread < maxRawLen {
		count, err := io.ReadFull(reader.input, reader.window[reader.unread:])
		if err == io.EOF || err == io.ErrUnexpectedEOF {
			reader.isEOF = true
		} else if err != nil {
			return segment{}, err
		}
		reader.unread += count
	}
	window := reader.window[:reader.unread]
	if len(window) == 0 {
		return segment{}, io.EOF
	}
	rawLen := 0
	durationMs := uint32(0)
	for {
		frameLen, isFrame := frameLen(window[rawLen:])
		if !isFrame {
			break
		}
		if newMode, isAnnounced := mode(window[rawLen : rawLen+frameLen]); isAnnounced {
			if rawLen > 0 && reader.mode != newMode {
				break
			}
			reader.mode = newMode
		}
		durationMs += uint32(window[rawLen])
		rawLen += frameLen
	}
	isFramed := rawLen != 0
	if !isFramed {
		rawLen = len(window)
		for offset := 1; offset < len(window); offset++ {
			if hasFrames(window[offset:]) {
				rawLen = offset
				break
			}
		}
	}
	raw := bytes.Clone(window[:rawLen])
	reader.unread = copy(reader.window, window[rawLen:])
	return segment{raw: raw, mode: reader.mode, durationMs: durationMs, isFramed: isFramed}, nil
}

// encode codes a segment, or stores it when coding does not shrink it,
// FORMAT.md 3.2. A walk over whole frames cannot fail. The block decodes to
// the segment.
func (segment segment) encode() ([]byte, error) {
	raw := segment.raw
	coded := raw
	if segment.isFramed {
		coder := newRangeEncoder()
		err := walk(bytes.Clone(raw), segment.mode, coder)
		if err == nil {
			rangeBytes, _ := coder.finish()
			if len(rangeBytes)+1 < len(raw) {
				coded = append([]byte{segment.mode}, rangeBytes...)
			}
		}
		coder.release()
		if errors.Is(err, ErrCorrupt) {
			return nil, fmt.Errorf("%w: segment walk", ErrInternal)
		}
		if err != nil {
			return nil, err
		}
	}
	block := appendSegment(nil, raw, segment.durationMs, coded)
	decoded, err := decodeSegment(block[lenFieldSize:])
	if err != nil || !bytes.Equal(decoded, raw) {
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
		if len(coded) > len(raw) {
			return nil, corrupt("coded length")
		}
		if mode > 2 {
			return nil, corrupt("segment mode")
		}
		coder, err := newRangeDecoder(coded[1:])
		if err != nil {
			return nil, err
		}
		err = walk(raw, mode, coder)
		if err == nil {
			_, err = coder.finish()
		}
		coder.release()
		if err != nil {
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
