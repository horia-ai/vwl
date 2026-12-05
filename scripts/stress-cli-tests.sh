#!/bin/sh
# Runs 4 parallel copies of the vwl-cli integration suite per round to expose
# timing/ordering dependence under CPU load. Exits non-zero if any copy fails.
set -u
rounds=${1:-1}
copies=4
tmp=$(mktemp -d "${TMPDIR:-/tmp}/vwl-stress.XXXXXX")
trap 'rm -rf "$tmp"' EXIT INT TERM

cargo test -p vwl-cli --test cli_tests --no-run -q || exit 1

status=0
round=1
while [ "$round" -le "$rounds" ]; do
  i=1
  pids=""
  while [ "$i" -le "$copies" ]; do
    cargo test -p vwl-cli --test cli_tests -q >"$tmp/r${round}c${i}.log" 2>&1 &
    pids="$pids $!"
    i=$((i + 1))
  done
  i=1
  for pid in $pids; do
    if ! wait "$pid"; then
      status=1
      echo "round $round copy $i FAILED"
      grep -E '^test .* FAILED|^---- .* stdout ----|panicked at|^Error:' "$tmp/r${round}c${i}.log" | sort -u
    fi
    i=$((i + 1))
  done
  round=$((round + 1))
done
[ "$status" -eq 0 ] && echo "stress: all $((rounds * copies)) runs passed"
exit "$status"
