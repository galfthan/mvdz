# Benchmarks

mvdz (format version 3) against rc.4 (`master`, format version 1) and general-purpose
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
interleaved within a round. The machine was idle otherwise (load 0.1 before the runs).

rc.4 is `master` at 0bc8817, measured in the same session with the same feature set:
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

The whole archive would take about 23.6 GB as mvdz.

By year of the demo:

| era | demos | mvdz | gzip -9 | xz -9e | zstd -19 |
|---|---|---|---|---|---|
| up to 2006 | 127 | 0.27 | 0.61 | 0.51 | 0.55 |
| 2007-2010 | 95 | 0.24 | 0.61 | 0.49 | 0.55 |
| 2011-2020 | 49 | 0.25 | 0.62 | 0.51 | 0.57 |
| 2021-2022 | 19 | 0.18 | 0.61 | 0.44 | 0.55 |
| 2023-2024 | 43 | 0.18 | 0.60 | 0.43 | 0.54 |
| 2025-2026 | 45 | 0.16 | 0.49 | 0.36 | 0.44 |

Recent demos hold about 62 snapshots a second where older ones hold 20 to 27: a smaller
time step is easier to predict.

Demos that record player inputs (usercmd blocks; 10 demos of 36 MB): mvdz 0.11, gzip
0.40.

## Speed

sample8, decoding against general-purpose tools (`scripts/bench_cli.sh`; batch: 4
processes at once, one thread each):

| decoder | size / raw | 1 process | batch of 4 |
|---|---|---|---|
| mvdz, `-j 1` | 0.15 | 49.0 | 84.8 |
| mvdz, `-j 4` | 0.15 | 103.7 | 137.7 |
| gzip -9 | 0.47 | 109.3 | 195.6 |
| xz -9 | 0.36 | 36.6 | 61.8 |
| zstd -19 | 0.42 | 149.2 | 237.6 |

Single demos by size. The 199.5 MB file is the 32 demos of sample40 joined; the 2.0 MB
figures include starting the process.

| | 2.0 MB | 14.2 MB | 199.5 MB |
|---|---|---|---|
| compress, `-j 1` | 10.2 | 11.8 | 12.5 |
| compress, `-j 4` | 16.1 | 25.4 | 30.7 |
| decompress, `-j 1` | 28.0 | 38.4 | 43.7 |
| decompress, `-j 4` | 43.3 | 93.7 | 115.7 |

## Memory

The same three files:

| | 2.0 MB | 14.2 MB | 199.5 MB |
|---|---|---|---|
| compress, `-j 1` | 8.8 | 13.4 | 30.6 |
| compress, `-j 4` | 14.6 | 26.8 | 42.8 |
| decompress, `-j 1` | 4.5 | 5.5 | 8.1 |
| decompress, `-j 4` | 7.4 | 11.0 | 14.1 |

The tool holds the models and the segments in flight, not the demo.

## Segments at once

Several threads take four segments each at once; one thread takes one. Against one
segment for each thread, with 4 threads (seconds, MiB):

| | | one each | four each | time | memory |
|---|---|---|---|---|---|
| Rust | compress, sample8 | 2.80, 19.7 | 2.11, 29.5 | -25 % | +50 % |
| Rust | compress, 199.5 MB | 8.62, 34.4 | 6.50, 42.8 | -25 % | +24 % |
| Rust | decompress, sample8 | 0.72, 8.0 | 0.58, 11.4 | -20 % | +43 % |
| Rust | decompress, 199.5 MB | 2.18, 10.5 | 1.73, 14.1 | -21 % | +34 % |
| Go | compress, sample8 | 4.09, 37.1 | 3.49, 68.0 | -15 % | +83 % |
| Go | compress, 199.5 MB | 11.95, 55.5 | 10.58, 85.2 | -11 % | +54 % |
| Go | decompress, sample8 | 1.21, 18.0 | 1.01, 29.8 | -16 % | +66 % |
| Go | decompress, 199.5 MB | 3.75, 22.9 | 2.94, 35.8 | -22 % | +56 % |

For sample8 the memory is that of the demo that takes the most.

## Against rc.4

Size: mvdz files are 1.4 % larger than rc.4's on the stratified sample (both 0.19 of
raw).

Speed on sample8:

| | rc.4 | **mvdz** | change |
|---|---|---|---|
| compress, `-j 1` | 10.0 | **12.0** | +20 % |
| compress, `-j 4` | 14.7 | **25.2** | +71 % |
| decompress, `-j 1` | 33.9 | **42.8** | +26 % |
| decompress, `-j 4` | 64.1 | **92.5** | +44 % |

Memory on the 14.2 MB demo:

| | rc.4 | **mvdz** | change |
|---|---|---|---|
| compress, `-j 1` | 94.1 | **13.4** | -86 % |
| compress, `-j 4` | 104.0 | **26.8** | -74 % |
| decompress, `-j 1` | 23.2 | **5.5** | -76 % |
| decompress, `-j 4` | 24.7 | **11.0** | -55 % |

Memory on the 199.5 MB file:

| | rc.4 | **mvdz** | change |
|---|---|---|---|
| compress, `-j 1` | 1,226.2 | **30.6** | -98 % |
| compress, `-j 4` | 1,236.8 | **42.8** | -97 % |
| decompress, `-j 1` | 237.3 | **8.1** | -97 % |
| decompress, `-j 4` | 239.1 | **14.1** | -94 % |

rc.4's memory grows with the demo; mvdz holds the models and the segments in flight.

## Implementations

Rust (`mvdz`), Go (`Encoder`, `Reader`, file to file) and C (`mvdz_bench`, file
to file, one thread). The Go and Rust encoders write the same bytes.

Seconds for sample8 (53.2 MB), one process per demo:

| | Rust | Go | C |
|---|---|---|---|
| compress, 1 thread | 4.42 | 7.56 | - |
| compress, 4 threads | 2.11 | 3.49 | - |
| decompress, 1 thread | 1.24 | 2.35 | 1.38 |
| decompress, 4 threads | 0.58 | 1.01 | - |

Speed, the same runs:

| | Rust | Go | C |
|---|---|---|---|
| compress, 1 thread | 12.0 | 7.0 | - |
| compress, 4 threads | 25.2 | 15.2 | - |
| decompress, 1 thread | 42.8 | 22.6 | 38.5 |
| decompress, 4 threads | 92.5 | 52.5 | - |

Memory on the 14.2 MB demo:

| | Rust | Go | C |
|---|---|---|---|
| compress, 1 thread | 13.4 | 22.5 | - |
| compress, 4 threads | 26.8 | 65.9 | - |
| decompress, 1 thread | 5.5 | 12.5 | 3.9 |
| decompress, 4 threads | 11.0 | 21.0 | - |

Memory on the 199.5 MB file:

| | Rust | Go | C |
|---|---|---|---|
| compress, 1 thread | 30.6 | 47.4 | - |
| compress, 4 threads | 42.8 | 85.2 | - |
| decompress, 1 thread | 8.1 | 18.7 | 6.5 |
| decompress, 4 threads | 14.1 | 35.8 | - |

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
