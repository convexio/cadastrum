---
title: Quickstart
description: Start Cadastrum locally with Docker Compose or the single binary CLI and query reconciled entities.
---

# Quickstart

Start Cadastrum locally and query your first catalog snapshot. Use Docker
Compose to try the sample stack, or run the CLI with your own PostgreSQL 18
instance.

## Run the sample stack with Docker Compose

Clone the repository and launch the sample stack. The reader token set here
is also used in the API request below.

```bash
git clone https://github.com/convexio/cadastrum.git
cd cadastrum
export CADASTRUM_READER_TOKEN=local-dev-reader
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

## Run the CLI with PostgreSQL

### Validate the configuration

Start with `examples/cadastrum.toml`. Use `file://` or `${ENV_VAR}`
references to keep secret values out of the configuration file.

```bash
cadastrum check-config -c examples/cadastrum.toml
```

To verify that all referenced secret files and environment variables resolve
before starting the service, pass `--resolve-secrets`:

```bash
cadastrum check-config -c /etc/cadastrum/cadastrum.toml --resolve-secrets
```

### Apply PostgreSQL migrations

```bash
export CADASTRUM_DATABASE_URL="postgres://cadastrum:secret@db.example.internal:5432/cadastrum"
cadastrum migrate -c /etc/cadastrum/cadastrum.toml
```

The migration creates the internal `cadastrum` schema and read-only
`catalog_v1` views that run with their owner's privileges. It grants
`cadastrum_reader` `USAGE` on `catalog_v1` and `SELECT` on its views,
with no direct access to `cadastrum.*`.

### Preview reconciliation offline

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

### Start the server

```bash
cadastrum serve -c /etc/cadastrum/cadastrum.toml
```

On startup, `cadastrum serve` applies pending migrations, begins polling
configured pull sources, and serves the REST API and `/metrics` on
`[server].listen`. Explorer and MCP are available when enabled.

### Push a custom source import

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
