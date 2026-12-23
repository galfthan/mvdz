package mvdz

import (
	"bytes"
	"crypto/sha256"
	"encoding/binary"
	"hash/crc32"
	"io"
)

// Info describes the demo as the file does.
type Info struct {
	Size       uint64            // the sum of the segments' raw lengths
	DurationMs uint64            // the sum of the segments' durations: claims, not checked
	CRC32      uint32            // of the demo
	SHA256     [sha256.Size]byte // a claim of the encoder: not checked by decoding
}

const (
	header            = "MVDZ\x01\x00\x00\x00"
	headerSize        = len(header)
	lenFieldSize      = 4
	segmentFieldsSize = 4 + 4 + 4
	maxRawLen         = 1 << 18
	trailerSize       = 40
)

// ReadInfo reads the segment headers and the trailer, without decoding:
// nothing is checked against the demo.
func ReadInfo(input io.ReadSeeker) (Info, error) {
	header := make([]byte, headerSize)
	count, err := io.ReadFull(input, header)
	if err != nil && err != io.EOF && err != io.ErrUnexpectedEOF {
		return Info{}, err
	}
	if err := checkHeader(header[:count]); err != nil {
		return Info{}, err
	}
	var info Info
	lenField := make([]byte, lenFieldSize)
	fields := make([]byte, segmentFieldsSize)
	for {
		if err := readFull(input, lenField); err != nil {
			return Info{}, err
		}
		codedLen := binary.LittleEndian.Uint32(lenField)
		if codedLen == 0 {
			break
		}
		if err := readFull(input, fields); err != nil {
			return Info{}, err
		}
		segment, err := parseSegmentHeader(int(codedLen), fields)
		if err != nil {
			return Info{}, err
		}
		info.Size += uint64(segment.rawLen)
		info.DurationMs += uint64(segment.durationMs)
		if _, err := input.Seek(int64(codedLen), io.SeekCurrent); err != nil {
			return Info{}, err
		}
	}
	// its zero length field is read
	block := make([]byte, trailerSize)
	if err := readFull(input, block[lenFieldSize:]); err != nil {
		return Info{}, err
	}
	if err := checkEnd(input); err != nil {
		return Info{}, err
	}
	trailer, err := parseTrailer(block)
	if err != nil {
		return Info{}, err
	}
	info.CRC32, info.SHA256 = trailer.crc32, trailer.sha256
	return info, nil
}

// checkHeader is FORMAT.md 2: a complete header of another version is
// unsupported, a shorter one corrupt.
func checkHeader(block []byte) error {
	if !bytes.HasPrefix(block, []byte(header[:4])) {
		return ErrNotMVDZ
	}
	if len(block) != headerSize {
		return corrupt("truncated header")
	}
	if string(block) != header {
		return ErrUnsupportedVersion
	}
	return nil
}

// trailer is FORMAT.md 2, after its zero length field.
type trailer struct {
	crc32  uint32
	sha256 [sha256.Size]byte
}

func parseTrailer(block []byte) (trailer, error) {
	if len(block) != trailerSize || binary.LittleEndian.Uint32(block) != 0 {
		return trailer{}, corrupt("trailer")
	}
	trailer := trailer{crc32: binary.LittleEndian.Uint32(block[4:])}
	copy(trailer.sha256[:], block[8:])
	return trailer, nil
}

func appendTrailer(file []byte, crc32 uint32, sha256 []byte) []byte {
	file = binary.LittleEndian.AppendUint32(file, 0)
	file = binary.LittleEndian.AppendUint32(file, crc32)
	return append(file, sha256...)
}

// appendSegment writes a segment's fields and its coded bytes, FORMAT.md 2.
func appendSegment(file []byte, raw []byte, durationMs uint32, coded []byte) []byte {
	file = binary.LittleEndian.AppendUint32(file, uint32(len(coded)))
	file = binary.LittleEndian.AppendUint32(file, uint32(len(raw)))
	file = binary.LittleEndian.AppendUint32(file, durationMs)
	file = binary.LittleEndian.AppendUint32(file, crc32.ChecksumIEEE(raw))
	return append(file, coded...)
}

type segmentHeader struct {
	rawLen     uint32
	durationMs uint32 // a claim of the encoder: not checked
	crc32      uint32
}

// parseSegmentHeader is FORMAT.md 2: 1 <= len <= raw_len <= 262144, for a
// codedLen that is not zero.
func parseSegmentHeader(codedLen int, fields []byte) (segmentHeader, error) {
	header := segmentHeader{
		rawLen:     binary.LittleEndian.Uint32(fields),
		durationMs: binary.LittleEndian.Uint32(fields[4:]),
		crc32:      binary.LittleEndian.Uint32(fields[8:]),
	}
	if header.rawLen == 0 {
		return segmentHeader{}, corrupt("empty segment")
	}
	if header.rawLen > maxRawLen {
		return segmentHeader{}, corrupt("segment too large")
	}
	if codedLen > int(header.rawLen) {
		return segmentHeader{}, corrupt("coded length")
	}
	return header, nil
}

// checkEnd is FORMAT.md 2: EOF follows the trailer immediately.
func checkEnd(input io.Reader) error {
	var trailing [1]byte
	count, err := io.ReadFull(input, trailing[:])
	if count != 0 {
		return corrupt("trailing bytes")
	}
	if err != io.EOF {
		return err
	}
	return nil
}

func readFull(input io.Reader, block []byte) error {
	_, err := io.ReadFull(input, block)
	if err == io.EOF || err == io.ErrUnexpectedEOF {
		return corrupt("incomplete file")
	}
	return err
}
