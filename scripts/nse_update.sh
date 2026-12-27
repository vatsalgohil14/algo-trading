#!/usr/bin/env bash
# Update the existing local QuestDB for a date interval. Never touches broker credentials.
# Usage: scripts/nse_update.sh 2026-12-24 2026-12-24
set -euo pipefail
cd "$(dirname "$0")/.."
start="${1:-2015-01-01}"
end="${2:-$(TZ=Asia/Kolkata date +%F)}"
scripts/questdb.sh status
scripts/questdb.sh init
cargo build --release --locked -p tools --bin nse-import --bin nse-data
# Missing archive reports must be visible even if other reports can be loaded.
status=0
target/release/nse-data download --start "$start" --end "$end" --extend --snapshot || status=$?
if [[ "$status" != 0 && "$status" != 3 ]]; then exit "$status"; fi
target/release/nse-data prepare
manifest="data/nse/manifest-$start-$end.csv"
target/release/nse-import --start "$start" --end "$end" > "$manifest.validated"
target/release/nse-import --start "$start" --end "$end" --write > "$manifest"
cmp "$manifest.validated" "$manifest"
target/release/nse-data audit "$manifest" --start "$start" --end "$end" --out "data/nse/coverage-$start-$end.csv"
if [[ "$status" != 0 ]]; then
    echo "Check data/nse/gaps-$start-$end-*.csv for missing reports or non-trading days." >&2
fi
exit "$status"
