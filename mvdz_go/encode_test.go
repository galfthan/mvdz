package mvdz

import (
	"bytes"
	"encoding/binary"
	"errors"
	"io"
	"math/rand/v2"
	"os"
	"os/exec"
	"path/filepath"
	"slices"
	"strings"
	"testing"
	"time"
)

// The encoder reproduces every vector it wrote, however the input is read.
func TestEncodeVectors(test *testing.T) {
	for _, vector := range readVectors(test) {
		if !vector.isValid {
			continue
		}
		test.Run(vector.name, func(test *testing.T) {
			demo, err := decode(vector.file)
			if err != nil {
				test.Fatal(err)
			}
			file, err := encode(demo)
			if err != nil {
				test.Fatal(err)
			}
			decoded, err := decode(file)
			if err != nil || !bytes.Equal(decoded, demo) {
				test.Fatalf("round trip: %v", err)
			}
			var streamed bytes.Buffer
			err = Encoder{}.Encode(&streamed, &smallReads{demo})
			if err != nil || !bytes.Equal(streamed.Bytes(), file) {
				test.Errorf("in small reads: %v", err)
			}
			isEncoderOutput := strings.Contains(vector.name, ".normal.")
			if isEncoderOutput && !bytes.Equal(file, vector.file) {
				test.Errorf("%d bytes, not the %d of the vector", len(file), len(vector.file))
			}
		})
	}
}

// FORMAT.md 5.3: a body that does not fit its payload is a suffix, here a
// player info cut short.
func TestShortBodiesAreSuffixes(test *testing.T) {
	good := bytes.Repeat([]byte{0, demSet, 0, 0, 0, 0, 0, 0, 0, 0}, 20)
	bad := []byte{0, 6, 2, 0, 0, 0, svcPlayerInfo, 0}
	for _, parts := range [][][]byte{{good, bad, good}, {bad, good}, {good, bad, bad, bad, good}} {
		demo := bytes.Join(parts, nil)
		file, err := encode(demo)
		if err != nil {
			test.Fatal(err)
		}
		position := headerSize
		codedLen := int(binary.LittleEndian.Uint32(file[position:]))
		rawLen := int(binary.LittleEndian.Uint32(file[position+4:]))
		isTrailerNext := binary.LittleEndian.Uint32(file[position+lenFieldSize+segmentFieldsSize+codedLen:]) == 0
		if rawLen != len(demo) || codedLen == rawLen || !isTrailerNext {
			test.Errorf("not one coded segment: %x", file)
		}
		if decoded, err := decode(file); err != nil || !bytes.Equal(decoded, demo) {
			test.Errorf("does not decode: %v", err)
		}
	}
}

// An input that fails cannot leave a valid file.
func TestEncodeInputError(test *testing.T) {
	failure := errors.New("read failure")
	input := io.MultiReader(bytes.NewReader(make([]byte, 1000)), &failingReader{failure})
	var file bytes.Buffer
	if err := (Encoder{}).Encode(&file, input); !errors.Is(err, failure) {
		test.Errorf("got %v, want %v", err, failure)
	}
	if _, err := decode(file.Bytes()); err == nil {
		test.Error("the partial file decodes")
	}
}

// A reader that ends early, as a truncated gzip stream does, is not the end of the demo.
func TestEncodeTruncatedInput(test *testing.T) {
	input := io.MultiReader(bytes.NewReader(make([]byte, 1000)), &failingReader{io.ErrUnexpectedEOF})
	var file bytes.Buffer
	if err := (Encoder{}).Encode(&file, input); !errors.Is(err, io.ErrUnexpectedEOF) {
		test.Errorf("got %v, want %v", err, io.ErrUnexpectedEOF)
	}
	if _, err := decode(file.Bytes()); err == nil {
		test.Error("the partial file decodes")
	}
}

type failingReader struct {
	err error
}

func (reader *failingReader) Read([]byte) (int, error) {
	return 0, reader.err
}

// With MVDZ_TEST_DATA=<directory>, every *.mvd in its sample directory round-trips.
func TestEncodeDemos(test *testing.T) {
	for _, path := range testDemos(test, true) {
		demo, err := os.ReadFile(path)
		if err != nil {
			test.Fatal(err)
		}
		start := time.Now()
		file, err := encode(demo)
		encodeTime := time.Since(start)
		if err != nil {
			test.Errorf("%s: %v", filepath.Base(path), err)
			continue
		}
		start = time.Now()
		decoded, err := decode(file)
		decodeTime := time.Since(start)
		if err != nil || !bytes.Equal(decoded, demo) {
			test.Errorf("%s: round trip: %v", filepath.Base(path), err)
		}
		test.Logf("%s: %d bytes to %d (%.2f%%), encoded in %v, decoded in %v", filepath.Base(path), len(demo), len(file),
			100*float64(len(file))/float64(len(demo)), encodeTime.Round(time.Millisecond), decodeTime.Round(time.Millisecond))
	}
}

// Decode speed over the MVDZ_TEST_DATA demos, in bytes of demo per second:
//
//	MVDZ_TEST_DATA=<directory> go test -run - -bench Decode -benchtime 3x
func BenchmarkDecode(bench *testing.B) {
	var files [][]byte
	rawBytes := 0
	for _, path := range testDemos(bench, true) {
		demo, err := os.ReadFile(path)
		if err != nil {
			bench.Fatal(err)
		}
		file, err := encode(demo)
		if err != nil {
			bench.Fatal(err)
		}
		files = append(files, file)
		rawBytes += len(demo)
	}
	bench.SetBytes(int64(rawBytes))
	bench.ResetTimer()
	for range bench.N {
		for _, file := range files {
			if _, err := decode(file); err != nil {
				bench.Fatal(err)
			}
		}
	}
}

// With MVDZ_REFERENCE_CLI=<path>, the reference tool and this package read
// each other's files, and write the same file for the same demo, also for
// damaged demos. With MVDZ_C_BENCH=<path to mvdz_bench>, so does the C library.
func TestEncodeAgainstReference(test *testing.T) {
	reference := os.Getenv("MVDZ_REFERENCE_CLI")
	if reference == "" {
		test.Skip("MVDZ_REFERENCE_CLI is not set")
	}
	cBench := os.Getenv("MVDZ_C_BENCH")
	demos := map[string][]byte{}
	for _, vector := range readVectors(test) {
		if vector.isValid && strings.Contains(vector.name, ".normal.") {
			demo, err := decode(vector.file)
			if err != nil {
				test.Fatal(err)
			}
			demos[vector.name] = demo
		}
	}
	for name, demo := range damagedDemos(demos) {
		demos[name] = demo
	}
	for _, path := range testDemos(test, false) {
		demo, err := os.ReadFile(path)
		if err != nil {
			test.Fatal(err)
		}
		demos[filepath.Base(path)] = demo
	}

	directory := test.TempDir()
	demoPath := filepath.Join(directory, "demo.mvd")
	filePath := filepath.Join(directory, "demo.mvdz")
	decodedPath := filepath.Join(directory, "decoded.mvd")
	run := func(arguments ...string) {
		if output, err := exec.Command(reference, arguments...).CombinedOutput(); err != nil {
			test.Fatalf("%s %v: %v: %s", reference, arguments, err, output)
		}
	}
	for name, demo := range demos {
		test.Run(name, func(test *testing.T) {
			file, err := encode(demo)
			if err != nil {
				test.Fatal(err)
			}
			if err := os.WriteFile(filePath, file, 0o644); err != nil {
				test.Fatal(err)
			}
			run("decompress", "-f", filePath, decodedPath)
			decoded, err := os.ReadFile(decodedPath)
			if err != nil || !bytes.Equal(decoded, demo) {
				test.Errorf("the reference does not decode this encoder's file to the demo: %v", err)
			}

			if err := os.WriteFile(demoPath, demo, 0o644); err != nil {
				test.Fatal(err)
			}
			run("compress", "-f", demoPath, filePath)
			referenceFile, err := os.ReadFile(filePath)
			if err != nil {
				test.Fatal(err)
			}
			decoded, err = decode(referenceFile)
			if err != nil || !bytes.Equal(decoded, demo) {
				test.Errorf("the reference's file does not decode to the demo: %v", err)
			}
			if !bytes.Equal(file, referenceFile) {
				test.Errorf("this encoder's file differs from the reference's")
			}
			if cBench != "" {
				output, err := exec.Command(cBench, "compress", demoPath, filePath).CombinedOutput()
				cFile, readErr := os.ReadFile(filePath)
				if err != nil || readErr != nil || !bytes.Equal(cFile, file) {
					test.Errorf("the C file differs: %v %v: %s", err, readErr, output)
				}
			}
			test.Logf("%d bytes: this encoder %d, the reference %d", len(demo), len(file), len(referenceFile))
		})
	}
}

// damagedDemos are demos the encoders must cut and code alike: the
// vector demos of at most 300 kB cut, flipped and spliced at fixed random
// places, and runs of frames that announce modes or carry bodies cut short.
func damagedDemos(demos map[string][]byte) map[string][]byte {
	random := rand.New(rand.NewPCG(1, 2))
	damaged := map[string][]byte{}
	for name, demo := range demos {
		if len(demo) < 100 || len(demo) > 300_000 {
			continue
		}
		damaged[name+" cut"] = demo[:random.IntN(len(demo))]
		flipped := bytes.Clone(demo)
		for range 20 {
			flipped[random.IntN(len(flipped))] ^= byte(1 << random.IntN(8))
		}
		damaged[name+" flipped"] = flipped
		noise := make([]byte, 50)
		for index := range noise {
			noise[index] = byte(random.Uint32())
		}
		at := random.IntN(len(demo))
		damaged[name+" spliced"] = slices.Concat(demo[:at], noise, demo[at:])
	}
	shortPlayerInfo := []byte{0, 1, 2, 0, 0, 0, svcPlayerInfo, 0}
	serverData := func(extension []byte) []byte {
		payload := slices.Concat([]byte{11}, extension, []byte{28, 0, 0, 0})
		return slices.Concat([]byte{0, 1}, binary.LittleEndian.AppendUint32(nil, uint32(len(payload))), payload)
	}
	fteFloat := slices.Concat([]byte("FTEX"), binary.LittleEndian.AppendUint32(nil, 1<<15))
	damaged["short bodies"] = bytes.Repeat(shortPlayerInfo, 3000)
	damaged["mode flips"] = bytes.Repeat(slices.Concat(serverData(nil), serverData(fteFloat)), 500)
	return damaged
}

func testDemos(test testing.TB, isRequired bool) []string {
	test.Helper()
	data := os.Getenv("MVDZ_TEST_DATA")
	if data == "" {
		if isRequired {
			test.Skip("MVDZ_TEST_DATA is not set")
		}
		return nil
	}
	directory := filepath.Join(data, "sample")
	paths, err := filepath.Glob(filepath.Join(directory, "*.mvd"))
	if err != nil || len(paths) == 0 {
		test.Fatalf("no demos in %s: %v", directory, err)
	}
	return paths
}

// Any bytes round-trip.
func FuzzEncode(fuzzer *testing.F) {
	for _, vector := range readVectors(fuzzer) {
		if !vector.isValid {
			continue
		}
		demo, err := decode(vector.file)
		if err != nil {
			fuzzer.Fatal(err)
		}
		for _, prefixLen := range []int{0, 64, 1000, 20000} {
			fuzzer.Add(demo[:min(prefixLen, len(demo))])
		}
	}
	fuzzer.Fuzz(func(test *testing.T, demo []byte) {
		file, err := encode(demo)
		if err != nil {
			test.Fatal(err)
		}
		decoded, err := decode(file)
		if err != nil || !bytes.Equal(decoded, demo) {
			test.Fatalf("round trip: %v", err)
		}
	})
}
