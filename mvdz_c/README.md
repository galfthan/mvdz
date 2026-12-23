# mvdz_c

MVDZ encoder and decoder in C99 for QuakeWorld clients and servers. One thread, no
dependencies beyond the C library. Both read their input and write their output through
two callbacks and hold neither. The encoder writes the same files as the Rust and Go
tools.

## API

```c
#include "mvdz.h"

/* supplies the input in order: puts up to len bytes in buffer and returns the count,
   0 only at the end, negative on a read error (MVDZ_IO); short counts are read again */
typedef ptrdiff_t (*mvdz_read)(void *context, uint8_t *buffer, size_t len);

/* receives the output in order, a segment at a time; segment is valid during the
   call; returning false stops (MVDZ_STOPPED) */
typedef bool (*mvdz_write)(void *context, const uint8_t *segment, size_t segment_len);

mvdz_error mvdz_decode(mvdz_read read, void *read_context, mvdz_write write,
                       void *write_context);
mvdz_error mvdz_encode(mvdz_read read, void *read_context, mvdz_write write,
                       void *write_context);

typedef struct mvdz_error {
    mvdz_error_kind kind;
    const char *message; /* static; NULL for MVDZ_OK */
} mvdz_error;

typedef enum mvdz_error_kind {
    MVDZ_OK, MVDZ_CORRUPT, MVDZ_INTERNAL, MVDZ_IO, MVDZ_MEMORY_LIMIT, MVDZ_NOT_MVDZ,
    MVDZ_STOPPED, MVDZ_UNSUPPORTED_VERSION
} mvdz_error_kind;
```

## Example

`hello.mvdz` to `hello.mvd` (`mvdz_encode` with the same callbacks goes the other way):

```c
#include "mvdz.h"

#include <stdio.h>

static ptrdiff_t read_file(void *context, uint8_t *buffer, size_t len) {
    size_t count = fread(buffer, 1, len, context);
    return ferror(context) ? -1 : (ptrdiff_t)count;
}

static bool write_segment(void *context, const uint8_t *segment, size_t segment_len) {
    return fwrite(segment, 1, segment_len, context) == segment_len;
}

int main(void) {
    FILE *input = fopen("hello.mvdz", "rb");
    FILE *output = fopen("hello.mvd", "wb");
    if (input == NULL || output == NULL) {
        return 1;
    }
    mvdz_error error = mvdz_decode(read_file, input, write_segment, output);
    fclose(input);
    fclose(output);
    if (error.kind != MVDZ_OK) {
        fprintf(stderr, "hello.mvdz: %s\n", error.message);
        remove("hello.mvd"); /* segments written before the error are not a demo */
        return 1;
    }
    return 0;
}
```

Build it with the library: `cc -std=c99 -Imvdz_c hello.c mvdz_c/mvdz.c -o hello`.
`mvdz.c` includes the other `.c` files (unity build) and exports only the names of
`mvdz.h`.

In memory: a `read` that copies from a buffer, a `write` that appends to one.
`tests/test.c` has both (`read_bytes_from`, `collect_segment`).

- `write` receives a segment after its CRC-32 is checked. The demo CRC-32
  check comes after the last segment, so an error can follow segments already written:
  discard them.
- Errors: `MVDZ_NOT_MVDZ`, `MVDZ_UNSUPPORTED_VERSION`, `MVDZ_CORRUPT` (`message` is the
  rule of FORMAT.md that was broken; a read that ends early is "incomplete file"),
  `MVDZ_IO` (`read` returned a negative count or more than asked), `MVDZ_MEMORY_LIMIT`
  (`malloc` failed), `MVDZ_STOPPED` (`write` returned false).
- The trailer's SHA-256 is not checked (FORMAT.md 2).
- No info function: a demo's size and duration are the sums of `raw_len` and
  `duration_ms` over the segment headers (FORMAT.md 2).
- `mvdz_encode` accepts any bytes and writes the header, each segment, then the trailer.
  Every segment is decoded and compared before it is written (`MVDZ_INTERNAL` if not).
  One thread; the Rust and Go encoders also code segments in parallel.
- No global state: calls from several threads are independent.
- Memory from `malloc`: the segment buffers (two to decode, four to encode), the walk
  state and the models of one segment; on the stack, 8 KiB of CRC-32 tables built per
  call. The segment size bounds it on any input; the
  sample demos decode in under 4 MiB of RSS and encode in about 4 MiB.

## Build and test

```
make mvdz.o               # the library: one compiler call
make test                 # unit tests + ../vectors, warnings as errors
make test SANITIZE=1      # ASan + UBSan
make fuzz                 # clang, libFuzzer: decode, then encode; corpora from ../vectors
MVDZ_TEST_DATA=$PWD/../testdata \
MVDZ_REFERENCE_CLI=$PWD/../mvdz_rust/target/release/mvdz make test-demos
make mvdz_bench           # for scripts/bench_cli.sh: MVDZ=mvdz_c/mvdz_bench
make format-check         # clang-format
```

`make test` also encodes the demo of each valid vector and compares the file with the
vector. `make test-demos` compresses each `sample/*.mvd` with the Rust tool and here,
compares the files, decodes here and compares the demos. `scripts/bench_cli.sh` compresses only the files missing from WORKDIR:
fill it with the Rust tool first; the 4-thread row repeats the 1-thread one.

Without make (MSVC): `cl /W3 tests\test.c /Fe:test.exe`, then `test.exe ..\vectors`.

## Layout

One `.c` per module, the names of `mvdz_rust/mvdz/src/` and `mvdz_go/`,
in dependency order: `error fields math format crc32 sha256 range walker segment protocol
decode encode`. The walk and the range coder run in both directions. `tests/test.c`
includes `mvdz.c` to reach the statics.
