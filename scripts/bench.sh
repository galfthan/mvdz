#!/bin/bash
# The tables of BENCHMARKS.md: ratio, encode and decode speed and peak memory of mvdz
# against gzip, pigz, xz and zstd at their default levels. Run nothing else meanwhile.
#
#   scripts/bench.sh SMALL.mvd LARGE.mvd SET_DIR [SET_LIST.tsv]
#
# Every demo of SET_DIR at 4 threads, one round, each mvdz file also decoded by the C
# tool; with SET_LIST (benchmarks/samples/stratified.tsv) also the ratio per era and
# weighted to the archive. Then three inputs at 1 and 4 threads, median of several rounds: SMALL (a 1on1
# game), LARGE (a 4on4 game) and LARGE repeated to HUGE_SIZE bytes. One process per
# run. Speed is MB of demo per second (MB = 10^6 bytes), memory the largest peak RSS.
# Environment: MVDZ (default mvdz_rust/target/release/mvdz), MVDZ_C (default
# mvdz_c/mvdz_bench), WORK_DIR (default /dev/shm/mvdz-bench, removed).
set -eu
export LC_ALL=C
SMALL=$1
LARGE=$2
SET_DIR=$3
SET_LIST=${4:-}
WORK_DIR=${WORK_DIR:-/dev/shm/mvdz-bench}
MVDZ=${MVDZ:-mvdz_rust/target/release/mvdz}
MVDZ_C=${MVDZ_C:-mvdz_c/mvdz_bench}
HUGE_SIZE=200000000
SMALL_ROUNDS=15
LARGE_ROUNDS=5
HUGE_ROUNDS=3
PEAK=$WORK_DIR/peak
TOOLS=("mvdz -j 1" "mvdz -j 4" "xz" "xz -T4" "zstd" "zstd -T4" "gzip" "pigz -p 4")
SET_TOOLS=("mvdz -j 4" "xz -T4" "zstd -T4" "gzip" "pigz -p 4")

main() {
  rm -rf "$WORK_DIR"
  mkdir -p "$WORK_DIR/set"
  cp "$SET_DIR"/*.mvd "$WORK_DIR/set/"
  set_table
  rm -rf "$WORK_DIR/set"

  cp "$SMALL" "$WORK_DIR/small.mvd"
  cp "$LARGE" "$WORK_DIR/large.mvd"
  local size copies
  size=$(stat -c %s "$LARGE")
  copies=$(((HUGE_SIZE + size - 1) / size))
  for _ in $(seq $copies); do cat "$LARGE"; done > "$WORK_DIR/huge.mvd"

  table "Small" small $SMALL_ROUNDS "${TOOLS[@]}"
  table "Large" large $LARGE_ROUNDS "${TOOLS[@]}"
  table "Huge: large, $copies times" huge $HUGE_ROUNDS "${TOOLS[@]}"
  table "Implementations" large $LARGE_ROUNDS "mvdz -j 1" "mvdz_c"

  rm -rf "$WORK_DIR"
}

set_table() {
  local raw
  raw=$(cat "$WORK_DIR/set"/*.mvd | wc -c)
  echo "## Set ($(ls "$WORK_DIR/set" | wc -l) demos, $raw bytes, load $(cut -d' ' -f1 /proc/loadavg))"
  echo
  echo "| format | ratio | vs mvdz | min | median | max | encode | decode |"
  echo "|---|---|---|---|---|---|---|---|"
  mvdz_bytes=0
  for tool in "${SET_TOOLS[@]}"; do set_row "$tool" "$raw"; done
  [ -z "$SET_LIST" ] || era_table
}

# Columns of SET_LIST: sha256, era, size_tercile, year, gz_bytes, weight.
era_table() {
  echo
  echo "| era | demos | mvdz | xz |"
  echo "|---|---|---|---|"
  awk -F'\t' '
    FILENAME == ARGV[1] { if ($1 !~ /^(#|sha256)/) { era[$1] = $2; weight[$1] = $6 } next }
    { split($0, size, " "); tool = FILENAME == ARGV[2] ? "mvdz" : "xz"; sha = size[1] }
    tool == "mvdz" { demos[era[sha]]++; raw[era[sha]] += size[2]; weighted_raw += weight[sha] * size[2] }
    { coded[tool, era[sha]] += size[3]; weighted[tool] += weight[sha] * size[3] }
    END {
      for (name in demos)
        printf "| %s | %d | %.3f | %.3f |\n", name, demos[name], coded["mvdz", name] / raw[name], coded["xz", name] / raw[name] | "sort"
      close("sort")
      printf "\nWeighted to the archive: mvdz %.3f, xz %.3f\n", weighted["mvdz"] / weighted_raw, weighted["xz"] / weighted_raw
    }' "$SET_LIST" "$WORK_DIR/sizes-mvdz" "$WORK_DIR/sizes-xz"
}

set_row() { # tool raw
  local tool=$1 raw=$2
  local coded=$WORK_DIR/set-coded decoded=$WORK_DIR/decoded
  local start encode_secs decode_secs bytes spread differing=0
  rm -rf "$coded"
  mkdir -p "$coded"

  start=$(date +%s.%N)
  for demo in "$WORK_DIR/set"/*.mvd; do
    encode "$tool" "$demo" "$coded/$(basename "$demo").mvdz"
  done
  encode_secs=$(echo "$(date +%s.%N) - $start" | bc -l)

  start=$(date +%s.%N)
  for demo in "$WORK_DIR/set"/*.mvd; do
    decode "$tool" "$coded/$(basename "$demo").mvdz" "$decoded"
  done
  decode_secs=$(echo "$(date +%s.%N) - $start" | bc -l)

  # untimed: every file decodes to its demo, the mvdz files also with the C tool
  for demo in "$WORK_DIR/set"/*.mvd; do
    decode "$tool" "$coded/$(basename "$demo").mvdz" "$decoded"
    cmp -s "$demo" "$decoded" || differing=$((differing + 1))
    [ "$mvdz_bytes" -gt 0 ] && continue
    "$MVDZ_C" decompress "$coded/$(basename "$demo").mvdz" "$decoded"
    cmp -s "$demo" "$decoded" || differing=$((differing + 1))
  done
  [ "$differing" -eq 0 ] || echo "DIFFERS: $tool, $differing files"

  bytes=$(cat "$coded"/* | wc -c)
  [ "$mvdz_bytes" -gt 0 ] || mvdz_bytes=$bytes
  for demo in "$WORK_DIR/set"/*.mvd; do
    echo "$(basename "$demo" .mvd) $(stat -c %s "$demo") $(stat -c %s "$coded/$(basename "$demo").mvdz")"
  done > "$WORK_DIR/sizes-${tool%% *}"
  spread=$(awk '{print $3 / $2}' "$WORK_DIR/sizes-${tool%% *}" | sort -g | awk '{ratios[NR] = $1} END {printf "%.3f | %.3f | %.3f", ratios[1], ratios[int((NR + 1) / 2)], ratios[NR]}')
  printf '| %s | %.3f | %.2fx | %s | %.1f MB/s | %.1f MB/s |\n' "$tool" \
    "$(echo "$bytes / $raw" | bc -l)" "$(echo "$bytes / $mvdz_bytes" | bc -l)" "$spread" \
    "$(echo "$raw / 1000000 / $encode_secs" | bc -l)" "$(echo "$raw / 1000000 / $decode_secs" | bc -l)"
}

table() { # title demo rounds tool...
  local title=$1 demo=$WORK_DIR/$2.mvd rounds=$3
  shift 3
  echo
  echo "## $title ($(stat -c %s "$demo") bytes, load $(cut -d' ' -f1 /proc/loadavg))"
  echo
  echo "| format | ratio | vs mvdz | encode | decode | encode peak mem | decode peak mem |"
  echo "|---|---|---|---|---|---|---|"
  mvdz_bytes=0
  for tool in "$@"; do row "$tool" "$demo" "$rounds"; done
}

row() { # tool demo rounds
  local tool=$1 demo=$2 rounds=$3
  local coded=$WORK_DIR/coded.mvdz decoded=$WORK_DIR/decoded
  local encode_secs=() decode_secs=() encode_peak=0 decode_peak=0 start raw bytes
  for _ in $(seq "$rounds"); do
    start=$(date +%s.%N)
    encode "$tool" "$demo" "$coded"
    encode_secs+=("$(echo "$(date +%s.%N) - $start" | bc -l)")
    encode_peak=$(max "$encode_peak" "$(cat "$PEAK")")

    start=$(date +%s.%N)
    decode "$tool" "$coded" "$decoded"
    decode_secs+=("$(echo "$(date +%s.%N) - $start" | bc -l)")
    decode_peak=$(max "$decode_peak" "$(cat "$PEAK")")
  done
  cmp -s "$demo" "$decoded" || echo "DIFFERS: $tool $demo"

  raw=$(stat -c %s "$demo")
  bytes=$(stat -c %s "$coded")
  [ "$mvdz_bytes" -gt 0 ] || mvdz_bytes=$bytes
  printf '| %s | %.3f | %.2fx | %.1f MB/s | %.1f MB/s | %.1f MiB | %.1f MiB |\n' "$tool" \
    "$(echo "$bytes / $raw" | bc -l)" "$(echo "$bytes / $mvdz_bytes" | bc -l)" \
    "$(echo "$raw / 1000000 / $(median "${encode_secs[@]}")" | bc -l)" \
    "$(echo "$raw / 1000000 / $(median "${decode_secs[@]}")" | bc -l)" \
    "$(echo "$encode_peak / 1024" | bc -l)" "$(echo "$decode_peak / 1024" | bc -l)"
}

encode() { # tool input output
  local timed=(/usr/bin/time -o "$PEAK" -f %M)
  case $1 in
    mvdz\ *) "${timed[@]}" "$MVDZ" compress -f ${1#mvdz } "$2" "$3" ;;
    mvdz_c) "${timed[@]}" "$MVDZ_C" compress "$2" "$3" ;;
    *) "${timed[@]}" $1 -q -c "$2" > "$3" ;;
  esac
}

decode() { # tool input output
  local timed=(/usr/bin/time -o "$PEAK" -f %M)
  case $1 in
    mvdz\ *) "${timed[@]}" "$MVDZ" decompress -f ${1#mvdz } "$2" "$3" ;;
    mvdz_c) "${timed[@]}" "$MVDZ_C" decompress "$2" "$3" ;;
    *) "${timed[@]}" $1 -q -dc "$2" > "$3" ;;
  esac
}

max() { echo $(($1 > $2 ? $1 : $2)); }

median() { printf '%s\n' "$@" | sort -g | awk '{values[NR] = $1} END {print values[int((NR + 1) / 2)]}'; }

main
