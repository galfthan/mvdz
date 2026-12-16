package mvdz

import (
	"crypto/sha256"
	"hash/crc32"
	"io"
	"runtime"
)

// Encoder codes any bytes as an MVDZ file, in one pass. The file written
// depends on the input only, not on the threads or how the input is read.
type Encoder struct{}

// Encode reads the demo from input and writes the MVDZ file to output, a
// segment per thread at a time. Every segment is decoded and compared before
// it is written (ErrInternal).
func (encoder Encoder) Encode(output io.Writer, input io.Reader) error {
	if _, err := io.WriteString(output, header); err != nil {
		return err
	}
	segments := segmentReader{input: input}
	// size: a demo is shorter than 2^61 bytes; durationMs wraps, FORMAT.md 2
	var size, durationMs uint64
	demoCRC32 := crc32.NewIEEE()
	demoSHA256 := sha256.New()
	for {
		var batch []segment
		for len(batch) < runtime.GOMAXPROCS(0) {
			segment, err := segments.nextSegment()
			if err == io.EOF {
				break
			}
			if err != nil {
				return err
			}
			size += uint64(len(segment.raw))
			durationMs += uint64(segment.durationMs)
			demoCRC32.Write(segment.raw)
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
	trailer := appendTrailer(nil, size, durationMs, demoCRC32.Sum32(), demoSHA256.Sum(nil))
	_, err := output.Write(trailer)
	return err
}
