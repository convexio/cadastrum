# Cadastrum

**Cadastrum** is an Apache-2.0 open-source, read-only operational entity and enrichment catalog backed by PostgreSQL 18.

[Documentation](https://docs.cadastrum.dev/) · [Architecture](docs/architecture.md) · [Roadmap](docs/roadmap.md)

The reconciliation engine combines inventory from ten read-only connectors and custom imports into versioned snapshots. Query the catalog through the `catalog_v1` SQL views, HTTP API, Explorer, or read-only `/mcp` endpoint. Use the CLI to run imports or export lookup bundles from the enrichment compiler.

The repository includes a Helm chart, Grafana dashboards, and a Docker Compose end-to-end test suite.

## Design Principles

- **Read-only operational catalog, not a writable CMDB:** Upstream systems of record (ITSM/CMDB, directories, IPAM, Kubernetes, Git, automation controllers) remain authoritative. Cadastrum reconciles, tracks provenance and desired-vs-actual drift, and surfaces data-quality ambiguities instead of replacing ITIL workflows.
- **Deterministic identity reconciliation:** Exact identity keys (`fqdn`, `serial`, `vm-uuid`, `ref`), explicit per-attribute source precedence, placeholder rejection, ambiguity quarantine, immutable numbered snapshots, and blast-radius guards (`min_entities`, `max_change_pct`).
- **PostgreSQL-native:** Exposes versioned read-only SQL views (`catalog_v1.*`) directly on PostgreSQL so Grafana and BI tools query it natively without bespoke datasource plugins.
- **Pipeline-ready enrichment artifacts:** Compiles schema-validated, checksummed, TTL-bounded enrichment bundles (CSV, JSON, OCI) for telemetry pipelines (Vector, Logstash, OpenTelemetry Collector, Alloy).

## Connectors & Consumer Interfaces

The ten read-only pull connectors cover SQL (`sql` for PostgreSQL and SQL Server), LDAP / Active Directory (`ldap`), Infoblox WAPI (`infoblox`), Ansible Automation Platform (`aap`), Kubernetes / OpenShift (`k8s`), ServiceNow (`servicenow`), UCMDB (`ucmdb`), NetBox (`netbox`), Foreman (`foreman`), and Strataplane (`strataplane`).

Custom sources can submit imports through the HTTP API or `cadastrum push`.

### Consumers

- Read-only `catalog_v1` PostgreSQL views for Grafana and SQL consumers
- Versioned enrichment artifacts (CSV / JSON / OCI) for log and metric pipelines
- Snapshot and topology APIs for fleet configuration and event correlation
- Explorer, a read-only web UI for entity lineage, source precedence, conflicts, and drift
- Read-only `/mcp` tools for entity and dependency queries

## License

Licensed under the [Apache License, Version 2.0](LICENSE).
