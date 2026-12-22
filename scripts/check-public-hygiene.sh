#!/usr/bin/env bash
# Public repository & mirror hygiene check for Cadastrum.
# Ensures Apache-2.0 licensing and zero private infrastructure or customer leakage.
set -euo pipefail

repo_root="$(cd "$(dirname "$0")/.." && pwd)"
cd "$repo_root"

if [ ! -f LICENSE ] || ! grep -q "Apache License" LICENSE; then
  echo "error: Apache-2.0 LICENSE file missing or modified" >&2
  exit 1
fi

if grep -rnE '(\.hf40\.de|ci-cache\.forgejo-ci|debeka|toposcope|dip-result-collector|DBK_V_)' \
  crates/ docs/ charts/ examples/ tests/ web/src/ site/guides/ site/src/ site/docusaurus.config.ts site/image/ .github/ README.md SECURITY.md 2>/dev/null; then
  echo "error: private internal or customer-specific reference detected in public-mirror paths" >&2
  exit 1
fi

if ! grep -q 'license = "Apache-2.0"' Cargo.toml; then
  echo "error: workspace Cargo.toml must declare license = \"Apache-2.0\"" >&2
  exit 1
fi

echo "ok: Cadastrum public repository hygiene checks passed"
