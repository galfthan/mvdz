package mvdz

import (
	"crypto/sha256"
	"hash/crc32"
	"io"
	"math"
	"runtime"
)

// Encoder codes any bytes as an MVDZ file, in one pass. The file written
// depends on the input only, not on the settings or how the input is read.
type Encoder struct {
	// MaxMemory, in bytes and approximate, lowers the segments coded at once
	// to stay within it, never below one. 0, the default, is no limit: a
	// segment per thread.
	MaxMemory int64
}

// Encode reads the demo from input and writes the MVDZ file to output, a
// segment at a time. Every segment is decoded and compared before it is
// written (ErrInternal). Sizes or durations past 2^64 give ErrDemoTooLarge.
func (encoder Encoder) Encode(output io.Writer, input io.Reader) error {
	if _, err := io.WriteString(output, header); err != nil {
		return err
	}
	segments := segmentReader{input: input}
	var size, durationMs uint64
	var demoCRC32 uint32
	demoSHA256 := sha256.New()
	batchLen := segmentsInFlight(encoder.MaxMemory, runtime.GOMAXPROCS(0))
	for {
		var batch []segment
		for len(batch) < batchLen {
			segment, err := segments.nextSegment()
			if err == io.EOF {
				break
			}
			if err != nil {
				return err
			}
			if size > math.MaxUint64-uint64(len(segment.raw)) || durationMs > math.MaxUint64-uint64(segment.durationMs) {
				return ErrDemoTooLarge
			}
			size += uint64(len(segment.raw))
			durationMs += uint64(segment.durationMs)
			demoCRC32 = crc32.Update(demoCRC32, crc32.IEEETable, segment.raw)
			demoSHA256.Write(segment.raw)
			batch = append(batch, segment)
		}
		if len(batch) == 0 {
			break
		}
		blocks := make([][]byte, len(batch))
		errs := make([]error, len(batch))
		inParallel(len(batch), func(index int) {
			blocks[index], errs[index] = batch[index].encode()
		})
		for index, block := range blocks {
			if errs[index] != nil {
				return errs[index]
			}
			if _, err := output.Write(block); err != nil {
				return err
			}
		}
	}
	_, err := output.Write(appendTrailer(nil, size, durationMs, demoCRC32, demoSHA256.Sum(nil)))
	return err
}
