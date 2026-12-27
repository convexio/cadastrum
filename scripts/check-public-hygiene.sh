#!/usr/bin/env bash
set -euo pipefail

repo_root="$(cd "$(dirname "$0")/.." && pwd)"
cd "$repo_root"

if ! grep -qF 'license = "Apache-2.0"' Cargo.toml; then
  echo 'error: workspace Cargo.toml must declare license = "Apache-2.0"' >&2
  exit 1
fi

extra_pattern='(\.hf40\.de|ci-cache\.forgejo-ci|debeka|toposcope|dip-result-collector|DBK_V_)'
paths=(crates/ docs/ charts/ examples/ tests/ web/src/ site/guides/ site/src/ site/docusaurus.config.ts site/image/ .github/ README.md SECURITY.md)
# Match the heading, not references to Apache in the license appendix.
summary=$("$repo_root/scripts/run-ci-kit" bash check-public-hygiene.sh \
  --root "$repo_root" --license '^[[:space:]]*Apache License[[:space:]]*$' \
  --extra-pattern "$extra_pattern" -- "${paths[@]}")
if [[ -z $summary ]]; then
  echo "error: ci-kit public hygiene returned an empty summary" >&2
  exit 1
fi

# The mirror denylist also applies to untracked files, binary files and lines
# that ci-kit would otherwise exempt with a public-hygiene allow comment.
if grep -rqE "$extra_pattern" "${paths[@]}" 2>/dev/null; then
  echo "error: private internal or customer-specific reference detected in public-mirror paths" >&2
  exit 1
fi
echo "$summary"
