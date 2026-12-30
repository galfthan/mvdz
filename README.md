# mvdz

> Lossless compression of QuakeWorld MVD demos

An `.mvdz` decodes to the exact bytes of its `.mvd`, at a fifth of the size.

**Release candidate: the format may change before 1.0. Keep the original `.mvd` files.**

## Numbers

- Data: 4on4 game (14.2 MB) from 2026
- CPU: Intel i5-12400F

| format    | ratio | vs mvdz | encode   | decode   | encode peak mem | decode peak mem |
| --------- | ----- | ------- | -------- | -------- | --------------- | --------------- |
| mvdz -j 4 | 0.22  | 1.0x    | 93 MB/s  | 183 MB/s | 14 MiB          | 12 MiB          |
| xz -T4    | 0.45  | 2.1x    | 3 MB/s   | 39 MB/s  | 115 MiB         | 30 MiB          |
| zstd -T4  | 0.63  | 2.9x    | 277 MB/s | 641 MB/s | 28 MiB          | 6 MiB           |
| gzip      | 0.65  | 2.9x    | 24 MB/s  | 147 MB/s | 2 MiB           | 2 MiB           |
| pigz -p 4 | 0.65  | 2.9x    | 103 MB/s | 225 MB/s | 5 MiB           | 2 MiB           |

585 demos, a 1on1 game, a 200 MB demo and one thread: [BENCHMARKS.md](BENCHMARKS.md).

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
- Decoding does not check the stored duration or SHA-256.
- `mvdz verify` checks the SHA-256; nothing checks the duration.

## Contents

|                                                        |                              |                            |
| ------------------------------------------------------ | ---------------------------- | -------------------------- |
| [FORMAT.md](FORMAT.md)                                 | the specification            | test vectors in `vectors/` |
| [mvdz_rust/mvdz_cli](mvdz_rust/README.md#command-line) | the `mvdz` command-line tool |                            |
| [mvdz_rust/mvdz](mvdz_rust/README.md)                  | Rust encoder and decoder     | safe code only             |
| [mvdz_go](mvdz_go/README.md)                           | Go encoder and decoder       | standard library only      |
| [mvdz_c](mvdz_c/README.md)                             | C99 encoder and decoder      | no dependencies            |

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

## License

MIT ([LICENSE](LICENSE)). Every dependency is MIT, Apache-2.0 or BSD. Links into
GPL-2 QuakeWorld engines and servers.
