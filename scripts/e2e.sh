#!/usr/bin/env bash
# Full end-to-end verification:
# PostgreSQL 18 + OpenLDAP + Cadastrum + Vector enrichment table + Grafana catalog_v1 datasource.
set -euo pipefail

repo_root="$(cd "$(dirname "$0")/.." && pwd)"
cd "$repo_root"

export CADASTRUM_READER_TOKEN="${CADASTRUM_READER_TOKEN:-$(openssl rand -hex 16)}"
export CADASTRUM_INGESTER_TOKEN="${CADASTRUM_INGESTER_TOKEN:-$(openssl rand -hex 16)}"
export CADASTRUM_ADMIN_TOKEN="${CADASTRUM_ADMIN_TOKEN:-$(openssl rand -hex 16)}"
export OPENLDAP_ADMIN_PASSWORD="${OPENLDAP_ADMIN_PASSWORD:-$(openssl rand -hex 12)}"
export GRAFANA_ADMIN_PASSWORD="${GRAFANA_ADMIN_PASSWORD:-$(openssl rand -hex 12)}"
export E2E_ENRICH_DIR="$(mktemp -d)"
chmod 0777 "$E2E_ENRICH_DIR"

cleanup() {
  docker compose --profile pipeline -f docker-compose.e2e.yaml down -v --remove-orphans >/dev/null 2>&1 || true
  rm -rf "$E2E_ENRICH_DIR"
}
trap cleanup EXIT

docker compose -f docker-compose.e2e.yaml up -d --build postgres openldap cadastrum grafana

echo "==> Waiting for Cadastrum /readyz"
for _ in $(seq 1 90); do
  if curl -fsS http://127.0.0.1:18080/readyz >/dev/null 2>&1; then
    break
  fi
  sleep 1
done
curl -fsS http://127.0.0.1:18080/readyz | grep -q '"ready"'

echo "==> Seeding OpenLDAP device entry and triggering live LDAP sync"
for _ in $(seq 1 45); do
  if docker compose -f docker-compose.e2e.yaml exec -T openldap ldapwhoami -x -H ldap://127.0.0.1:389 >/dev/null 2>&1; then
    break
  fi
  sleep 1
done
docker compose -f docker-compose.e2e.yaml exec -T openldap ldapadd -x -H ldap://127.0.0.1:389 \
  -D "cn=admin,dc=example,dc=internal" -w "$OPENLDAP_ADMIN_PASSWORD" <<'LDIF'
dn: ou=servers,dc=example,dc=internal
objectClass: organizationalUnit
ou: servers

dn: cn=ldap01,ou=servers,dc=example,dc=internal
objectClass: device
objectClass: ipHost
cn: ldap01
ipHostNumber: 10.20.0.99
description: LDAP managed host
LDIF

auth_ingester="Authorization: Bearer ${CADASTRUM_INGESTER_TOKEN}"
auth_reader="Authorization: Bearer ${CADASTRUM_READER_TOKEN}"
auth_admin="Authorization: Bearer ${CADASTRUM_ADMIN_TOKEN}"

curl -fsS -X POST "http://127.0.0.1:18080/api/v1/admin/sync?source=openldap" -H "$auth_admin" | grep -q '"accepted"'

echo "==> Ingesting CMDB + AAP fixture (snapshot #2)"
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
      "attrs": {"environment": "prod", "service_ports": "tcp:443"},
      "desired_spec": {"cpu": 4},
      "actual_result": {"cpu": 2}
    }],
    "aliases": [
      {"entity_id": "srv-1", "alias": "app01.example.internal", "kind": "fqdn"},
      {"entity_id": "srv-1", "alias": "10.20.0.10", "kind": "ip"}
    ]
  }' | grep -q '"activated"'

echo "==> Verifying entities, snapshot diff, drifts, targets, enrichment X-Cadastrum-Sha256 + ETag 304, Excubio zstd, UI, and MCP"
curl -fsS -H "$auth_reader" http://127.0.0.1:18080/api/v1/entities | grep -q 'ldap01'
curl -fsS -H "$auth_reader" http://127.0.0.1:18080/api/v1/entities | grep -q 'app01'
active_num=$(curl -fsS -H "$auth_reader" http://127.0.0.1:18080/api/v1/snapshots/active | python3 -c 'import json,sys; print(json.load(sys.stdin)["number"])')
prev_num=$((active_num - 1))
curl -fsS -H "$auth_reader" "http://127.0.0.1:18080/api/v1/snapshots/diff?from=${prev_num}&to=${active_num}" | grep -q 'cmdb/srv-1'
curl -fsS -H "$auth_reader" http://127.0.0.1:18080/api/v1/drifts | grep -q '"cpu"'
curl -fsS -H "$auth_reader" http://127.0.0.1:18080/api/v1/targets/prod-hosts | grep -q 'app01.example.internal'
curl -fsS -H "$auth_reader" http://127.0.0.1:18080/api/v1/enrichment/network-assets | grep -q 'destination|tcp|10.20.0.10|443'
hdrs=$(curl -fsSI -H "$auth_reader" http://127.0.0.1:18080/api/v1/enrichment/network-assets)
echo "$hdrs" | grep -qi '^x-cadastrum-sha256:'
etag=$(echo "$hdrs" | awk -F': ' 'tolower($1)=="etag"{gsub(/\r/,"",$2); print $2}')
status=$(curl -s -o /dev/null -w '%{http_code}' -H "$auth_reader" -H "If-None-Match: $etag" http://127.0.0.1:18080/api/v1/enrichment/network-assets)
[ "$status" = "304" ]
curl -fsS -H "$auth_reader" "http://127.0.0.1:18080/api/v1/snapshots/active/excubio?format=ndjson.zst" -o /tmp/cadastrum-e2e.ndjson.zst
[ -s /tmp/cadastrum-e2e.ndjson.zst ] && rm -f /tmp/cadastrum-e2e.ndjson.zst
curl -fsS http://127.0.0.1:18080/ | grep -q 'Cadastrum'
curl -fsS -X POST http://127.0.0.1:18080/mcp \
  -H "$auth_reader" \
  -H 'Content-Type: application/json' \
  -d '{"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"resolve_ip","arguments":{"ip":"10.20.0.10"}}}' | grep -q 'team-payments'

echo "==> Starting Vector with Cadastrum CSV enrichment_tables and verifying live event enrichment"
docker compose --profile pipeline -f docker-compose.e2e.yaml up -d vector
for _ in $(seq 1 30); do
  if curl -fsS -X POST http://127.0.0.1:18686 -H 'Content-Type: application/json' -d '{"ip":"10.20.0.10","msg":"hello"}' >/dev/null 2>&1; then
    break
  fi
  sleep 1
done
sleep 2
docker compose --profile pipeline -f docker-compose.e2e.yaml exec -T vector cat /tmp/vector-out/enriched.ndjson | grep -q '"cadastrum_owner":"team-payments"'

echo "==> Verifying Grafana health and catalog_v1 SQL views"
for _ in $(seq 1 45); do
  if curl -fsS http://127.0.0.1:13000/api/health >/dev/null 2>&1; then
    break
  fi
  sleep 1
done
curl -fsS http://127.0.0.1:13000/api/health | grep -q '"ok"'
docker compose -f docker-compose.e2e.yaml exec -T postgres psql -U postgres -d cadastrum -tAc "SELECT count(*) FROM catalog_v1.entities" | grep -qx '2'

echo "ok: Full Cadastrum E2E stack (Postgres 18 + OpenLDAP + Cadastrum + Vector + Grafana) verified"
