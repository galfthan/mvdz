# mvdz

> Lossless compression of QuakeWorld MVD demos

An `.mvdz` decodes to the exact bytes of its `.mvd`, at a fifth of the size.

**Release candidate: the format may change before 1.0. Keep the original `.mvd` files.**

## Numbers

- Data: 32 demos, 199.5 MB, one process per demo
- CPU: Intel i5-12400F

| format    | ratio | vs mvdz | encode   | decode   | encode peak mem | decode peak mem |
| --------- | ----- | ------- | -------- | -------- | --------------- | --------------- |
| mvdz -j 4 | 0.19  | 1.0x    | 101 MB/s | 193 MB/s | 15 MiB          | 13 MiB          |
| xz -T4    | 0.41  | 2.1x    | 4 MB/s   | 47 MB/s  | 229 MiB         | 59 MiB          |
| zstd -T4  | 0.55  | 2.8x    | 256 MB/s | 553 MB/s | 55 MiB          | 6 MiB           |
| gzip      | 0.55  | 2.9x    | 25 MB/s  | 148 MB/s | 2 MiB           | 2 MiB           |
| pigz -p 4 | 0.55  | 2.9x    | 108 MB/s | 243 MB/s | 5 MiB           | 2 MiB           |

Earlier measurements on other hardware: [BENCHMARKS.md](BENCHMARKS.md).

## Design

- **Parsed, not guessed**: the demo is walked command by command; positions and
  angles are coded as the difference from a prediction.
- **One coder**: an adaptive range coder, its models empty at each segment start.
- **Segments**: whole frames, at most 256 KiB, each decodable alone. Decoding
  streams, runs in parallel and never holds the demo.
- **Any input**: bytes that do not parse, or do not shrink, are stored as is.
- **Checked**: CRC-32 per segment and per demo, SHA-256 of the demo in the trailer.
- **Deterministic**: one demo, one file. The three encoders write the same bytes.
- **Closed**: no extension points. A reader refuses any version but its own.

### Limits

- One demo per file.
- Size, duration and SHA-256 are read without decoding, but duration and SHA-256
  are claims until verified.

## Contents

|                                  |                                                          |
| -------------------------------- | -------------------------------------------------------- |
| [FORMAT.md](FORMAT.md)           | the specification, 559 lines; test vectors in `vectors/` |
| [mvdz_rust](mvdz_rust/README.md) | library and command-line tool, safe code only            |
| [mvdz_go](mvdz_go/README.md)     | package, standard library only                           |
| [mvdz_c](mvdz_c/README.md)       | C99 encoder and decoder, no dependencies                 |

## Usage

```sh
cargo install --path mvdz_rust/mvdz_cli

mvdz compress game.mvd       # writes game.mvdz
mvdz decompress game.mvdz    # writes game.mvd
mvdz info game.mvdz          # size, duration, CRC-32 and SHA-256 as JSON
mvdz verify game.mvdz        # every check, including the SHA-256
```

Static Linux binaries: [releases](https://github.com/galfthan/mvdz/releases).

## Contributing

[Issues and pull requests](https://github.com/galfthan/mvdz/issues) are welcome.
Format changes go through FORMAT.md first. Pull requests from automated agents
need a human author who reviews and answers for them.
Releases: [CHANGELOG.md](CHANGELOG.md).

## License

MIT ([LICENSE](LICENSE)). Every dependency is MIT, Apache-2.0 or BSD. Links into
GPL-2 QuakeWorld engines and servers.
