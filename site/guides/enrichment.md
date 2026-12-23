---
title: Enrichment Bundles
description: Export catalog lookups as CSV or JSON and deliver them by file, HTTP, or OCI registry.
---

# Enrichment Bundles

Export lookups from the active snapshot so your telemetry pipeline can add
catalog metadata to events. Use CSV for tabular lookups or JSON v1 for
lookups scoped by cluster, hostname, or role.

## Bundle formats

### CSV (`format = "csv"`)

Generates an RFC 4180 CSV sorted by `entity_id`. The default columns are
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

When multiple present entities share an IP address, Cadastrum omits the
global `<ip>` entry. Use a scoped key such as `<cluster>|<ip>` or
`host|<fqdn>` where available.

## Configure a bundle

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

Every source listed in `required_sources` must have records in the active
snapshot. If a source is missing, Cadastrum skips publication, leaves the
previous file or registry artifact in place, and returns HTTP `412` for
bundle downloads.

## Deliver bundles to consumers

- **Local file**. Set `output_path` to replace the file atomically when its
  contents change. Cadastrum writes a `.meta.json` sidecar alongside it.
- **HTTP**. Fetch `GET /api/v1/enrichment/{name}` with a reader bearer token.
  Send the last `ETag` in `If-None-Match` to receive `304 Not Modified` when
  the bundle is unchanged.
- **CLI**. Export a bundle from the active snapshot.
   ```bash
   cadastrum export-enrichment \
     -c /etc/cadastrum/cadastrum.toml \
     --bundle vector-hosts-csv \
     --out /var/lib/cadastrum/enrichment/vector-hosts.csv
   ```
- **OCI registry**. Set `oci_target` on a CSV or JSON bundle, for example
  `registry.example.org/catalog/hosts:v1`. On snapshot activation, Cadastrum
  pushes a manifest at that tag. Its compressed layer contains the lookup
  file and its metadata. Set `CADASTRUM_OCI_TOKEN` if the registry requires
  a bearer token. A failed push is logged and the snapshot stays active.

## Check bundle freshness

`ttl_seconds` sets the expiry timestamp in metadata. Consumers decide what
to do with expired data. A successful download or `304` alone does not
establish freshness.

- For JSON v1, check `__cadastrum_metadata__.expires_at` in the bundle.
- For CSV delivered through OCI, check `expires_at` in the artifact's
  `.meta.json` file. Local file exports also include that field. A local
  sidecar may keep its old expiry when the CSV bytes stay the same because
  unchanged files and their metadata are left in place.
- For CSV over HTTP, use the [active snapshot](/api/get-active-snapshot)'s
  `activated_at` and the configured `ttl_seconds` to monitor snapshot age.
  The CSV body contains only lookup rows.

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

For other pipelines, configure the consumer to fetch and load CSV or JSON v1.
See [Consume enrichment bundles](/integrations#consume-enrichment-bundles).
