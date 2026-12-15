package mvdz

import (
	"crypto/sha256"
	"encoding/binary"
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
			batch = append(batch, segment)
		}
		if len(batch) == 0 {
			break
		}
		blocks := make([][]byte, len(batch))
		rawLens := make([]int, len(batch))
		errs := make([]error, len(batch))
		inParallel(len(batch), func(index int) {
			blocks[index], rawLens[index], errs[index] = batch[index].encode()
		})
		for index, block := range blocks {
			if errs[index] != nil {
				return errs[index]
			}
			segment := batch[index]
			if block != nil {
				segmentDurationMs := binary.LittleEndian.Uint32(block[8:])
				if size > math.MaxUint64-uint64(rawLens[index]) || durationMs > math.MaxUint64-uint64(segmentDurationMs) {
					return ErrDemoTooLarge
				}
				size += uint64(rawLens[index])
				durationMs += uint64(segmentDurationMs)
				demoSHA256.Write(segment.raw[:rawLens[index]])
				if _, err := output.Write(block); err != nil {
					return err
				}
			}
			if rawLens[index] < len(segment.raw) {
				// The later segments of the batch were coded in vain: they are cut
				// again from here.
				rest := segment.raw[rawLens[index]:]
				for _, later := range batch[index+1:] {
					rest = append(rest[:len(rest):len(rest)], later.raw...)
				}
				segments.unreadFront(rest, segment.mode, block == nil)
				break
			}
		}
	}
	_, err := output.Write(appendTrailer(nil, size, durationMs, demoSHA256.Sum(nil)))
	return err
}
