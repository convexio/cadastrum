# Changelog

## 0.1.0 (unreleased)

Cadastrum is a read-only operational entity and enrichment catalog backed by
PostgreSQL 18.

### Added

- Ten read-only connectors and custom imports feed immutable snapshots.
  Reconciliation uses exact identity keys and source precedence, quarantines
  ambiguous matches and checks change limits before activation.
- [The initial migration](crates/cadastrum-store/migrations/0001_initial.sql)
  exposes 11 owner-rights `catalog_v1` views. The `cadastrum_reader` NOLOGIN
  role can query them without access to the underlying tables.
- Operators can export checksummed CSV and JSON enrichment bundles and use
  `-o json` for machine-readable output from non-daemon CLI commands.
- Explorer shows provenance, drift, a topology graph and snapshot trends. The
  API supports snapshot comparison and conditional reads with ETags and
  HTTP 304. An [OpenAPI 3.1 specification](docs/openapi.yaml) describes the
  HTTP API. The optional MCP endpoint offers nine read-only tools.
- The Helm chart, Grafana dashboards and Docker Compose end-to-end stack cover
  deployment, monitoring and integration testing. Accessibility checks against
  WCAG 2.2 AA cover Explorer routes in light and dark themes.
- The [documentation site](https://docs.cadastrum.dev/) includes searchable guides,
  an Explorer walkthrough and an API reference. The updated [README](README.md)
  and [roadmap](docs/roadmap.md) accompany the new [CLI](docs/cli.md) and
  [configuration](docs/configuration.md) references.

### Performance

- Sync batches source updates and activates snapshot deltas in bulk. Reads come
  from an in-memory snapshot cache, and every replica refreshes its cache when
  a new snapshot activates.
- Exports stream results and snapshot comparisons compute deltas in linear time.

### Fixed

- Concurrent migrations can create the shared reader role without a race.
- The OpenAPI specification now describes bearer authentication, servers and
  operation responses.
