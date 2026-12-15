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
	input        io.Reader
	unread       []byte
	mode         byte
	isEOF        bool
	isStoredNext bool
}

// segment is a part of the demo and how to code it.
type segment struct {
	raw      []byte
	mode     byte
	isFramed bool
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
	window := reader.unread[:min(len(reader.unread), maxRawLen)]
	if len(window) == 0 {
		return segment{}, io.EOF
	}
	rawLen := 0
	for !reader.isStoredNext {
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
		rawLen += frameLen
	}
	reader.isStoredNext = false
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
	raw := reader.unread[:rawLen:rawLen]
	reader.unread = reader.unread[rawLen:]
	return segment{raw: raw, mode: reader.mode, isFramed: isFramed}, nil
}

// unreadFront gives back bytes after a walk failure, to be cut again from
// mode, and stored up to the next frames if the first frame failed.
func (reader *segmentReader) unreadFront(raw []byte, mode byte, isStored bool) {
	reader.unread = append(bytes.Clone(raw), reader.unread...)
	reader.mode = mode
	reader.isStoredNext = isStored
}

// encode codes the first rawLen bytes of a segment, FORMAT.md 3.2. A nil
// block with rawLen 0 means its first frame fails the walk. The block decodes
// to those bytes.
func (segment segment) encode() (block []byte, rawLen int, err error) {
	raw := segment.raw
	coded := raw
	if segment.isFramed {
		walked := bytes.Clone(raw)
		coder := newRangeEncoder()
		frameStart, err := walk(walked, segment.mode, coder)
		if err != nil && !errors.Is(err, ErrCorrupt) {
			return nil, 0, err
		}
		if err != nil && frameStart == 0 {
			return nil, 0, nil
		}
		if err != nil {
			raw = raw[:frameStart]
			walked = bytes.Clone(raw)
			coder = newRangeEncoder()
			if _, err := walk(walked, segment.mode, coder); err != nil {
				return nil, 0, err
			}
		}
		rangeBytes, _ := coder.finish()
		coded = raw
		if len(rangeBytes)+1 < len(raw) {
			coded = append([]byte{segment.mode}, rangeBytes...)
		}
	}
	durationMs := uint32(0)
	if segment.isFramed {
		durationMs = framesDurationMs(raw)
	}
	block = appendSegment(nil, raw, durationMs, coded)
	decoded, err := decodeSegment(block[lenFieldSize:])
	if err != nil || !bytes.Equal(decoded, raw) {
		return nil, 0, fmt.Errorf("%w: segment self-check", ErrInternal)
	}
	return block, len(raw), nil
}

// framesDurationMs is the sum of the time bytes of the whole frames.
func framesDurationMs(frames []byte) uint32 {
	durationMs := uint32(0)
	for {
		frameLen, isFrame := frameLen(frames)
		if !isFrame {
			return durationMs
		}
		durationMs += uint32(frames[0])
		frames = frames[frameLen:]
	}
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
		if _, err := walk(raw, mode, coder); err != nil {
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
