---
title: Connectors & Ingestion
description: Configure cyclic pull connectors, push API ingestion, secret references, and egress host pinning.
---

# Connectors & Ingestion

Cadastrum ingests operational inventory from authoritative upstream systems
through **cyclic pull connectors** (`[[sources]]`) and an authenticated **push
API** (`POST /api/v1/ingest/{source}`). Every source produces a canonical
`Import` document containing entities, aliases, edges, services, service
aliases, entity-service mappings, and maintenance windows.

## Supported source kinds

| `kind` | Upstream System | Transport & Notes |
| --- | --- | --- |
| `sql` | PostgreSQL or Microsoft SQL Server | Read-only SQL transactions with declarative `entities_query`, `services_query`, and `edges_query` plus `max_rows` caps |
| `ldap` | Active Directory, OpenLDAP, eDirectory | LDAPS/LDAP search with configurable `base_dn`, `filter`, and `owner_group_prefix` |
| `infoblox` | Infoblox WAPI | Paginated WAPI queries across `network_views` and `object_types` (`record:host`, `ipv4address`) |
| `aap` | Ansible Automation Platform / AWX | Ingests desired inventory (`spec`) and recent job results (`result`) for desired-vs-actual drift detection |
| `k8s` | Kubernetes / OpenShift | Cluster API nodes, namespaces, workloads, and labels with custom CA and ServiceAccount token support |
| `servicenow` | ServiceNow CMDB | Read-only Table API connector with pagination limits |
| `ucmdb` | OpenText UCMDB | Read-only topology and CI pull connector |
| `netbox` | NetBox | Read-only DCIM / IPAM REST pull connector |
| `foreman` | Foreman / Katello | Host, hostgroup, and lifecycle inventory pull connector |
| `strataplane` | Strataplane | Fleet host and agent inventory pull connector |
| `push` | Custom pipelines / CI / scripts | Accepted via `POST /api/v1/ingest/{source}` or `cadastrum push` |

## Security & safety controls

Every pull connector enforces strict operational guardrails by default:

- **Fail-closed secret references:** Credentials never belong inline in
  committed TOML. Use `file:///run/secrets/...` or `${ENV_VAR}`. Startup and
  `cadastrum check-config --resolve-secrets` fail closed if a secret is missing
  or empty.
- **Egress host pinning (`allowed_hosts`):** Each `[[sources]]` entry restricts
  outbound network connections to explicitly listed hostnames, preventing
  accidental redirects or SSRF to unintended internal targets.
- **Read-only execution:** SQL connectors execute inside read-only transactions
  and enforce `max_rows` limits; HTTP connectors cap pagination and response
  sizes.
- **Content-hash deduplication:** Every normalized `Import` is archived as
  zstd-compressed NDJSON with a SHA-256 `content_hash`. Unchanged imports skip
  redundant storage and reconciliation.

## Example connector configuration

```toml
[[sources]]
name = "cmdb_sql"
kind = "sql"
schedule_seconds = 900
allowed_hosts = ["cmdb-replica.example.internal"]
url = "file:///run/secrets/cmdb-postgres-dsn"

[sources.options]
driver = "postgres"
max_rows = 250000
entities_query = """
SELECT ci_id AS id, hostname AS name, ci_class AS source_type,
       fqdn, primary_ip AS ip, support_group AS owner_group,
       org_path, lifecycle_state AS state
FROM cmdb_v_hosts
"""
services_query = """
SELECT service_id AS id, service_name AS name, criticality,
       support_hours AS hours, support_group AS owner_group,
       parent_service_id AS parent_id
FROM cmdb_v_services
"""
edges_query = """
SELECT source_ci_id AS from_id, target_ci_id AS to_id, relation_kind AS kind
FROM cmdb_v_relations
"""

[[sources]]
name = "infoblox"
kind = "infoblox"
schedule_seconds = 600
allowed_hosts = ["ipam.example.internal"]
url = "https://ipam.example.internal"
username = "cadastrum-ro"
credential = "file:///run/secrets/infoblox-password"

[sources.options]
wapi_version = "v2.12"
network_views = ["default"]
object_types = ["record:host", "ipv4address"]

[[sources]]
name = "ldap_computers"
kind = "ldap"
schedule_seconds = 1800
allowed_hosts = ["ldaps.example.internal"]
url = "ldaps://ldaps.example.internal:636"
username = "cn=cadastrum-ro,ou=service-accounts,dc=example,dc=org"
credential = "file:///run/secrets/ldap-password"

[sources.options]
base_dn = "ou=servers,dc=example,dc=org"
filter = "(objectClass=computer)"
owner_group_prefix = "team-"

[[sources]]
name = "k8s_prod"
kind = "k8s"
schedule_seconds = 300
allowed_hosts = ["kubernetes.default.svc"]
url = "https://kubernetes.default.svc"
credential = "file:///var/run/secrets/kubernetes.io/serviceaccount/token"
ca_cert_path = "/var/run/secrets/kubernetes.io/serviceaccount/ca.crt"

[sources.options]
cluster_name = "prod-eu-1"
```

## Triggering and inspecting syncs

When running `cadastrum serve`, the built-in scheduler polls sources according
to `schedule_seconds` and `[server].sync_poll_seconds`. Operators can also
trigger a one-shot sync from the CLI or Admin API:

```bash
# CLI one-shot sync for a single source
cadastrum sync -c /etc/cadastrum/cadastrum.toml --source infoblox

# Admin API trigger (requires admin bearer token)
curl -fsS -X POST \
  -H "Authorization: Bearer $(cat /run/secrets/cadastrum-admin-token)" \
  "https://cadastrum.example.internal/api/v1/admin/sync?source=infoblox"
```

Use `GET /api/v1/imports` to inspect recent import runs and failures by source.
`catalog_v1.snapshot_health` returns one row for the active snapshot.
It counts accepted imports (`accepted_sources`) and reports the latest
accepted import's completion time (`latest_import_at`) across all sources.

## Push ingestion API

Systems that push inventory on commit or schedule authenticate with an
`ingester_tokens` bearer token and `POST` a canonical `Import` JSON document to
`/api/v1/ingest/{source}`:

```bash
cadastrum push \
  --server https://cadastrum.example.internal \
  --source netbox_export \
  --file export.json \
  --token-file /run/secrets/cadastrum-ingester-token
```

Pass `--file -` to stream JSON from standard input. Push ingestion validates
per-source guards, stores the compressed import archive, and runs
reconciliation automatically.
