package mvdz

import (
	"bytes"
	"crypto/sha256"
	"encoding/hex"
	"errors"
	"hash/crc32"
	"io"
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
	file[len(file)-trailerSize+lenFieldSize] ^= 1 // the demo CRC-32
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

func TestReadInfo(test *testing.T) {
	file, err := os.ReadFile(filepath.Join(vectorsDirectory, "duel.normal.mvdz"))
	if err != nil {
		test.Fatal(err)
	}
	info, err := ReadInfo(bytes.NewReader(file))
	if err != nil {
		test.Fatal(err)
	}
	const expectedSHA256 = "3fe477dc5e4c050fc411d82be87a24c5ec04d6f18b3c6bc0561789a4c4561416"
	if info.Size != 2027927 || info.DurationMs != 616263 || hex.EncodeToString(info.SHA256[:]) != expectedSHA256 {
		test.Errorf("got size %d, %d ms and SHA-256 %x", info.Size, info.DurationMs, info.SHA256)
	}
	demo, err := decode(file)
	if err != nil || info.CRC32 != crc32.ChecksumIEEE(demo) {
		test.Errorf("got CRC-32 %08x, %v", info.CRC32, err)
	}
	// FORMAT.md 2: the length rules need no decoding
	for _, name := range []string{"hostile-empty.mvdz", "hostile-coded-longer.mvdz"} {
		hostile, err := os.ReadFile(filepath.Join(vectorsDirectory, name))
		if err != nil {
			test.Fatal(err)
		}
		if _, err := ReadInfo(bytes.NewReader(hostile)); !errors.Is(err, ErrCorrupt) {
			test.Errorf("%s: got %v", name, err)
		}
	}
	// short files: the error category of the decoder
	empty, err := encode(nil)
	if err != nil {
		test.Fatal(err)
	}
	for _, fileLen := range []int{0, 3, 4, 8, 30, headerSize + trailerSize - 1} {
		short := empty[:fileLen]
		_, infoErr := ReadInfo(bytes.NewReader(short))
		_, decodeErr := decode(short)
		isSameCategory := false
		for _, category := range []error{ErrNotMVDZ, ErrCorrupt} {
			isSameCategory = isSameCategory || errors.Is(infoErr, category) && errors.Is(decodeErr, category)
		}
		if !isSameCategory {
			test.Errorf("%d bytes: got %v, decoding %v", fileLen, infoErr, decodeErr)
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
