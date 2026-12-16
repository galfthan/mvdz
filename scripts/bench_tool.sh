#!/bin/bash
# Compress and decompress speed and peak memory of one tool, one process per demo, as
# BENCHMARKS.md measures them. Run nothing else meanwhile.
#
#   scripts/bench_tool.sh WORKDIR FILELIST TOOL [ARGS...]   (FILELIST: one .mvd path per line)
#
# TOOL is called as `TOOL compress ARGS INPUT OUTPUT` and `TOOL decompress ARGS INPUT
# OUTPUT`: the Rust CLI (`mvdz_rust/target/release/mvdz -j 4`) or the C
# `mvdz_c/mvdz_bench`. Every round compresses all demos, then decompresses and compares
# them. Prints, per direction: the median total wall time over REPS rounds (default 3),
# MB/s of raw demo (MB = 10^6 bytes) and the largest peak RSS of any process, MiB.
set -eu
export LC_ALL=C
W=$1
LIST=$2
shift 2
REPS=${REPS:-3}
mkdir -p "$W"
mapfile -t FILES < "$LIST"
raw=0
for f in "${FILES[@]}"; do raw=$((raw + $(stat -L -c %s "$f"))); done
median() { sort -g | awk '{a[NR]=$1} END {print (NR%2)?a[(NR+1)/2]:(a[NR/2]+a[NR/2+1])/2}'; }
echo "files ${#FILES[@]}  raw $raw bytes  reps $REPS  load $(cut -d' ' -f1-3 /proc/loadavg)"
for direction in compress decompress; do
  walls=(); peak=0
  for round in $(seq "$REPS"); do
    wall=0
    for f in "${FILES[@]}"; do
      n=$(basename "$f")
      if [ $direction = compress ]; then in=$f; out=$W/$n.mvdz; else in=$W/$n.mvdz; out=$W/$n; fi
      rm -f "$out"
      /usr/bin/time -o "$W/time" -f '%e %M' "$1" $direction "${@:2}" "$in" "$out" > /dev/null
      read -r seconds kib < "$W/time"
      wall=$(echo "$wall + $seconds" | bc)
      [ "$kib" -gt "$peak" ] && peak=$kib
      if [ $direction = decompress ]; then cmp -s "$f" "$out" || echo "DIFFERS: $f"; rm -f "$out"; fi
    done
    walls+=("$wall")
  done
  seconds=$(printf '%s\n' "${walls[@]}" | median)
  printf '%-10s %8.2f s  %6.1f MB/s  peak %6.1f MiB\n' $direction "$seconds" \
    "$(echo "$raw / 1000000 / $seconds" | bc -l)" "$(echo "$peak / 1024" | bc -l)"
done
rm -f "$W"/*.mvdz "$W/time"
