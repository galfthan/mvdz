// Package mvdz encodes and decodes MVDZ files: losslessly compressed QuakeWorld
// MVD demos. It follows FORMAT.md.
package mvdz

import (
	"encoding/binary"
	"hash/crc32"
	"io"
	"runtime"
)

// Reader decodes an MVDZ file to the demo it holds.
type Reader struct {
	// MaxMemory, in bytes and approximate, lowers the segments decoded at once
	// to stay within it, never below one. 0, the default, is 64 MiB.
	MaxMemory int64

	input       io.Reader
	rawTotal    uint64 // of the segments decoded
	demoCRC32   uint32
	pending     []byte   // a segment length read ahead of a batch
	ready       [][]byte // decoded and checked segments, in order
	deferredErr error    // met after them
	segment     []byte   // the one being delivered
	err         error
}

// NewReader reads the file header from input; the segments are read by Read.
func NewReader(input io.Reader) (*Reader, error) {
	block := make([]byte, headerSize)
	count, err := io.ReadFull(input, block)
	if err != nil && err != io.EOF && err != io.ErrUnexpectedEOF {
		return nil, err
	}
	if err := checkHeader(block[:count]); err != nil {
		return nil, err
	}
	return &Reader{input: input}, nil
}

// Read delivers the demo in order. It delivers a segment only after its
// CRC-32 is checked, and io.EOF only after the whole-demo checks. The first
// error is sticky.
func (reader *Reader) Read(buffer []byte) (int, error) {
	for len(reader.segment) == 0 {
		if reader.err != nil {
			return 0, reader.err
		}
		reader.segment, reader.err = reader.nextSegment()
	}
	count := copy(buffer, reader.segment)
	reader.segment = reader.segment[count:]
	return count, nil
}

// nextSegment returns io.EOF after the last segment if the whole-demo checks
// pass.
func (reader *Reader) nextSegment() ([]byte, error) {
	if len(reader.ready) == 0 && reader.deferredErr == nil {
		reader.decodeBatch()
	}
	if len(reader.ready) == 0 {
		return nil, reader.deferredErr
	}
	segment := reader.ready[0]
	reader.ready = reader.ready[1:]
	return segment, nil
}

// decodeBatch decodes up to a segment per thread together. The segments
// before one that fails are still delivered.
func (reader *Reader) decodeBatch() {
	batchLen := segmentsInFlight(reader.maxMemory(), runtime.GOMAXPROCS(0))
	var batch [][]byte
	for len(batch) < batchLen {
		fields, err := reader.readSegment(len(batch) == 0)
		if err != nil {
			reader.deferredErr = err
			break
		}
		if fields == nil {
			break
		}
		batch = append(batch, fields)
	}
	decoded := make([][]byte, len(batch))
	errs := make([]error, len(batch))
	inParallel(len(batch), func(index int) {
		decoded[index], errs[index] = decodeSegment(batch[index])
	})
	for index, raw := range decoded {
		if errs[index] != nil {
			reader.deferredErr = errs[index]
			return
		}
		reader.rawTotal += uint64(len(raw))
		reader.demoCRC32 = crc32.Update(reader.demoCRC32, crc32.IEEETable, raw)
		reader.ready = append(reader.ready, raw)
	}
}

// readSegment reads the fields and coded bytes of the next segment; nil at
// the trailer, which canFinish checks, FORMAT.md 2.
func (reader *Reader) readSegment(canFinish bool) ([]byte, error) {
	if reader.pending == nil {
		reader.pending = make([]byte, lenFieldSize)
		if err := readFull(reader.input, reader.pending); err != nil {
			return nil, err
		}
	}
	codedLen := binary.LittleEndian.Uint32(reader.pending)
	if codedLen == 0 {
		if canFinish {
			return nil, reader.finish()
		}
		return nil, nil
	}
	reader.pending = nil
	if codedLen > maxRawLen {
		return nil, corrupt("segment size")
	}
	fields := make([]byte, segmentFieldsSize+codedLen)
	if err := readFull(reader.input, fields); err != nil {
		return nil, err
	}
	return fields, nil
}

// finish reads the trailer and makes the whole-demo checks: io.EOF if they
// pass.
func (reader *Reader) finish() error {
	block := make([]byte, trailerSize)
	copy(block, reader.pending)
	if err := readFull(reader.input, block[lenFieldSize:]); err != nil {
		return err
	}
	trailer, err := parseTrailer(block)
	if err != nil {
		return err
	}
	if trailer.Size != reader.rawTotal || trailer.CRC32 != reader.demoCRC32 {
		return corrupt("demo size or checksum")
	}
	var trailing [1]byte
	count, err := io.ReadFull(reader.input, trailing[:])
	if count != 0 {
		return corrupt("trailing bytes")
	}
	if err != io.EOF {
		return err
	}
	return io.EOF
}

const defaultMaxMemory = 64 << 20

func (reader *Reader) maxMemory() int64 {
	if reader.MaxMemory <= 0 {
		return defaultMaxMemory
	}
	return reader.MaxMemory
}

// segmentsInFlight is a segment per thread within maxMemory, at least one;
// 0 or less is no limit. The memory of a segment is an estimate: the format
// bounds memory independently of it.
func segmentsInFlight(maxMemory int64, threads int) int {
	const segmentMemory = 8 << 20
	if maxMemory <= 0 {
		return threads
	}
	return int(min(max(maxMemory/segmentMemory, 1), int64(threads)))
}
