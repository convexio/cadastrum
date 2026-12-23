# Changelog

## 0.1.0 (unreleased)

Cadastrum is a read-only operational entity and enrichment catalog backed by
PostgreSQL 18. The first release covers 24 non-merge commits grouped into
8 features, 2 performance improvements, 2 fixes, 5 documentation updates and
7 internal changes.

### Added

- Ten read-only connectors and custom imports feed immutable snapshots.
  Reconciliation uses exact identity keys and source precedence, quarantines
  ambiguous matches and checks change limits before activation.
- [The initial migration](crates/cadastrum-store/migrations/0001_initial.sql)
  exposes 11 owner-rights `catalog_v1` views. The `cadastrum_reader` NOLOGIN
  role can query them without access to the underlying tables.
- Operators can export checksummed CSV and JSON enrichment bundles and use
  `-o json` for machine-readable output from non-daemon CLI commands.
- The embedded Explorer shows provenance, drift, ELK topology subgraphs and
  snapshot trends. The API supports snapshot comparison and conditional reads
  with ETags and HTTP 304. An [OpenAPI 3.1 specification](docs/openapi.yaml)
  describes the HTTP API. The optional MCP endpoint offers nine read-only tools.
- The Helm chart, Grafana dashboards and Docker Compose end-to-end stack cover
  deployment, monitoring and integration testing. Playwright and Axe check
  Explorer routes against WCAG 2.2 AA in light and dark themes.
- The [Docusaurus site](https://docs.cadastrum.dev/) includes searchable guides,
  an Explorer walkthrough and an API reference. The updated [README](README.md)
  and [roadmap](docs/roadmap.md) accompany the new [CLI](docs/cli.md) and
  [configuration](docs/configuration.md) references.

### Performance

- Sync batches source updates and activates snapshot deltas in bulk. A lock-free
  snapshot cache serves reads. PostgreSQL `LISTEN/NOTIFY` invalidates in-memory
  search and detail caches across replicas.
- Exports stream results and snapshot comparisons compute deltas in linear time.

### Fixed

- Concurrent migrations can create the shared reader role without a race.
- The OpenAPI specification now describes bearer authentication, servers and
  operation responses.

### Before tagging

Follow the [release runbook](.agents/skills/cadastrum-release/SKILL.md).
Resolve P1 #6 (mirror history), #7 (public image build) and #8 (Helm TLS probes).
Require fresh Rust, npm and container scans with no High or Critical CVEs and
human CODEOWNERS review and authorization of the final tree.
