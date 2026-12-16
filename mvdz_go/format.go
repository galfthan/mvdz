package mvdz

import (
	"bytes"
	"crypto/sha256"
	"encoding/binary"
	"hash/crc32"
	"io"
	"math"
	"time"
)

// Trailer describes the demo, FORMAT.md 2.
type Trailer struct {
	Size     uint64
	Duration time.Duration // whole milliseconds; the largest Duration for a longer one
	CRC32    uint32
	SHA256   [sha256.Size]byte // a claim of the encoder: not checked by decoding
}

const (
	header            = "MVDZ\x01\x00\x00\x00"
	headerSize        = len(header)
	lenFieldSize      = 4
	segmentFieldsSize = 4 + 4 + 4
	maxRawLen         = 1 << 18
	trailerSize       = 56
)

// ReadTrailer reads the metadata at the end of a file without checking the
// segments.
func ReadTrailer(input io.ReadSeeker) (Trailer, error) {
	block := make([]byte, headerSize)
	count, err := io.ReadFull(input, block)
	if err != nil && err != io.EOF && err != io.ErrUnexpectedEOF {
		return Trailer{}, err
	}
	if err := checkHeader(block[:count]); err != nil {
		return Trailer{}, err
	}
	fileLen, err := input.Seek(0, io.SeekEnd)
	if err != nil {
		return Trailer{}, err
	}
	if fileLen < int64(headerSize+trailerSize) {
		return Trailer{}, corrupt("truncated trailer")
	}
	if _, err := input.Seek(fileLen-trailerSize, io.SeekStart); err != nil {
		return Trailer{}, err
	}
	block = make([]byte, trailerSize)
	if err := readFull(input, block); err != nil {
		return Trailer{}, err
	}
	return parseTrailer(block)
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

func parseTrailer(block []byte) (Trailer, error) {
	if len(block) != trailerSize || binary.LittleEndian.Uint32(block) != 0 {
		return Trailer{}, corrupt("trailer")
	}
	trailer := Trailer{
		Size:     binary.LittleEndian.Uint64(block[4:]),
		Duration: math.MaxInt64,
		CRC32:    binary.LittleEndian.Uint32(block[20:]),
	}
	const maxDurationMs = uint64(math.MaxInt64 / time.Millisecond)
	if durationMs := binary.LittleEndian.Uint64(block[12:]); durationMs <= maxDurationMs {
		trailer.Duration = time.Duration(durationMs) * time.Millisecond
	}
	copy(trailer.SHA256[:], block[24:])
	return trailer, nil
}

func appendTrailer(file []byte, size, durationMs uint64, crc32 uint32, sha256 []byte) []byte {
	file = binary.LittleEndian.AppendUint32(file, 0)
	file = binary.LittleEndian.AppendUint64(file, size)
	file = binary.LittleEndian.AppendUint64(file, durationMs)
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

func readFull(input io.Reader, block []byte) error {
	_, err := io.ReadFull(input, block)
	if err == io.EOF || err == io.ErrUnexpectedEOF {
		return corrupt("incomplete file")
	}
	return err
}
