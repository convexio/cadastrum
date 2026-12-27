# Cadastrum Architecture

Cadastrum is a read-only multi-source operational entity and enrichment catalog backed by PostgreSQL 18.

## 1. Design Principles

1. **Read-only catalog, never a writable CMDB:** Upstream systems of record (ITSM/CMDB, directories, IPAM, automation controllers, Kubernetes, Git) remain authoritative. Cadastrum ingests, reconciles, tracks provenance and desired-vs-actual drift, and exposes data-quality findings.
2. **Deterministic reconciliation:** Multi-source observations merge transitively on exact identity keys (`fqdn`, `serial`, `vm-uuid`, `ref`). `ip` and short `host` remain non-merging lookup aliases. Placeholder strings are rejected. Intra-source collisions are quarantined as ambiguities instead of silently merged.
3. **Fail-closed blast-radius guards:** Source imports and merged snapshots enforce `min_entities`, `max_entities`, and `max_change_pct`. Truncated, unreachable, or anomalous runs and runs with a service hierarchy cycle reject the candidate and preserve the active snapshot.
4. **PostgreSQL 18 native:** The stable read-only views in `catalog_v1` run with their owner's privileges. The `cadastrum_reader` role has `USAGE` on `catalog_v1` and `SELECT` on its views, so Grafana and BI tools can query the catalog without direct access to `cadastrum.*`.
5. **Zero environment coupling:** All source schemas, SQL queries, directory DNs, attribute precedence rules, and enrichment projections are declarative TOML configuration.

## 2. Crate Layout

| Crate | Role |
| --- | --- |
| `cadastrum-core` | Pure configuration schema, canonical record types, class mappings, deterministic Union-Find identity reconciliation, service hierarchy inheritance, graph traversal, and blast-radius guard evaluation. Zero network or DB I/O. |
| `cadastrum-store` | PostgreSQL 18 schema & migrations (`cadastrum` + `catalog_v1`), zstd-compressed NDJSON import & snapshot archives, atomic delta activation, and on-demand `entity_change` pruning. A session-level PostgreSQL advisory lock on a dedicated connection elects the one replica that runs scheduled pull-source imports, and a standby takes over on its next scheduler tick when that connection ends. A transaction-scoped advisory lock serializes import writes and merges. |
| `cadastrum-sources` | Scheduled pull connector runtime (`sql` PG/MSSQL, `ldap`, `infoblox`, `aap`, `k8s`, `servicenow`, `ucmdb`, `netbox`, `foreman`, `strataplane`) with read-only transactions, egress host pinning, and pagination caps. |
| `cadastrum-enrich` | Deterministic enrichment bundle compiler (CSV, role-aware JSON v1 with ambiguity suppression, SHA-256 checksum, TTL expiry, source-health gates), atomic filesystem writer, HTTP `If-None-Match` serving, and OCI tarball builder/publisher. |
| `cadastrum-api` | `axum` HTTP/HTTPS server (`rustls` + `X25519MLKEM768` PQC TLS + live cert reload), OpenAPI 3.1 (`docs/openapi.yaml`), scoped bearer auth (`reader`/`ingester`/`admin`), embedded Svelte 5 read-only UI, Prometheus `/metrics`, read-only `/mcp`, and the background scheduler for pull syncs and opt-in `[retention]` pruning. |
| `cadastrum-web` | Embeds the built Svelte 5 explorer assets and serves them through an `axum` router with a single-page app fallback. |
| `cadastrum` | Single CLI + server binary (`serve`, `migrate`, `sync`, `prune`, `push`, `check-config`, `explain`, `export-enrichment`, `commands`, `completions`). |

## 3. Data Flow & Reconciliation

1. **Import (`cadastrum.source_import`):** Each source produces canonical `Import` records (`entities`, `aliases`, `edges`, `services`, `service_aliases`, `entity_services`, `maintenance`), normalized and serialized as zstd-compressed NDJSON with a SHA-256 `content_hash`. Unchanged imports skip re-storage and merge.
2. **Merge (`cadastrum_core::merge`):**
   - Ranks sources by `[model].precedence`.
   - Builds Union-Find identity components across sources using configured exact identity keys (`fqdn`, `serial`, `vm-uuid`, `ref`).
   - Splits any component that would combine two records from the same source and records both as `ambiguous_key` quality issues.
   - Preserves stable source-qualified `entity_id` values across merges/splits using the prior `(source, source_ref) -> entity_id` mapping.
   - Selects each attribute by per-attribute source precedence and records exact attribute-level provenance (`provenance` map).
   - Merges services by `itsm_ref` (or case-insensitive name), rejects cycles, and inherits ancestor attributes.
   - Computes desired-vs-actual drift (`desired_spec` vs `actual_result`) and quality findings (`ambiguous_key`, `duplicate_ip`, `placeholder_ignored`, `unmapped_class`, `orphan_edge`, `spec_result_drift`).
3. **Activation (`cadastrum.catalog_snapshot`):** Evaluates global `min_entities` / `max_change_pct` guards, then atomically updates active tables, inserts `entity_change` rows for state/attribute transitions, and activates the new numbered snapshot.

## 4. Consumer Interfaces

- **Grafana & SQL (`catalog_v1.*`):** `entities`, `entity_aliases`, `entity_edges`, `services`, `entity_services`, `entity_provenance`, `entity_drift`, `entity_changes`, `maintenance_windows`, `snapshot_health`, `quality_issues`.
- **Telemetry Enrichment:** `/api/v1/enrichment/{bundle}` (CSV or JSON v1 with `ETag`/`If-None-Match`), local atomic swap, or OCI artifact push for Vector, Logstash, Alloy, and OpenTelemetry Collector.
- **Fleet Control Planes (Strataplane):** `/api/v1/snapshots/active/hosts` and `/api/v1/targets/{name}` for host labels, expected hosts, and template target sets.
- **Event Correlation (Excubio):** `/api/v1/snapshots/active/excubio` streaming canonical entities, aliases, services, edges, and maintenance windows directly into deterministic correlation and topology root-cause ranking.
- **Agent Grounding (Obsigio):** Read-only `/mcp` JSON-RPC endpoint for verified entity/service ownership, dependency, and blast-radius queries.
