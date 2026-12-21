# Cadastrum Roadmap

## Milestones

### `v0.1.0` — Core Engine, PostgreSQL 18 Store, API & CLI
- [x] Rust Edition 2024 workspace, `hk/rust.pkl`, `deny.toml`, CI workflow, and public-hygiene gate.
- [ ] `cadastrum-core`: TOML config schema, canonical record model, deterministic reconciliation engine (1:1 compatible with Excubio `ex-inventory`), class taxonomy, graph traversal, and property tests.
- [ ] `cadastrum-store`: PostgreSQL 18 migrations (`cadastrum` + `catalog_v1` `security_invoker` views + `cadastrum_reader`), zstd NDJSON import/snapshot archives, atomic delta activation, `entity_change` TTL pruning, and PG 18 integration tests.
- [ ] `cadastrum-api` & `cadastrum` CLI: `axum` server, scoped bearer auth, push ingestion, OpenAPI 3.1 (`docs/openapi.yaml` parity), Prometheus metrics, CLI (`serve`, `migrate`, `sync`, `push`, `check-config`, `explain`, `export-enrichment`), and non-root distroless OCI build.

### `v0.2.0` — Enterprise Connectors & Enrichment Publisher
- [ ] `cadastrum-sources`: `sql` (PostgreSQL & MSSQL), `ldap` (AD / eDirectory / OpenLDAP), `infoblox` (WAPI), `aap` (desired `spec` vs `result`), `k8s`, `servicenow`, `ucmdb`, `netbox`, `foreman`, `strataplane`.
- [ ] `cadastrum-enrich`: CSV & JSON v1 role-aware lookup bundles with ambiguity suppression, checksum/TTL/health gates, atomic file/HTTP `If-None-Match` serving, and OCI tarball export/push.

### `v0.3.0` — Embedded Read-Only Svelte 5 Explorer, PQC TLS & Read-Only MCP
- [ ] `web/`: Embedded Svelte 5 + `@convexio/ui` explorer (Overview, Entities + Provenance/Topology inspector, Services, Drift, Quality & Ambiguities, Changes) backed by generated `openapi-fetch` client and WCAG 2.2 AA contrast + Playwright invariant gates.
- [ ] PQC `X25519MLKEM768` TLS/mTLS + live certificate hot-reload + read-only `/mcp` endpoint.

### `v0.4.0` → `v1.0.0` — Helm Chart, Grafana Dashboards, E2E & Ecosystem Integrations
- [ ] `charts/cadastrum` (OpenShift-compatible non-root SecurityContext, `helm-unittest`, `kubeconform -strict`), bundled Grafana overview + `catalog_v1` inventory dashboards, Docker Compose E2E suite.
- [ ] Native `cadastrum-core` + `catalog` `InventorySource` + `reporting_v1.problems` integration in Excubio.
- [ ] Native `catalog` connection + managed enrichment delivery in Strataplane.
- [ ] Public GitHub mirror and Cosign-signed multi-arch OCI/Helm release pipeline.
