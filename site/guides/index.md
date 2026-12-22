---
id: index
slug: /
title: Overview
description: Read-only operational entity and enrichment catalog backed by PostgreSQL 18.
---

# Cadastrum Documentation

**Cadastrum** is an Apache-2.0 open-source **read-only operational entity and
enrichment catalog** backed by PostgreSQL 18.

It continuously ingests infrastructure, directory, IPAM, automation, Kubernetes,
and ITSM inventory from existing systems of record, reconciles multi-source
observations into deterministic canonical entities and service topologies, and
publishes versioned consumer surfaces for observability, telemetry pipelines,
fleet control planes, event correlation, and grounded AI agents.

```mermaid
flowchart LR
  subgraph Sources["Systems of Record"]
    S1["ITSM / CMDB (SQL, ServiceNow, UCMDB)"]
    S2["Directories & IPAM (LDAP, Infoblox, NetBox)"]
    S3["Orchestration (Kubernetes, AAP, Foreman, Strataplane)"]
    S4["Custom Push API"]
  end

  subgraph Core["Cadastrum (PostgreSQL 18)"]
    I["Source Imports (zstd NDJSON)"]
    M["Deterministic Reconciliation & Guards"]
    A["Immutable Active Snapshot"]
    I --> M --> A
  end

  subgraph Consumers["Read-Only Consumers"]
    C1["Grafana & BI (catalog_v1 SQL views)"]
    C2["Telemetry Pipelines (CSV / JSON v1 / OCI)"]
    C3["Strataplane & Excubio (HTTP Snapshot APIs)"]
    C4["Obsigio & Agents (Read-Only /mcp)"]
  end

  Sources --> I
  A --> Consumers
```

## Core capabilities

- **Read-only catalog, never a writable CMDB:** Authoritative upstream systems
  remain the source of record. Cadastrum reconciles observations, tracks
  attribute-level provenance and desired-vs-actual drift, and quarantines data
  quality issues instead of introducing a competing CMDB authoring UI.
- **Deterministic identity reconciliation:** Multi-source observations merge
  transitively via Union-Find on exact identity keys (`fqdn`, `serial`,
  `vm-uuid`, `ref`). Non-merging lookup aliases (`ip`, short `host`),
  placeholder rejection, intra-source collision quarantine, and blast-radius
  guards (`min_entities`, `max_entities`, `max_change_pct`) keep active
  snapshots predictable and safe.
- **PostgreSQL 18 native views (`catalog_v1.*`):** Stable `security_invoker`
  read-only SQL views granted to `cadastrum_reader` let Grafana, psql, and BI
  tools query entities, edges, services, provenance, drift, and quality issues
  directly with standard PostgreSQL drivers.
- **Deterministic enrichment bundles:** Compiles checksummed, TTL-bounded CSV
  and role-aware JSON v1 lookup artifacts with ambiguity suppression for
  Vector, Logstash, OpenTelemetry Collector, and Grafana Alloy — served over
  HTTP (`ETag` / `If-None-Match`), swapped atomically on disk, or published as
  OCI tarballs.
- **First-class ecosystem interfaces:** Exposes purpose-built snapshot and
  target views for **Strataplane**, topology and root-cause exports for
  **Excubio**, and a strictly read-only JSON-RPC 2.0 `/mcp` server for
  **Obsigio** and operational agents — alongside an embedded read-only web
  explorer.

## Where to start

- [Quickstart](/quickstart) — Run Cadastrum locally with Docker Compose or CLI
  and query your first reconciled snapshot.
- [Connectors & Ingestion](/connectors) — Configure cyclic pull connectors and
  authenticated push ingestion.
- [Reconciliation, Provenance & Drift](/reconciliation) — Understand identity
  keys, source precedence, ambiguity quarantine, drift detection, and
  blast-radius guards.
- [Enrichment Bundles](/enrichment) — Compile and deliver CSV, role-aware JSON
  v1, and OCI enrichment tables to telemetry pipelines.
- [Ecosystem Integrations](/integrations) — Connect Grafana (`catalog_v1.*`),
  Strataplane, Excubio, and Obsigio (`/mcp`).
- [Kubernetes & Helm Deployment](/kubernetes) — Deploy Cadastrum with the
  OpenShift-compatible Helm chart, PQC TLS, and Prometheus observability.

For design specifications and HTTP schemas, see the
[Architecture Reference](/reference/architecture),
[Roadmap](/reference/roadmap), and
[OpenAPI Reference](/api/cadastrum-api).
