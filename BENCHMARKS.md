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
interleaved within a round. The machine was idle otherwise (load 0.1 before the runs).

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
| mvdz, `-j 1` | 0.15 | 44.4 | 74.5 |
| mvdz, `-j 4` | 0.15 | 99.8 | 129.3 |
| gzip -9 | 0.47 | 113.7 | 207.5 |
| xz -9 | 0.36 | 36.4 | 64.1 |
| zstd -19 | 0.42 | 144.7 | 253.1 |

Single demos by size. The 199.5 MB file is the 32 demos of sample40 joined; the 2.0 MB
figures include starting the process.

| | 2.0 MB | 14.2 MB | 199.5 MB |
|---|---|---|---|
| compress, `-j 1` | 9.3 | 11.0 | 12.4 |
| compress, `-j 4` | 18.2 | 25.8 | 30.8 |
| decompress, `-j 1` | 29.8 | 39.4 | 40.4 |
| decompress, `-j 4` | 44.0 | 91.5 | 120.8 |

## Memory

The same three files:

| | 2.0 MB | 14.2 MB | 199.5 MB |
|---|---|---|---|
| compress, `-j 1` | 8.9 | 13.4 | 30.6 |
| compress, `-j 4` | 14.7 | 26.7 | 42.5 |
| decompress, `-j 1` | 4.5 | 5.5 | 8.0 |
| decompress, `-j 4` | 7.3 | 11.0 | 14.1 |

The tool holds the models and the segments in flight, not the demo.

## Segments at once

Several threads take four segments each at once; one thread takes one. Against one
segment for each thread, with 4 threads (seconds, MiB):

| | | one each | four each | time | memory |
|---|---|---|---|---|---|
| Rust | compress, sample8 | 2.37, 19.8 | 2.10, 29.1 | -11 % | +47 % |
| Rust | compress, 199.5 MB | 8.68, 34.0 | 6.49, 42.5 | -25 % | +25 % |
| Rust | decompress, sample8 | 0.59, 8.0 | 0.56, 11.7 | -6 % | +46 % |
| Rust | decompress, 199.5 MB | 2.19, 10.6 | 1.65, 14.1 | -25 % | +34 % |
| Go | compress, sample8 | 3.73, 36.1 | 3.41, 68.1 | -9 % | +89 % |
| Go | compress, 199.5 MB | 12.04, 50.6 | 10.81, 85.8 | -10 % | +70 % |
| Go | decompress, sample8 | 1.05, 15.6 | 0.93, 27.9 | -12 % | +80 % |
| Go | decompress, 199.5 MB | 3.54, 17.2 | 2.87, 30.5 | -19 % | +77 % |

For sample8 the memory is that of the demo that takes the most.

## Against rc.4

Size: mvdz files are 1.4 % larger than rc.4's on the stratified sample (both 0.19 of
raw).

Speed on sample8:

| | rc.4 | **mvdz** | change |
|---|---|---|---|
| compress, `-j 1` | 9.5 | **12.4** | +30 % |
| compress, `-j 4` | 15.3 | **25.3** | +66 % |
| decompress, `-j 1` | 33.1 | **40.5** | +22 % |
| decompress, `-j 4` | 68.7 | **95.7** | +39 % |

Memory on the 14.2 MB demo:

| | rc.4 | **mvdz** | change |
|---|---|---|---|
| compress, `-j 1` | 94.0 | **13.4** | -86 % |
| compress, `-j 4` | 103.8 | **26.7** | -74 % |
| decompress, `-j 1` | 23.2 | **5.5** | -76 % |
| decompress, `-j 4` | 24.5 | **11.0** | -55 % |

Memory on the 199.5 MB file:

| | rc.4 | **mvdz** | change |
|---|---|---|---|
| compress, `-j 1` | 1,226.2 | **30.6** | -98 % |
| compress, `-j 4` | 1,237.8 | **42.5** | -97 % |
| decompress, `-j 1` | 237.3 | **8.0** | -97 % |
| decompress, `-j 4` | 239.1 | **14.1** | -94 % |

rc.4's memory grows with the demo; mvdz holds the models and the segments in flight.

## Implementations

Rust (`mvdz`), Go (`Encoder`, `Reader`, file to file) and C (`mvdz_bench`, file
to file, one thread). The Go and Rust encoders write the same bytes.

Seconds for sample8 (53.2 MB), one process per demo:

| | Rust | Go | C |
|---|---|---|---|
| compress, 1 thread | 4.30 | 7.56 | - |
| compress, 4 threads | 2.10 | 3.41 | - |
| decompress, 1 thread | 1.31 | 2.18 | 1.50 |
| decompress, 4 threads | 0.56 | 0.93 | - |

Speed, the same runs:

| | Rust | Go | C |
|---|---|---|---|
| compress, 1 thread | 12.4 | 7.0 | - |
| compress, 4 threads | 25.3 | 15.6 | - |
| decompress, 1 thread | 40.5 | 24.3 | 35.4 |
| decompress, 4 threads | 95.7 | 57.4 | - |

Memory on the 14.2 MB demo:

| | Rust | Go | C |
|---|---|---|---|
| compress, 1 thread | 13.4 | 21.3 | - |
| compress, 4 threads | 26.7 | 67.1 | - |
| decompress, 1 thread | 5.5 | 10.5 | 3.9 |
| decompress, 4 threads | 11.0 | 23.7 | - |

Memory on the 199.5 MB file:

| | Rust | Go | C |
|---|---|---|---|
| compress, 1 thread | 30.6 | 39.5 | - |
| compress, 4 threads | 42.5 | 85.8 | - |
| decompress, 1 thread | 8.0 | 12.7 | 6.5 |
| decompress, 4 threads | 14.1 | 30.5 | - |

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
