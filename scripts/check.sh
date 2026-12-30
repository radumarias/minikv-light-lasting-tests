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
# The tests with groups of real nodes mostly wait, so they run beside the others, and many at once.
cargo test --workspace -q --no-run
cargo test -q --test nodes -- --test-threads=12 &
running+=($!)
cargo test --workspace -q --lib --bins --test power --test program --test group --test journal &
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
