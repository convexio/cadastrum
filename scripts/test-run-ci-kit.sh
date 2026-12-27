#!/usr/bin/env bash
set -euo pipefail

cd "$(dirname "$0")/.."
tmp="$(mktemp -d)"
trap 'rm -rf "$tmp"' EXIT

# Isolate both checkout lookups so even developers with a sibling use curl.
unset CI_KIT_DIR
export CI_KIT_RAW_URL="file://$tmp/raw"
repo="$tmp/work/repo"
mkdir -p "$tmp/raw/scripts" "$repo/scripts" "$repo/charts/cadastrum/ci"
cp scripts/{run-ci-kit,chart-check,check-public-hygiene.sh} "$repo/scripts/"
cp Cargo.toml "$repo/"
touch "$repo/charts/cadastrum/"{Chart.yaml,ci/test-values.yaml}

expect_failure() {
  local error=$1 output
  shift
  if output=$("$@" 2>&1) || [[ $output != *"$error"* ]]; then
    echo "Expected '$error' from $*, got: $output" >&2
    exit 1
  fi
}

runner="$repo/scripts/run-ci-kit"
chart="$tmp/raw/scripts/chart-check"
hygiene="$tmp/raw/scripts/check-public-hygiene.sh"
touch "$chart" "$hygiene"
expect_failure 'no pinned SHA-256' "$runner" sh unknown
expect_failure 'size 0' "$runner" sh chart-check
expect_failure 'size 0' "$repo/scripts/chart-check"
expect_failure 'size 0' "$repo/scripts/check-public-hygiene.sh"
CI_KIT_DIR="$tmp/raw" expect_failure 'empty summary' "$repo/scripts/check-public-hygiene.sh"

# A successful shell payload must be rejected before it can run.
echo 'touch "$marker"' > "$chart"
cp "$chart" "$hygiene"
export marker="$tmp/executed"
expect_failure 'SHA-256 mismatch' "$repo/scripts/chart-check"
expect_failure 'SHA-256 mismatch' "$repo/scripts/check-public-hygiene.sh"
[[ ! -e $marker ]]

# Exact pinned ops/ci-kit scripts/chart-check bytes, stored with gzip -n.
gzip -dc scripts/fixtures/chart-check.gz > "$chart"
"$runner" sh chart-check --help | grep -F 'Unified Helm chart validation'
