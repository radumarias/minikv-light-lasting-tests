#!/usr/bin/env bash
# Everything that has to be green. Each run adds a line to check-times.tsv: start, end, seconds, green or red.
set -euo pipefail
cd "$(dirname "$0")/.."
start=$(date +%s) result=red
trap 'end=$(date +%s); printf "%s\t%s\t%s\t%s\n" "$(date -u -d @$start +%FT%TZ)" "$(date -u -d @$end +%FT%TZ)" $((end - start)) "$result" >>check-times.tsv' EXIT

running=()
# Waits for everything that was started side by side.
all_green() {
  local bad=0
  for job in "${running[@]}"; do wait "$job" || bad=1; done
  running=()
  [[ $bad == 0 ]]
}

cargo clippy --workspace --all-targets -q -- -D warnings
cargo test --workspace -q --no-run
# Some of these look at the clock closely, so nothing else runs beside them.
cargo test --workspace -q --lib --bins --test program
# The tests with groups of real nodes mostly wait, so many of them run at once, and others beside them.
cargo test -q --test nodes -- --test-threads=12 &
running+=($!)
cargo test -q --test power --test repair --test group --test journal &
running+=($!)
all_green
if [[ -d fuzz ]]; then
  # Built once, then all targets side by side.
  cargo +nightly fuzz build
  for target in $(cargo +nightly fuzz list); do
    cargo +nightly fuzz run "$target" -- -max_total_time="${FUZZ_SECONDS:-20}" -verbosity=0 &
    running+=($!)
  done
  all_green
fi
result=green
