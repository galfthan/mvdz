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
	trailer := appendTrailer(nil, demoCRC32.Sum32(), demoSHA256.Sum(nil))
	_, err := output.Write(trailer)
	return err
}
