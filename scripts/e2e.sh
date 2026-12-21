#!/usr/bin/env bash
# End-to-end verification against PostgreSQL 18 + Cadastrum container via Docker Compose.
set -euo pipefail

repo_root="$(cd "$(dirname "$0")/.." && pwd)"
cd "$repo_root"

export CADASTRUM_READER_TOKEN="${CADASTRUM_READER_TOKEN:-$(openssl rand -hex 16)}"
export CADASTRUM_INGESTER_TOKEN="${CADASTRUM_INGESTER_TOKEN:-$(openssl rand -hex 16)}"
export CADASTRUM_ADMIN_TOKEN="${CADASTRUM_ADMIN_TOKEN:-$(openssl rand -hex 16)}"

cleanup() {
  docker compose -f docker-compose.e2e.yaml down -v --remove-orphans >/dev/null 2>&1 || true
}
trap cleanup EXIT

docker compose -f docker-compose.e2e.yaml up -d --build

echo "==> Waiting for Cadastrum /readyz"
for _ in $(seq 1 60); do
  if curl -fsS http://127.0.0.1:18080/readyz >/dev/null 2>&1; then
    break
  fi
  sleep 1
done
curl -fsS http://127.0.0.1:18080/readyz | grep -q '"ready"'

auth_ingester="Authorization: Bearer ${CADASTRUM_INGESTER_TOKEN}"
auth_reader="Authorization: Bearer ${CADASTRUM_READER_TOKEN}"

echo "==> Ingesting CMDB + AAP fixtures"
curl -fsS -X POST http://127.0.0.1:18080/api/v1/ingest/cmdb \
  -H "$auth_ingester" \
  -H 'Content-Type: application/json' \
  -d '{
    "entities": [{
      "id": "srv-1",
      "name": "app01",
      "class": "host",
      "grp": "team-payments",
      "org_path": ["prod", "payments"],
      "attrs": {"environment": "prod"},
      "desired_spec": {"cpu": 4},
      "actual_result": {"cpu": 2}
    }],
    "aliases": [
      {"entity_id": "srv-1", "alias": "app01.example.internal", "kind": "fqdn"},
      {"entity_id": "srv-1", "alias": "10.20.0.10", "kind": "ip"}
    ]
  }' | grep -q '"Activated"'

echo "==> Verifying entities, drifts, targets, enrichment ETag, UI, and MCP"
curl -fsS -H "$auth_reader" http://127.0.0.1:18080/api/v1/entities | grep -q 'app01'
curl -fsS -H "$auth_reader" http://127.0.0.1:18080/api/v1/drifts | grep -q '"cpu"'
curl -fsS -H "$auth_reader" http://127.0.0.1:18080/api/v1/targets/prod-hosts | grep -q 'app01.example.internal:9100'
etag=$(curl -fsSI -H "$auth_reader" http://127.0.0.1:18080/api/v1/enrichment/network-assets | awk -F': ' 'tolower($1)=="etag"{gsub(/\r/,"",$2); print $2}')
status=$(curl -s -o /dev/null -w '%{http_code}' -H "$auth_reader" -H "If-None-Match: $etag" http://127.0.0.1:18080/api/v1/enrichment/network-assets)
[ "$status" = "304" ]
curl -fsS http://127.0.0.1:18080/ | grep -q 'Cadastrum'
curl -fsS -X POST http://127.0.0.1:18080/mcp \
  -H "$auth_reader" \
  -H 'Content-Type: application/json' \
  -d '{"jsonrpc":"2.0","id":1,"method":"tools/list"}' | grep -q 'lookup_entity'

echo "ok: Cadastrum E2E stack verified"
