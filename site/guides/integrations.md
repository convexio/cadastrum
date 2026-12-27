---
title: Ecosystem Integrations
description: Integrate Cadastrum with Grafana (catalog_v1 SQL views), Strataplane, Excubio, and Obsigio (read-only MCP).
---

# Ecosystem Integrations

Connect tools to Cadastrum to query inventory, compare fleet membership,
trace dependencies, or enrich events.

## Grafana & SQL consumers (`catalog_v1.*`)

The read-only views in `catalog_v1` run with their owner's privileges.
The `cadastrum_reader` role has `USAGE` on the schema and `SELECT` on its
views, with no direct access to the internal tables in `cadastrum.*`.

Available views:

| View | Contents |
| --- | --- |
| `catalog_v1.entities` | Active canonical entities (`id`, `name`, `class`, `owner_group`, `org_path`, `state`, `attrs`). The `provenance` column identifies the winning source for each attribute. |
| `catalog_v1.entity_aliases` | Lookup aliases (`fqdn`, `ip`, `host`, `serial`, `vm-uuid`, `ref`) |
| `catalog_v1.entity_edges` | Directed topology relationships (`from_id`, `to_id`, `kind`, `source`) |
| `catalog_v1.services` | Reconciled business services with inherited criticality and ownership |
| `catalog_v1.entity_services` | Many-to-many entity-to-service membership |
| `catalog_v1.entity_provenance` | Source records linked to each entity (`source`, `source_ref`, `entity_id`, `desired_spec`, `actual_result`, `observed_at`) |
| `catalog_v1.entity_drift` | Active desired-vs-actual configuration drift findings |
| `catalog_v1.entity_changes` | Time-bounded entity creation, state, and attribute change log |
| `catalog_v1.maintenance_windows` | Active and scheduled maintenance windows |
| `catalog_v1.snapshot_health` | One row for the active snapshot (`active_snapshot_number`, `activated_at`, `counts`, `changes`, `report`) with global import statistics (`accepted_sources`, `latest_import_at`) |
| `catalog_v1.quality_issues` | Quarantined ambiguities, duplicate IPs, and normalization warnings |

Use `GET /api/v1/imports` to inspect import runs and failures for each source.

`cadastrum_reader` is a `NOLOGIN` group role. To connect Grafana, create a
login role and grant it membership in `cadastrum_reader`. Replace `...` with
the login password before running these statements.

```sql
CREATE ROLE dashboard_reader LOGIN PASSWORD '...';
GRANT cadastrum_reader TO dashboard_reader;
```

Configure Grafana's built-in PostgreSQL data source to connect to your
Cadastrum database as `dashboard_reader`. No custom Grafana plugin is
required. Bundled Grafana dashboards live in `dashboards/`.

## Strataplane (fleet control plane)

Cadastrum provides two read-only endpoints designed for fleet control planes
such as **Strataplane**:

- **`GET /api/v1/snapshots/active/hosts`:** Exports canonical active hosts,
  FQDNs, IPs, labels, `owner_group`, and `org_path` so Strataplane can
  reconcile expected managed hosts against enrolled fleet agents.
- **`GET /api/v1/targets/{name}`:** Filters present entities by `classes`,
  `where_attrs`, and `org_prefix` in the named `[[target_views]]` rule.
  Each target includes the address selected by `address_kind` without a port,
  along with `key`, `name`, `entity_id`, and all entity attributes in `attrs`.

Example target view in `cadastrum.toml`:

```toml
[[target_views]]
name = "linux-exporters"
classes = ["host"]
address_kind = "fqdn"

[target_views.where_attrs]
os = "Linux"
```

## Excubio (event correlation)

Use these endpoints to load inventory into Excubio and investigate impact.

- **`GET /api/v1/snapshots/active/excubio`:** Streams active canonical
  entities, aliases, services, entity-service mappings, topology edges, and
  maintenance windows directly into Excubio's inventory loader.
- Use `GET /api/v1/entities/{id}/blast-radius` to assess downstream impact
  and `POST /api/v1/topology/probable-causes` to rank upstream causes.

### Query a topology neighborhood

Use [`GET /api/v1/entities/{id}/subgraph`](/api/get-entity-subgraph) to
follow dependencies and dependents from a canonical entity ID. Set the
`depth` query parameter to the number of hops to follow in each direction.
It defaults to `2` and the server clamps it to the range 1 to 4. The alias
`max_depth` applies only when `depth` is absent.

The response includes up to 120 nodes, including the root, and the directed
edges between them. A negative `hop` identifies a dependent, zero marks the
root and a positive value identifies a dependency. If `truncated` is `true`,
query a neighboring entity to explore beyond the cap.

## Consume enrichment bundles

Use the [Vector example](/enrichment#vector-example) to load a CSV lookup.
Logstash, OpenTelemetry Collector, and Grafana Alloy have no dedicated
Cadastrum connectors. To use a bundle with any of them, configure a consumer
pipeline or sync job that can fetch and load the chosen file format.
For delivery and expiry metadata, see [Enrichment Bundles](/enrichment).

## Obsigio & AI agents (read-only `/mcp`)

Set `[server].enable_mcp = true` to let Obsigio or another MCP client look up
inventory and dependencies at `POST /mcp`. The endpoint accepts a reader or
admin bearer token by default. With `[auth].allow_anonymous_read = true`,
MCP read requests also work without a token.

### Available read-only MCP tools

| Tool | Purpose |
| --- | --- |
| `lookup_entity` | Search operational entities by name, ID, FQDN, IP, or class |
| `resolve_ip` | Resolve an IPv4/IPv6 address to matching canonical entities, ownership, and ambiguity status |
| `find_owner` | Return authoritative `owner_group`, winning source provenance, and `org_path` |
| `list_service_dependencies` | List member entities, child services, and topology edges supporting a service |
| `inspect_drift` | Inspect active desired-vs-actual configuration drift findings |
| `get_entity_detail` | Fetch full entity attributes, provenance, aliases, edges, services, and drift |
| `blast_radius` | Compute downstream impacted entities, services, and organizational paths |
| `probable_causes` | Rank upstream causal candidates covering a set of impacted entity IDs |
| `list_quality_issues` | Inspect quarantined ambiguities, duplicate IPs, unmapped classes, and drift issues |

Example JSON-RPC 2.0 call:

```bash
curl -fsS -X POST https://cadastrum.example.internal/mcp \
  -H "Authorization: Bearer $(cat /run/secrets/cadastrum-reader-token)" \
  -H "Content-Type: application/json" \
  -d '{
    "jsonrpc": "2.0",
    "id": 1,
    "method": "tools/call",
    "params": {
      "name": "find_owner",
      "arguments": { "query": "payments-db-01.example.internal" }
    }
  }'
```
