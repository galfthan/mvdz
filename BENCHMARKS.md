# Benchmarks

mvdz against 1.0.0-rc.4 (commit 0bc8817) and general-purpose
compressors, with the Rust tool; then the Rust, Go and C implementations side by side.

- Ratio: compressed size / raw `.mvd` size.
- Speed: MB/s of raw demo, MB = 10^6 bytes.
- Memory: peak resident memory, MiB (`/usr/bin/time -f %M`).

## Setup

| | |
|---|---|
| CPU | Intel Xeon (Skylake), virtual machine, 4 cores |
| Memory | 7.6 GB |
| OS | Linux 7.0 |
| Build | Rust 1.100, `cargo build --release`, baseline `x86-64`; Go 1.27; C: gcc 15.2 `-O2` |
| Pinning | none |
| Date | 2026-12-13 |

One process per file, files on tmpfs, the median of 5 rounds, the configurations
interleaved within a round. The machine was idle otherwise.

rc.4 was measured in the same session with the same feature set:
normal level, `-s 256K` segments, the compress self-check, and `--trusted` (CRC checks
only, as this version).

## Data

The archive: 50,951 demos from QuakeWorld servers, about 2000 to 2026, 72.0 GB as gzip,
about 112 GB raw.

| sample | demos | raw | used for |
|---|---|---|---|
| stratified | 379 | 969 MB | ratios; by era and size, weighted to the archive |
| sample8 | 8 | 53.2 MB | speeds; 0.79 to 6.2 MB, and one of 35.5 MB with usercmd blocks |
| sample40 | 32 | 200 MB | single demos by size |

The lists are in [`benchmarks/samples/`](benchmarks/samples);
`scripts/fetch_samples.sh <set> <dir>` downloads a set and checks every SHA-256.

## Ratio

The 379 stratified demos, weighted to the archive:

| format | size / raw |
|---|---|
| **mvdz** | **0.19** |
| gzip -9 | 0.57 |
| xz -9e | 0.43 |
| zstd -19 | 0.51 |
| the archive's gzip | 0.59 |

The whole archive would take about 23.2 GB as mvdz.

By year of the demo:

| era | demos | mvdz | gzip -9 | xz -9e | zstd -19 |
|---|---|---|---|---|---|
| up to 2006 | 127 | 0.26 | 0.61 | 0.51 | 0.55 |
| 2007-2010 | 95 | 0.24 | 0.61 | 0.49 | 0.55 |
| 2011-2020 | 49 | 0.25 | 0.62 | 0.51 | 0.57 |
| 2021-2022 | 19 | 0.18 | 0.61 | 0.44 | 0.55 |
| 2023-2024 | 43 | 0.18 | 0.60 | 0.43 | 0.54 |
| 2025-2026 | 45 | 0.15 | 0.49 | 0.36 | 0.44 |

Recent demos hold about 62 snapshots a second where older ones hold 20 to 27: a smaller
time step is easier to predict.

Demos that record player inputs (usercmd blocks; 10 demos of 36 MB): mvdz 0.11, gzip
0.40.

## Speed

sample8, decoding against general-purpose tools (`scripts/bench_cli.sh`; batch: 4
processes at once, one thread each):

| decoder | size / raw | 1 process | batch of 4 |
|---|---|---|---|
| mvdz, `-j 1` | 0.14 | 50.7 | 86.4 |
| mvdz, `-j 4` | 0.14 | 112.2 | 144.3 |
| gzip -9 | 0.47 | 108.5 | 199.1 |
| xz -9 | 0.36 | 38.8 | 67.9 |
| zstd -19 | 0.42 | 156.9 | 261.5 |

Single demos by size. The 199.5 MB file is the 32 demos of sample40 joined; the 2.0 MB
figures include starting the process.

| | 2.0 MB | 14.2 MB | 199.5 MB |
|---|---|---|---|
| compress, `-j 1` | 10.2 | 12.9 | 14.5 |
| compress, `-j 4` | 15.7 | 25.7 | 33.6 |
| decompress, `-j 1` | 31.6 | 39.4 | 46.4 |
| decompress, `-j 4` | 43.8 | 96.8 | 128.2 |

## Memory

The same three files:

| | 2.0 MB | 14.2 MB | 199.5 MB |
|---|---|---|---|
| compress, `-j 1` | 9.3 | 14.3 | 31.9 |
| compress, `-j 4` | 15.8 | 34.4 | 68.3 |
| decompress, `-j 1` | 4.6 | 5.6 | 8.7 |
| decompress, `-j 4` | 7.2 | 10.8 | 14.8 |

The tool holds the models and the segments in flight, not the demo. Where the joined
file passes from one demo to the next, several threads first walk a batch with the
protocol of the demo before and walk it again: that is the peak of its `-j 4` compress
figures here and below.

## Segments at once

Several threads take four segments each at once; one thread takes one. Against one
segment for each thread, with 4 threads (seconds, MiB):

| | | one each | four each | time | memory |
|---|---|---|---|---|---|
| Rust | compress, sample8 | 2.58, 17.8 | 2.03, 30.5 | -21 % | +71 % |
| Rust | compress, 199.5 MB | 8.15, 46.1 | 5.94, 68.3 | -27 % | +48 % |
| Rust | decompress, sample8 | 0.71, 8.1 | 0.56, 11.5 | -21 % | +42 % |
| Rust | decompress, 199.5 MB | 2.17, 11.3 | 1.56, 14.8 | -28 % | +31 % |
| Go | compress, sample8 | 3.75, 36.7 | 3.18, 69.1 | -15 % | +88 % |
| Go | compress, 199.5 MB | 11.20, 85.6 | 9.37, 149.3 | -16 % | +74 % |
| Go | decompress, sample8 | 1.07, 15.1 | 0.86, 26.5 | -20 % | +75 % |
| Go | decompress, 199.5 MB | 3.32, 17.2 | 2.49, 30.8 | -25 % | +79 % |

For sample8 the memory is that of the demo that takes the most.

## Against rc.4

Size: mvdz files are 0.4 % smaller than rc.4's on the stratified sample (both 0.19 of
raw).

Speed on sample8:

| | rc.4 | **mvdz** | change |
|---|---|---|---|
| compress, `-j 1` | 10.5 | **14.5** | +38 % |
| compress, `-j 4` | 15.0 | **26.1** | +74 % |
| decompress, `-j 1` | 36.2 | **46.9** | +30 % |
| decompress, `-j 4` | 66.5 | **94.5** | +42 % |

Memory on the 14.2 MB demo:

| | rc.4 | **mvdz** | change |
|---|---|---|---|
| compress, `-j 1` | 94.1 | **14.3** | -85 % |
| compress, `-j 4` | 103.8 | **34.4** | -67 % |
| decompress, `-j 1` | 23.2 | **5.6** | -76 % |
| decompress, `-j 4` | 24.6 | **10.8** | -56 % |

Memory on the 199.5 MB file:

| | rc.4 | **mvdz** | change |
|---|---|---|---|
| compress, `-j 1` | 1,226.1 | **31.9** | -97 % |
| compress, `-j 4` | 1,236.8 | **68.3** | -94 % |
| decompress, `-j 1` | 237.3 | **8.7** | -96 % |
| decompress, `-j 4` | 239.2 | **14.8** | -94 % |

rc.4's memory grows with the demo; mvdz holds the models and the segments in flight.

## Implementations

Rust (`mvdz`), Go (`Encoder`, `Reader`, file to file) and C (`mvdz_bench`, file
to file, one thread). The Go and Rust encoders write the same bytes.

Seconds for sample8 (53.2 MB), one process per demo:

| | Rust | Go | C |
|---|---|---|---|
| compress, 1 thread | 3.67 | 6.22 | - |
| compress, 4 threads | 2.03 | 3.18 | - |
| decompress, 1 thread | 1.13 | 1.97 | 1.24 |
| decompress, 4 threads | 0.56 | 0.86 | - |

Speed, the same runs:

| | Rust | Go | C |
|---|---|---|---|
| compress, 1 thread | 14.5 | 8.5 | - |
| compress, 4 threads | 26.1 | 16.7 | - |
| decompress, 1 thread | 46.9 | 27.0 | 43.0 |
| decompress, 4 threads | 94.5 | 62.0 | - |

Memory on the 14.2 MB demo:

| | Rust | Go | C |
|---|---|---|---|
| compress, 1 thread | 14.3 | 27.4 | - |
| compress, 4 threads | 34.4 | 72.3 | - |
| decompress, 1 thread | 5.6 | 10.8 | 4.1 |
| decompress, 4 threads | 10.8 | 20.6 | - |

Memory on the 199.5 MB file:

| | Rust | Go | C |
|---|---|---|---|
| compress, 1 thread | 31.9 | 45.9 | - |
| compress, 4 threads | 68.3 | 149.3 | - |
| decompress, 1 thread | 8.7 | 13.0 | 7.2 |
| decompress, 4 threads | 14.8 | 30.8 | - |

## Reproducing

```
scripts/fetch_samples.sh sample8 demos/sample8
scripts/fetch_samples.sh stratified demos/stratified

# decode speed against gzip, xz and zstd
ls demos/sample8/*.mvd > demos/sample8.list
scripts/bench_cli.sh demos/cli-bench demos/sample8.list

# the C decoder, on the files the run above compressed
make -C mvdz_c mvdz_bench
MVDZ=mvdz_c/mvdz_bench scripts/bench_cli.sh demos/cli-bench demos/sample8.list

# library speeds with criterion
MVDZ_BENCH_DEMOS=$PWD/demos/sample8 cargo bench --manifest-path mvdz_rust/Cargo.toml --bench codec

# round trips of every demo
cargo run --manifest-path mvdz_rust/Cargo.toml --release --example sweep -- demos/stratified/*.mvd
```
