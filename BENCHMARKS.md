# Benchmarks

mvdz at commit 27c363b against gzip, pigz, xz and zstd, every tool at its default level.

- Ratio: compressed size / raw `.mvd` size.
- Speed: MB of demo per second, MB = 10^6 bytes.
- Peak mem: peak resident memory, MiB (`/usr/bin/time -f %M`).

## Setup

|       |                                                      |
| ----- | ---------------------------------------------------- |
| CPU   | Intel i5-12400F, 6 cores, 12 threads                 |
| OS    | Linux 6.8, 64 GB memory                              |
| Build | Rust 1.101, `cargo build --release`; C: gcc 13.3 -O2 |
| Tools | gzip 1.12, pigz 2.8, xz 5.4.5, zstd 1.5.5            |
| Date  | 2026-12-30                                           |

One process per run, files on tmpfs, nothing else running. Each row is the median of
the rounds given; repeated runs differ by a few percent.

## Data

| name  | demo                                         | size     | rounds |
| ----- | -------------------------------------------- | -------- | ------ |
| set   | stratified: 585 demos drawn by era and size  | 1.19 GB  | 1      |
| small | `3fe477dc...`, 1on1, ztndm3, 10 min, 2025    | 2.0 MB   | 15     |
| large | `8a4a866a...`, 4on4, e1m2, 20 min, 2026      | 14.2 MB  | 5      |
| huge  | large, 15 times in one file                  | 212.7 MB | 3      |

Small and large are in sample40. No default window of xz or zstd spans a copy of
large, so huge compresses as large does.

## Set

4 threads. Min, median and max are per demo.

| format    | ratio | vs mvdz | min   | median | max   | encode   | decode   |
| --------- | ----- | ------- | ----- | ------ | ----- | -------- | -------- |
| mvdz -T4  | 0.254 | 1.00x   | 0.093 | 0.253  | 1.000 | 76 MB/s  | 144 MB/s |
| xz -T4    | 0.474 | 1.87x   | 0.048 | 0.461  | 0.633 | 4 MB/s   | 37 MB/s  |
| zstd -T4  | 0.611 | 2.41x   | 0.064 | 0.580  | 0.737 | 154 MB/s | 395 MB/s |
| gzip      | 0.614 | 2.42x   | 0.070 | 0.575  | 0.742 | 24 MB/s  | 138 MB/s |
| pigz -p 4 | 0.614 | 2.42x   | 0.070 | 0.575  | 0.742 | 87 MB/s  | 198 MB/s |

Every mvdz file decodes to its demo with the Rust and the C tool.

By era, from the list's era column. New demos are like the last two rows:

| era        | demos | mvdz  | xz    |
| ---------- | ----- | ----- | ----- |
| up to 2006 | 127   | 0.291 | 0.510 |
| 2007-10    | 95    | 0.267 | 0.493 |
| 2011-20    | 49    | 0.276 | 0.508 |
| 2021-22    | 82    | 0.272 | 0.497 |
| 2023-24    | 109   | 0.210 | 0.440 |
| 2025-26    | 106   | 0.220 | 0.452 |
| undated    | 17    | 0.833 | 0.188 |

The set samples rare kinds more than their share. Weighted by the list's weight column,
the archive is 0.245 for mvdz and 0.473 for xz.

xz is smaller than mvdz for 12 of the 585 demos:

- 4 files without MVD frames (zeroed temporary recordings, 7.8 MB, all undated): mvdz
  stores them as they are, ratio 1.000, where xz reaches 0.18. Without them the set
  is 0.249.
- 7 demos below 200 kB, by at most a few percent of the demo.
- 1 demo of 2.9 MB that repeats itself: 0.093 against 0.048.

## Small

1on1, ztndm3, 10 min, 2.0 MB, from 2025.

| format    | ratio | vs mvdz | encode   | decode   | encode peak mem | decode peak mem |
| --------- | ----- | ------- | -------- | -------- | --------------- | --------------- |
| mvdz -T1  | 0.200 | 1.00x   | 31 MB/s  | 60 MB/s  | 5.0 MiB         | 4.7 MiB         |
| mvdz -T4  | 0.200 | 1.00x   | 89 MB/s  | 163 MB/s | 12.5 MiB        | 9.7 MiB         |
| xz        | 0.426 | 2.13x   | 5 MB/s   | 40 MB/s  | 35.9 MiB        | 3.6 MiB         |
| xz -T4    | 0.426 | 2.13x   | 4 MB/s   | 40 MB/s  | 38.5 MiB        | 6.5 MiB         |
| zstd      | 0.576 | 2.88x   | 144 MB/s | 357 MB/s | 7.4 MiB         | 5.4 MiB         |
| zstd -T4  | 0.576 | 2.88x   | 144 MB/s | 358 MB/s | 7.4 MiB         | 5.4 MiB         |
| gzip      | 0.570 | 2.85x   | 23 MB/s  | 139 MB/s | 1.9 MiB         | 1.8 MiB         |
| pigz -p 4 | 0.570 | 2.85x   | 88 MB/s  | 200 MB/s | 4.6 MiB         | 2.2 MiB         |

## Large

4on4, e1m2, 20 min, 14.2 MB, from 2026.

| format    | ratio | vs mvdz | encode   | decode   | encode peak mem | decode peak mem |
| --------- | ----- | ------- | -------- | -------- | --------------- | --------------- |
| mvdz -T1  | 0.221 | 1.00x   | 28 MB/s  | 59 MB/s  | 5.3 MiB         | 5.3 MiB         |
| mvdz -T4  | 0.221 | 1.00x   | 93 MB/s  | 183 MB/s | 14.3 MiB        | 12.1 MiB        |
| xz        | 0.454 | 2.05x   | 3 MB/s   | 40 MB/s  | 95.0 MiB        | 9.8 MiB         |
| xz -T4    | 0.454 | 2.05x   | 3 MB/s   | 39 MB/s  | 114.6 MiB       | 29.5 MiB        |
| zstd      | 0.632 | 2.86x   | 174 MB/s | 635 MB/s | 26.5 MiB        | 5.9 MiB         |
| zstd -T4  | 0.632 | 2.86x   | 277 MB/s | 641 MB/s | 28.2 MiB        | 5.6 MiB         |
| gzip      | 0.650 | 2.94x   | 24 MB/s  | 147 MB/s | 1.9 MiB         | 1.8 MiB         |
| pigz -p 4 | 0.649 | 2.93x   | 103 MB/s | 225 MB/s | 4.8 MiB         | 2.2 MiB         |

## Huge

Large, 15 times in one file, 212.7 MB.

| format    | ratio | vs mvdz | encode   | decode   | encode peak mem | decode peak mem |
| --------- | ----- | ------- | -------- | -------- | --------------- | --------------- |
| mvdz -T1  | 0.221 | 1.00x   | 29 MB/s  | 61 MB/s  | 5.4 MiB         | 5.7 MiB         |
| mvdz -T4  | 0.221 | 1.00x   | 100 MB/s | 198 MB/s | 15.7 MiB        | 15.1 MiB        |
| xz        | 0.453 | 2.05x   | 3 MB/s   | 41 MB/s  | 95.0 MiB        | 9.8 MiB         |
| xz -T4    | 0.454 | 2.05x   | 10 MB/s  | 133 MB/s | 545.9 MiB       | 220.9 MiB       |
| zstd      | 0.632 | 2.86x   | 197 MB/s | 737 MB/s | 46.6 MiB        | 5.9 MiB         |
| zstd -T4  | 0.632 | 2.86x   | 667 MB/s | 743 MB/s | 99.8 MiB        | 5.9 MiB         |
| gzip      | 0.650 | 2.94x   | 24 MB/s  | 153 MB/s | 1.9 MiB         | 1.8 MiB         |
| pigz -p 4 | 0.649 | 2.94x   | 105 MB/s | 234 MB/s | 4.9 MiB         | 2.1 MiB         |

## Findings

- Over the set, mvdz files are 1.9 times smaller than xz and 2.4 times smaller than
  gzip and zstd; for a whole game, 2.1 and 2.9 times.
- zstd is faster in both directions; gzip and pigz decode faster. mvdz is faster than
  xz in both.
- mvdz memory does not grow with the demo: a thread holds one 256 KiB segment.
- mvdz scales with threads at every size. xz and zstd thread in blocks of megabytes,
  so they gain only on huge.
- A file without MVD frames is not compressed at all.

## Implementations

Large, one thread. Rust is the `mvdz` tool, C is `mvdz_c/mvdz_bench`. Both write the
same file. Go is not measured: it has no command-line tool.

|      | encode  | decode  | encode peak mem | decode peak mem |
| ---- | ------- | ------- | --------------- | --------------- |
| Rust | 29 MB/s | 60 MB/s | 5.3 MiB         | 5.3 MiB         |
| C    | 19 MB/s | 45 MB/s | 3.4 MiB         | 3.0 MiB         |

## Reproducing

```sh
scripts/fetch_samples.sh sample40 demos/sample40
scripts/fetch_samples.sh stratified demos/stratified
cargo build --release --manifest-path mvdz_rust/Cargo.toml
make -C mvdz_c mvdz_bench
scripts/bench.sh demos/sample40/3fe477dc*.mvd demos/sample40/8a4a866a*.mvd demos/stratified \
  benchmarks/samples/stratified.tsv
```
