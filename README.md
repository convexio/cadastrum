# Cadastrum

**Cadastrum** is an Apache-2.0 open-source **read-only operational entity and enrichment catalog** backed by PostgreSQL.

It continuously ingests infrastructure, directory, IPAM, orchestration, Kubernetes, and ITSM inventory from existing systems of record, reconciles multi-source observations into deterministic canonical entities and relationships, and publishes clean, versioned consumer views for observability, telemetry pipelines, and incident correlation.

> **Status:** Repository scaffolded (active implementation planned for H2 2027).

## Design Principles

- **Read-only operational catalog, not a writable CMDB:** Upstream systems of record (ITSM/CMDB, directories, IPAM, Kubernetes, Git, automation controllers) remain authoritative. Cadastrum reconciles, tracks provenance and desired-vs-actual drift, and surfaces data-quality ambiguities instead of replacing ITIL workflows.
- **Deterministic identity reconciliation:** Exact identity keys (`fqdn`, `serial`, `vm-uuid`, `ref`), explicit per-attribute source precedence, placeholder rejection, ambiguity quarantine, immutable numbered snapshots, and blast-radius guards (`min_entities`, `max_change`).
- **PostgreSQL-native:** Exposes versioned read-only SQL views (`catalog_v1.*`) directly on PostgreSQL so Grafana and BI tools query it natively without bespoke datasource plugins.
- **Pipeline-ready enrichment artifacts:** Compiles schema-validated, checksummed, TTL-bounded enrichment bundles (CSV, JSON, OCI) for telemetry pipelines (Vector, Logstash, OpenTelemetry Collector, Alloy).
- **First-class ecosystem interfaces:** Designed to feed fleet control planes (such as **Strataplane**), deterministic event-correlation engines (such as **Excubio**), and read-only grounded agent tooling (such as **Obsigio**), while remaining completely useful standalone.

## Planned Connectors & Consumer Surfaces

- **Cyclic pull connectors & push API:** SQL (`mssql`, `postgres`), LDAP / Active Directory, Infoblox WAPI, Kubernetes / OpenShift, Ansible Automation Platform (AAP), ServiceNow, UCMDB, NetBox, Foreman, and a generic HTTP/CLI push API for custom sources.
- **Consumers:**
  - Read-only `catalog_v1` PostgreSQL views for Grafana and SQL consumers
  - Versioned enrichment artifacts (CSV / JSON / OCI) for log and metric pipelines
  - Snapshot and topology APIs for fleet configuration and event correlation
  - Lightweight read-only explorer UI for entity lineage, source precedence, conflicts, and drift

## License

Licensed under the [Apache License, Version 2.0](LICENSE).
