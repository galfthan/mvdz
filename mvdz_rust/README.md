# mvdz_rust

MVDZ encoder and decoder in Rust, safe code only ([FORMAT.md](../FORMAT.md)). The
library is `mvdz`, the CLI is `mvdz_cli` (binary `mvdz`).

## API

```rust
// one pass over the input, with a decode check per segment
impl Encoder {
    pub fn new() -> Self
    pub fn max_threads(self, max_threads: u8) -> Self     // 0, the default: one per core
    pub fn encode(&self, input: impl Read, output: impl Write) -> Result<()>
}

// streaming: implements std::io::Read
impl<R: Read> Decoder<R> {
    pub fn new(input: R) -> Result<Self>                  // reads the header
    pub fn max_threads(self, max_threads: u8) -> Self     // 0, the default: one per core
}

// decodes without output; also checks the trailer's SHA-256
pub fn verify(input: impl Read, max_threads: u8) -> Result<()>

// the segment headers and the trailer, without decoding
impl Info {
    pub fn read(input: impl Read + Seek) -> Result<Self>
    pub fn size(&self) -> u64                             // the sum over the segments
    pub fn duration(&self) -> Duration                    // the sum over the segments: claims
    pub fn crc32(&self) -> u32                            // checked by decoding
    pub fn sha256(&self) -> &[u8; 32]                     // a claim: checked by verify only
}

pub enum Error {
    Corrupt(&'static str), Internal(&'static str), Io(io::ErrorKind),
    MemoryLimit(&'static str), NotMvdz, UnsupportedVersion,   // MemoryLimit: out of memory
}
pub type Result<T> = std::result::Result<T, Error>;
```

## Example

`hello.mvd` to `hello.mvdz` and back:

```rust
use std::fs::File;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    // hello.mvd -> hello.mvdz
    mvdz::Encoder::new().encode(File::open("hello.mvd")?, File::create("hello.mvdz")?)?;

    // hello.mvdz -> hello.mvd
    let mut decoder = mvdz::Decoder::new(File::open("hello.mvdz")?)?;
    std::io::copy(&mut decoder, &mut File::create("hello.mvd")?)?;
    Ok(())
}
```

In memory: give `encode` a `std::io::Cursor` over the demo and a `Vec` to write to, and
call `read_to_end` on a `Decoder` over a slice. `Encoder::new().max_threads(4)`, and
the same on a `Decoder`: each thread holds one segment of at most 256 KiB and its models.
`Info::read(file)` gives the size, duration, CRC-32 and SHA-256 without decoding.

Decoders never panic on corrupt input; they return an error. `Decoder` yields only
checked bytes: each segment's CRC-32 is checked before its bytes are returned, the
demo CRC-32 before the end.

Decoding during a download: the input fails with `ErrorKind::WouldBlock` when no bytes
have arrived, `read` passes it on, call `read` again. `Decoder::new` needs the whole
header (8 bytes).

## Command line

```
mvdz compress   [-j threads] [-f] [--rm] files... | in out.mvdz | -o out.mvdz in
mvdz decompress [-j threads] [-f] [--rm] files... | in.mvdz out | -o out in.mvdz
mvdz info       file.mvdz...                 size, duration, CRC-32 and SHA-256 as JSON
mvdz verify     [-j threads] file.mvdz...    decompress checks, plus the SHA-256
```

`verify` prints `file: ok` per good file and exits 1 if any file fails. `decompress`
does not check the trailer's SHA-256: it is a claim (FORMAT.md 8).

`mvdz` without arguments prints the full usage. Build it with `cargo build --release`
(`target/release/mvdz`) or `cargo install --path mvdz_cli`.

## WebAssembly

The library builds for `wasm32-unknown-unknown` (`cargo build --lib -p mvdz --target
wasm32-unknown-unknown`). There, encoding and decoding are single-threaded; every
dependency is pure Rust, so nothing changes between targets.

## Tests

```
cargo fmt
cargo clippy --workspace --all-targets -- -D warnings
cargo nextest run             # cargo install cargo-nextest once
cargo test --doc              # the documentation examples, which nextest leaves out
```

- The tests run on synthetic demos and the vectors of `../vectors`. Tests that can also
  use real demos read them from `$MVDZ_TEST_DATA/sample/` (demos named `<sha256>.mvd`)
  and say so when it is unset: `scripts/fetch_samples.sh sample8 testdata/sample`, then
  `MVDZ_TEST_DATA=$PWD/testdata`.
- `MVDZ_WRITE_VECTORS=1` regenerates the vectors using synthetic data and two demos in
  `$MVDZ_TEST_DATA/sample/`, sample8's `3fe477dc...` and stratified's `03fc8ec2...`.
- Fuzz targets are in `mvdz/fuzz/` (`cargo +nightly fuzz run decode`; also
  `stream_reader`, `compress_rt` and the structure-aware `gen_rt`).
- Speed: `MVDZ_BENCH_DEMOS=$PWD/demos/sample8 cargo bench --bench codec` times every
  `*.mvd` in that directory at 4 threads and at 1, with criterion.

## Dependencies

All permissive, all pure Rust: `sha2` and its RustCrypto dependencies and `crc32fast`
(MIT/Apache-2.0); the tests also use `anyhow`, `pretty_assertions` and `serde_json`,
the benchmark `criterion`.
