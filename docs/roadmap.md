# Cadastrum Roadmap

Checked items are implemented in this repository. Version numbers identify milestones.

## Milestones

### `v0.1.0` — Core Engine, PostgreSQL 18 Store, API & CLI
- [x] Rust Edition 2024 workspace, `hk/rust.pkl`, `deny.toml`, CI workflow, and public-hygiene gate.
- [x] `cadastrum-core` provides TOML configuration, canonical records, a class taxonomy, graph traversal, and deterministic reconciliation compatible with Excubio’s inventory model. Property tests cover reconciliation.
- [x] `cadastrum-store`: PostgreSQL 18 migrations (`cadastrum` + `catalog_v1` owner-rights views + `cadastrum_reader`), zstd NDJSON import/snapshot archives, atomic delta activation, `entity_change` TTL pruning, and PG 18 integration tests.
- [x] `cadastrum-api` serves the HTTP API with scoped bearer tokens, push ingestion, OpenAPI 3.1, and Prometheus metrics. The distroless OCI image runs as a non-root user.
- [x] The CLI includes `serve`, `migrate`, `sync`, `prune`, `push`, `check-config`, `explain`, `export-enrichment`, `commands`, and `completions`.
- [x] Opt-in `[retention]` pruning deletes expired snapshot history and `entity_change` rows in bounded batches, on a schedule inside `cadastrum serve` or on demand with `cadastrum prune [--dry-run]`.
- [x] All non-daemon commands accept `-o json`. They return JSON results except for `completions`, which always writes a shell script.

### `v0.2.0` — Connectors & Enrichment Publisher
- [x] `cadastrum-sources` supports ten read-only pull connectors — `sql` (PostgreSQL and SQL Server), `ldap`, `infoblox`, `aap`, `k8s`, `servicenow`, `ucmdb`, `netbox`, `foreman`, and `strataplane`.
- [x] `cadastrum-enrich` compiles CSV and role-aware JSON v1 lookup bundles, checks required sources, and suppresses ambiguous IP lookups in JSON. Bundles include a checksum and expiry time. Delivery options include atomic file writes, conditional HTTP requests (`If-None-Match`), and OCI publishing.

### `v0.3.0` — Embedded Explorer, TLS & MCP
- [x] The embedded read-only Svelte 5 explorer in `web/` includes Overview, Entities, Services, Drift, Quality, Snapshots, and Changes. Playwright tests check layout and accessibility.
- [x] The **Flow** topology graph shows an entity’s connections using the multi-hop subgraph API (`GET /api/v1/entities/{id}/subgraph`).
- [x] **Snapshots** compares two snapshots and displays a trend chart of entity, drift, and quality issue counts.
- [x] TLS and mutual TLS support `X25519MLKEM768` and live certificate reloads. The optional `/mcp` endpoint exposes read-only tools.

### `v0.4.0` → `v1.0.0` — Deployment & Integrations
- [x] The Helm chart in `charts/cadastrum` configures non-root containers and includes chart tests. Grafana dashboards cover catalog health and `catalog_v1` inventory. Docker Compose runs the end-to-end suite.
- [x] Use Cadastrum inventory in Excubio for event correlation and problem reporting.
- [x] Connect Strataplane directly to the catalog and manage enrichment delivery.
- [x] Mirror the repository on GitHub under Apache-2.0.
- [x] Replicas elect one scheduler leader with a PostgreSQL advisory lock, so scheduled imports run on one replica at a time.
- [ ] Cut the signed `v0.1.0`+ release pipeline with Cosign multi-architecture OCI images and Helm charts.
