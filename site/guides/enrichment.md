---
title: Enrichment Bundles
description: Compile deterministic CSV, role-aware JSON v1, and OCI enrichment artifacts for Vector, Logstash, OpenTelemetry Collector, and Grafana Alloy.
---

# Enrichment Bundles

Telemetry pipelines need fast, local, reliable metadata lookups without
querying upstream CMDBs or directories on every log line or metric sample.
Cadastrum compiles active snapshots into **deterministic, checksummed,
TTL-bounded enrichment bundles** ready for Vector, Logstash, OpenTelemetry
Collector, and Grafana Alloy.

## Bundle formats

### CSV (`format = "csv"`)

Generates a deterministic RFC 4180 CSV sorted by `entity_id` for Vector
`enrichment_tables` and Logstash `translate` filters. The default columns are
`entity_id`, `name`, `fqdn`, `ip`, `class`, `owner_group`, `org_path`, and `services`.
To include custom attributes, list their names in `columns` alongside the
standard columns you want to keep. Use plain names such as `environment` and
`network_view` without an `attr.` prefix.

### Role-aware JSON v1 (`format = "json_v1"`)

Generates a lookup map with keys such as `<ip>`, `<cluster>|<ip>`, and
`host|<fqdn>`. Each `json_v1` entry has a fixed shape with `entity_id`, `name`,
`class`, `owner_group`, `org_path`, `services`, and `attrs`.

The `__cadastrum_metadata__` header contains the following fields.

- `schema`, `bundle`, and snapshot `generation`
- `generated_at` and `expires_at` timestamps
- `entry_count` and `suppressed_ambiguous_ips`
- `sources` present in the snapshot

**Ambiguity suppression:** When multiple present entities share an overlapping
private IP address across clusters or VRFs, Cadastrum refuses to emit an unsafe
global `<ip>` fallback entry and keeps only unambiguous scoped keys
(`<cluster>|<ip>` and `host|<fqdn>`), preventing misattributed security logs or
alert routing.

## Configuration

Define one or more `[[enrichment]]` bundles in `cadastrum.toml`:

```toml
[[enrichment]]
name = "network-assets"
format = "json_v1"
ttl_seconds = 3600
required_sources = ["cmdb_sql", "infoblox"]
output_path = "/var/lib/cadastrum/enrichment/network-assets.json"

[[enrichment]]
name = "vector-hosts-csv"
format = "csv"
classes = ["host"]
ttl_seconds = 3600
output_path = "/var/lib/cadastrum/enrichment/vector-hosts.csv"
columns = ["entity_id", "name", "fqdn", "ip", "class", "owner_group", "org_path", "services"]
```

If any source listed in `required_sources` is absent from the active snapshot,
bundle compilation fails closed and retains the last valid artifact on disk.

## Delivery surfaces

1. **Atomic local filesystem swap:** When `output_path` is set, Cadastrum
   writes to a temporary file in the same directory and atomically renames it
   only when the SHA-256 digest changes, so sidecars and reload watchers never
   observe partial files.
2. **HTTP with `ETag` / `If-None-Match`:** Fetch bundles on demand from
   `GET /api/v1/enrichment/{name}` with a `reader` bearer token. Unchanged
   polls return `304 Not Modified`.
3. **CLI export:** Generate or inspect a bundle directly from the active
   snapshot:
   ```bash
   cadastrum export-enrichment \
     -c /etc/cadastrum/cadastrum.toml \
     --bundle vector-hosts-csv \
     --out /var/lib/cadastrum/enrichment/vector-hosts.csv
   ```
4. **OCI artifact packaging:** Deterministic tarballs built from compiled
   bundles can be distributed through internal OCI registries for air-gapped or
   fleet-wide delivery.

## Vector example

Mount the shared enrichment directory (or sync via `GET /api/v1/enrichment/vector-hosts-csv`)
into Vector and enrich incoming events in VRL:

```yaml
enrichment_tables:
  cadastrum_hosts:
    type: file
    file:
      path: /var/lib/cadastrum/enrichment/vector-hosts.csv
      encoding:
        type: csv
    schema:
      entity_id: string
      name: string
      fqdn: string
      ip: string
      class: string
      owner_group: string
      org_path: string
      services: string

transforms:
  enrich_host:
    type: remap
    inputs:
      - http_in
    source: |
      rec, err = get_enrichment_table_record("cadastrum_hosts", { "ip": string!(.ip) })
      if err == null {
        .cadastrum_name = rec.name
        .cadastrum_owner = rec.owner_group
        .cadastrum_class = rec.class
      } else {
        .cadastrum_miss = true
      }
```

For Logstash, OpenTelemetry Collector, or Grafana Alloy, point the file lookup
processor or HTTP fetcher at `/api/v1/enrichment/{name}` using conditional
`If-None-Match` requests and check `__cadastrum_metadata__.expires_at` to alert
if an artifact goes stale.
