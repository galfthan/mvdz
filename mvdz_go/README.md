# mvdz_go

MVDZ encoder and decoder in Go, standard library only. The encoder writes the same
bytes as the Rust one.

## API

```go
import mvdz "github.com/vikpe/mvdz/mvdz_go"

// one pass over any bytes, with a decode check per segment
type Encoder struct {
    MaxMemory int64 // bytes, approximate; 0: no limit, a segment per thread
}
func (encoder Encoder) Encode(output io.Writer, input io.Reader) error

// streaming: implements io.Reader
type Reader struct {
    MaxMemory int64 // bytes, approximate; 0: 64 MiB; at least one segment
}
func NewReader(input io.Reader) (*Reader, error) // reads the header
func (reader *Reader) Read(buffer []byte) (int, error)

// the metadata at the end of the file, without decoding
func ReadTrailer(input io.ReadSeeker) (Trailer, error)
type Trailer struct {
    Size     uint64
    Duration time.Duration
    CRC32    uint32
    SHA256   [sha256.Size]byte // a claim: not checked by decoding
}

var (
    ErrNotMVDZ, ErrUnsupportedVersion, ErrCorrupt error // decoding
    ErrDemoTooLarge, ErrInternal                  error // encoding
)
```

## Example

`hello.mvd` to `hello.mvdz` and back:

```go
package main

import (
	"io"
	"log"
	"os"

	mvdz "github.com/vikpe/mvdz/mvdz_go"
)

func main() {
	// hello.mvd -> hello.mvdz
	demo, err := os.Open("hello.mvd")
	check(err)
	file, err := os.Create("hello.mvdz")
	check(err)
	check(mvdz.Encoder{}.Encode(file, demo))
	check(file.Close())

	// hello.mvdz -> hello.mvd
	file, err = os.Open("hello.mvdz")
	check(err)
	reader, err := mvdz.NewReader(file)
	check(err)
	output, err := os.Create("hello.mvd")
	check(err)
	_, err = io.Copy(output, reader)
	check(err)
	check(output.Close())
}

func check(err error) {
	if err != nil {
		log.Fatal(err)
	}
}
```

In memory: encode from a `bytes.Reader` into a `bytes.Buffer`, and decode with
`io.ReadAll` on a `Reader` over a `bytes.Reader`. `ReadTrailer` gives the size,
duration and hashes without decoding.

Errors are matched with `errors.Is`. Threads follow `GOMAXPROCS`. `Reader` delivers a
segment only after its CRC-32 is checked.

## Tests

```
gofmt -l .
go vet ./...
go test ./...
```

The tests read the vectors of `../vectors`. `MVDZ_TEST_DATA=<directory>` adds round
trips of its `sample/*.mvd`; `MVDZ_REFERENCE_CLI=<path to the Rust mvdz>` checks that
both write the same file for every vector and demo.
