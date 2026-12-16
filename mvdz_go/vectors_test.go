package mvdz

import (
	"bytes"
	"crypto/sha256"
	"encoding/hex"
	"errors"
	"hash/crc32"
	"io"
	"math"
	"os"
	"path/filepath"
	"strconv"
	"strings"
	"testing"
	"time"
)

const vectorsDirectory = "../vectors"

type testVector struct {
	name         string
	file         []byte
	isValid      bool
	sha256       string
	size         int
	errorMessage string
}

func TestVectors(test *testing.T) {
	for _, vector := range readVectors(test) {
		test.Run(vector.name, func(test *testing.T) {
			decoded, decodeErr := decode(vector.file)
			streamed, streamErr := decodeInSmallReads(vector.file)
			if !vector.isValid {
				expected := "mvdz: " + vector.errorMessage
				category := errorCategory(vector.errorMessage)
				for decoder, err := range map[string]error{"Decode": decodeErr, "Reader": streamErr} {
					if err == nil || err.Error() != expected || !errors.Is(err, category) {
						test.Errorf("%s: got %v, want %s", decoder, err, expected)
					}
				}
				return
			}
			if decodeErr != nil {
				test.Fatalf("Decode: %v", decodeErr)
			}
			if streamErr != nil {
				test.Fatalf("Reader: %v", streamErr)
			}
			for decoder, demo := range map[string][]byte{"Decode": decoded, "Reader": streamed} {
				digest := sha256.Sum256(demo)
				if len(demo) != vector.size || hex.EncodeToString(digest[:]) != vector.sha256 {
					test.Errorf("%s: got %d bytes with SHA-256 %x, want %d bytes with %s",
						decoder, len(demo), digest, vector.size, vector.sha256)
				}
			}
		})
	}
}

// A failing file delivers the segments that passed their checks, then the
// same error on every Read.
func TestReaderErrorIsSticky(test *testing.T) {
	file, err := os.ReadFile(filepath.Join(vectorsDirectory, "usercmd.normal.segments.mvdz"))
	if err != nil {
		test.Fatal(err)
	}
	file[len(file)-trailerSize+20] ^= 1 // the demo CRC-32
	reader, err := NewReader(bytes.NewReader(file))
	if err != nil {
		test.Fatal(err)
	}
	prefix, firstErr := io.ReadAll(reader)
	_, secondErr := reader.Read(make([]byte, 1))
	if len(prefix) == 0 || !errors.Is(firstErr, ErrCorrupt) || secondErr != firstErr {
		test.Errorf("got %d bytes, then %v, then %v", len(prefix), firstErr, secondErr)
	}
}

func FuzzDecode(fuzzer *testing.F) {
	for _, vector := range readVectors(fuzzer) {
		fuzzer.Add(vector.file)
	}
	fuzzer.Fuzz(func(test *testing.T, file []byte) {
		decoded, decodeErr := decode(file)
		streamed, streamErr := decodeInSmallReads(file)
		if (decodeErr == nil) != (streamErr == nil) {
			test.Fatalf("Decode: %v, Reader: %v", decodeErr, streamErr)
		}
		if decodeErr == nil && !bytes.Equal(decoded, streamed) {
			test.Fatal("Decode and Reader give different demos")
		}
	})
}

func TestReadTrailer(test *testing.T) {
	file, err := os.ReadFile(filepath.Join(vectorsDirectory, "float-mvd1.normal.mvdz"))
	if err != nil {
		test.Fatal(err)
	}
	trailer, err := ReadTrailer(bytes.NewReader(file))
	if err != nil {
		test.Fatal(err)
	}
	const expectedSHA256 = "987a33fe15b8a28516d14d408bb65e93c2560929d6324187be4a13aeadd2cdcf"
	if trailer.Size != 8435 || hex.EncodeToString(trailer.SHA256[:]) != expectedSHA256 {
		test.Errorf("got size %d and SHA-256 %x", trailer.Size, trailer.SHA256)
	}
	demo, err := decode(file)
	if err != nil || trailer.CRC32 != crc32.ChecksumIEEE(demo) {
		test.Errorf("got CRC-32 %08x, %v", trailer.CRC32, err)
	}
	// short files: the error category of the decoder
	empty, err := encode(nil)
	if err != nil {
		test.Fatal(err)
	}
	for _, fileLen := range []int{0, 3, 4, 8, 30, headerSize + trailerSize - 1} {
		short := empty[:fileLen]
		_, trailerErr := ReadTrailer(bytes.NewReader(short))
		_, decodeErr := decode(short)
		isSameCategory := false
		for _, category := range []error{ErrNotMVDZ, ErrCorrupt} {
			isSameCategory = isSameCategory || errors.Is(trailerErr, category) && errors.Is(decodeErr, category)
		}
		if !isSameCategory {
			test.Errorf("%d bytes: got %v, decoding %v", fileLen, trailerErr, decodeErr)
		}
	}
}

// The trailer's milliseconds as a Duration; more than a Duration holds is the largest.
func TestTrailerDuration(test *testing.T) {
	cases := map[uint64]time.Duration{
		0:              0,
		1500:           1500 * time.Millisecond,
		math.MaxUint64: math.MaxInt64,
	}
	for durationMs, expected := range cases {
		block := appendTrailer(nil, 0, durationMs, 0, make([]byte, sha256.Size))
		trailer, err := parseTrailer(block)
		if err != nil || trailer.Duration != expected {
			test.Errorf("%d ms: got %v and %v, want %v", durationMs, trailer.Duration, err, expected)
		}
	}
}

func TestHeader(test *testing.T) {
	for file, expected := range map[string]error{
		"":                     ErrNotMVDZ,
		"MVD":                  ErrNotMVDZ,
		"MVDX\x01\x00\x00\x00": ErrNotMVDZ,
		"\x1f\x8b\x08\x00":     ErrNotMVDZ,
		"MVDZ\x01\x00":         ErrCorrupt,
		"MVDZ\x02\x00\x00\x00": ErrUnsupportedVersion,
		"MVDZ\x01\x00\x00\x00": ErrCorrupt,
	} {
		if _, err := decode([]byte(file)); !errors.Is(err, expected) {
			test.Errorf("%q: got %v, want %v", file, err, expected)
		}
	}
}

// decode is a whole file to the demo it holds.
func decode(file []byte) ([]byte, error) {
	reader, err := NewReader(bytes.NewReader(file))
	if err != nil {
		return nil, err
	}
	return io.ReadAll(reader)
}

// encode is a whole demo to the file that holds it.
func encode(demo []byte) ([]byte, error) {
	var file bytes.Buffer
	if err := (Encoder{}).Encode(&file, bytes.NewReader(demo)); err != nil {
		return nil, err
	}
	return file.Bytes(), nil
}

func readVectors(test testing.TB) []testVector {
	test.Helper()
	manifest, err := os.ReadFile(filepath.Join(vectorsDirectory, "MANIFEST.tsv"))
	if err != nil {
		test.Fatal(err)
	}
	var vectors []testVector
	for line := range strings.SplitSeq(strings.TrimSpace(string(manifest)), "\n") {
		if strings.HasPrefix(line, "#") {
			continue
		}
		columns := strings.Split(line, "\t")
		if len(columns) < 3 {
			test.Fatalf("manifest line %q", line)
		}
		file, err := os.ReadFile(filepath.Join(vectorsDirectory, columns[0]))
		if err != nil {
			test.Fatal(err)
		}
		errorMessage, isHostile := strings.CutPrefix(columns[1], "error: ")
		vector := testVector{name: columns[0], file: file, isValid: !isHostile, errorMessage: errorMessage}
		if vector.isValid {
			vector.sha256 = columns[1]
			vector.size, err = strconv.Atoi(columns[2])
			if err != nil {
				test.Fatal(err)
			}
		}
		vectors = append(vectors, vector)
	}
	return vectors
}

func errorCategory(manifestMessage string) error {
	switch {
	case strings.HasPrefix(manifestMessage, "corrupt"):
		return ErrCorrupt
	case strings.HasPrefix(manifestMessage, "unsupported MVDZ version"):
		return ErrUnsupportedVersion
	case strings.HasPrefix(manifestMessage, "not an MVDZ"):
		return ErrNotMVDZ
	}
	return nil
}

func decodeInSmallReads(file []byte) ([]byte, error) {
	reader, err := NewReader(&smallReads{file})
	if err != nil {
		return nil, err
	}
	return io.ReadAll(reader)
}

// smallReads delivers a file at most 5 bytes per Read.
type smallReads struct {
	unread []byte
}

func (reads *smallReads) Read(buffer []byte) (int, error) {
	if len(reads.unread) == 0 {
		return 0, io.EOF
	}
	count := copy(buffer[:min(len(buffer), 5)], reads.unread)
	reads.unread = reads.unread[count:]
	return count, nil
}

// The format bounds work per segment only: a generous bound catches a quadratic
// decoder.
func TestSlowRowDecodesInTime(test *testing.T) {
	file, err := os.ReadFile(filepath.Join(vectorsDirectory, "slow-row.normal.mvdz"))
	if err != nil {
		test.Fatal(err)
	}
	start := time.Now()
	demo, err := decode(file)
	if err != nil || len(demo) != maxRawLen || time.Since(start) > 10*time.Second {
		test.Errorf("got %d bytes in %v: %v", len(demo), time.Since(start), err)
	}
}
