---
title: Quickstart
description: Start Cadastrum locally with Docker Compose or the single binary CLI and query reconciled entities.
---

# Quickstart

Cadastrum ships as a single binary (`cadastrum`) backed by PostgreSQL 18. You
can evaluate the full stack — PostgreSQL 18, OpenLDAP, Cadastrum, Grafana with
pre-provisioned `catalog_v1.*` dashboards, and Vector CSV enrichment — with the
bundled Docker Compose stack, or run the CLI directly against your own
PostgreSQL 18 instance.

## Option 1: Docker Compose stack

Clone the repository and launch the local end-to-end stack:

```bash
git clone https://github.com/convexio/cadastrum.git
cd cadastrum
docker compose -f docker-compose.e2e.yaml --profile pipeline up -d --build
```

The compose stack exposes:

| Service | Local URL | Purpose |
| --- | --- | --- |
| Cadastrum API & Explorer | `http://127.0.0.1:18080` | REST API, `/mcp`, `/metrics`, and embedded read-only UI |
| Grafana | `http://127.0.0.1:13000` | Pre-provisioned `catalog_v1` PostgreSQL datasource and dashboards |
| Vector HTTP ingest | `http://127.0.0.1:18686` | Live CSV enrichment pipeline reading `/var/lib/cadastrum/enrichment/vector-hosts.csv` |
| PostgreSQL 18 | `127.0.0.1:15432` | Backing store (`cadastrum` internal schema + `catalog_v1` read-only views) |

Verify readiness and inspect the active snapshot:

```bash
curl -fsS http://127.0.0.1:18080/readyz
curl -fsS -H "Authorization: Bearer ${CADASTRUM_READER_TOKEN}" \
  http://127.0.0.1:18080/api/v1/snapshots/active
```

## Option 2: Run the CLI directly

### 1. Validate configuration offline

Cadastrum reads a single declarative TOML configuration file (see
`examples/cadastrum.toml`). All secrets use fail-closed `file://` or
`${ENV_VAR}` references.

```bash
cadastrum check-config -c examples/cadastrum.toml
```

To verify that all referenced secret files and environment variables resolve
before starting the service, pass `--resolve-secrets`:

```bash
cadastrum check-config -c /etc/cadastrum/cadastrum.toml --resolve-secrets
```

### 2. Apply PostgreSQL 18 migrations

```bash
export CADASTRUM_DATABASE_URL="postgres://cadastrum:secret@db.example.internal:5432/cadastrum"
cadastrum migrate -c /etc/cadastrum/cadastrum.toml
```

The migration creates the internal `cadastrum` schema and read-only
`catalog_v1` views that run with their owner's privileges. It grants
`cadastrum_reader` `USAGE` on `catalog_v1` and `SELECT` on its views,
with no direct access to `cadastrum.*`.

### 3. Run an offline reconciliation dry-run

Before writing anything to PostgreSQL, you can test identity merging, source
precedence, drift, and quality findings locally against JSON `Import` files:

```bash
cadastrum explain -c /etc/cadastrum/cadastrum.toml \
  cmdb_sql=cmdb-export.json \
  infoblox=ipam-export.json
```

Pass `-o json` on any non-daemon CLI command (`check-config`, `explain`,
`migrate`, `sync`, `push`, `export-enrichment`, `commands`) for structured JSON
output.

### 4. Start the server and cyclic scheduler

```bash
cadastrum serve -c /etc/cadastrum/cadastrum.toml
```

On startup, `cadastrum serve` applies pending migrations (disable with
`--migrate=false`), starts the cyclic source sync loop, serves the REST API,
`/metrics`, `/mcp`, and embedded read-only explorer on `[server].listen`.

### 5. Push a custom source import

For systems without a native pull connector, push a canonical `Import` JSON
payload via the CLI or `POST /api/v1/ingest/{source}`:

```bash
cadastrum push \
  --server http://127.0.0.1:8080 \
  --source custom_inventory \
  --file inventory.json \
  --token-file /run/secrets/cadastrum-ingester-token
```

## Querying the active catalog

### Via HTTP API

```bash
curl -fsS -H "Authorization: Bearer $(cat /run/secrets/cadastrum-reader-token)" \
  "http://127.0.0.1:8080/api/v1/entities?class=host&limit=20"
```

### Via PostgreSQL (`catalog_v1.*`)

```sql
SELECT id, name, class, owner_group, org_path, state
FROM catalog_v1.entities
WHERE class = 'host'
ORDER BY name
LIMIT 20;
```

## Next steps

- Configure pull and push sources in [Connectors & Ingestion](/connectors).
- Review identity keys and blast-radius guards in
  [Reconciliation, Provenance & Drift](/reconciliation).
- Configure telemetry pipeline outputs in [Enrichment Bundles](/enrichment).
