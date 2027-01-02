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
# Public GitHub Actions runners cannot reach the internal ops/ci-kit mirror;
# run a standalone hygiene check there while keeping strict ops/ci-kit
# verification everywhere else (Forgejo CI, local dev, and test-run-ci-kit.sh).
if [[ ${GITHUB_SERVER_URL:-} == "https://github.com" && -z ${CI_KIT_DIR:-} && -z ${CI_KIT_RAW_URL:-} ]]; then
  if [[ ! -f LICENSE ]] || ! grep -qE '^[[:space:]]*Apache License[[:space:]]*$' LICENSE; then
    echo "error: Apache-2.0 LICENSE missing" >&2
    exit 1
  fi
  bad='(\.forgejo-ci\.svc(\.cluster\.local)?|edirectory\.local|https?://(10\.|172\.(1[6-9]|2[0-9]|3[01])\.|192\.168\.|100\.(6[4-9]|[7-9][0-9]|1[01][0-9]|12[0-7])\.)[0-9])'
  if hits="$(grep -rnIE "$bad" "${paths[@]}" 2>/dev/null | grep -v 'public-hygiene: allow' || true)" && [[ -n $hits ]]; then
    printf '%s\n' "$hits" >&2
    echo "error: internal cluster or private network URL detected in public-mirror paths" >&2
    exit 1
  fi
  summary="ok: Cadastrum standalone public repository hygiene checks passed"
else
  # Match the heading, not references to Apache in the license appendix.
  summary=$("$repo_root/scripts/run-ci-kit" bash check-public-hygiene.sh \
    --root "$repo_root" --license '^[[:space:]]*Apache License[[:space:]]*$' \
    --extra-pattern "$extra_pattern" -- "${paths[@]}")
  if [[ -z $summary ]]; then
    echo "error: ci-kit public hygiene returned an empty summary" >&2
    exit 1
  fi
fi

# The mirror denylist also applies to untracked files, binary files and lines
# that ci-kit would otherwise exempt with a public-hygiene allow comment.
if grep -rqE "$extra_pattern" "${paths[@]}" 2>/dev/null; then
  echo "error: private internal or customer-specific reference detected in public-mirror paths" >&2
  exit 1
fi
echo "$summary"
