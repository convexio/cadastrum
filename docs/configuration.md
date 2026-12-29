# Configuration reference

Cadastrum reads one TOML file. Only `[database]` is required. Other tables
use their defaults when omitted. Each array of tables (`[[sources]]`,
`[[enrichment]]` and `[[target_views]]`) defaults to an empty list.
Use [check-config](cli.md#commands) to validate the file offline.

In the tables below, **required** applies within the enclosing table and
**unset** means there is no value. `u32` and `u64` are unsigned integers,
and `f64` is a floating-point number. Sets use TOML arrays. Maps use TOML
tables with string keys.

## Secret references

A secret is a string. Use `file:///run/secrets/database-url` to read a file
or `${DATABASE_URL}` to read an environment variable. The reference must
occupy the entire string. Cadastrum trims the reference and strips trailing
line breaks from file contents. Missing or empty values fail resolution.
Nonempty literal strings also resolve, so keep credentials outside the file.

```toml
[database]
url = "${DATABASE_URL}"

[auth]
reader_tokens = ["file:///run/secrets/reader-token"]
```

## `[server]`

| Key | Type | Default | Meaning |
| --- | --- | --- | --- |
| `listen` | string | `"0.0.0.0:8080"` | IP address and port for the listener. |
| `tls` | table | unset | Configure HTTPS with the table below. Omit for HTTP. |
| `enable_ui` | boolean | `true` | Serve Explorer, the embedded web UI. |
| `enable_mcp` | boolean | `true` | Serve the read-only `/mcp` endpoint. |
| `sync_poll_seconds` | u64 | `30` | Seconds between checks for due pull sources. The scheduler uses at least 5 seconds. With several replicas, each one also checks or claims scheduler leadership on this interval. |

### `[server.tls]`

| Key | Type | Default | Meaning |
| --- | --- | --- | --- |
| `cert_path` | string | required | Path to the PEM certificate chain. |
| `key_path` | string | required | Path to the PEM private key. |
| `client_ca_path` | string | unset | Path to a PEM CA bundle. Setting it requires client certificates. |
| `reload_interval_seconds` | u64 | `60` | Seconds between TLS file checks, with a minimum interval of 5 seconds. |

## `[database]`

| Key | Type | Default | Meaning |
| --- | --- | --- | --- |
| `url` | secret | required | PostgreSQL connection URL. |
| `max_connections` | u32 | `16` | Maximum connections in the database pool. |

## `[auth]`

| Key | Type | Default | Meaning |
| --- | --- | --- | --- |
| `reader_tokens` | array of secrets | `[]` | Read access for the API, Explorer and MCP. |
| `ingester_tokens` | array of secrets | `[]` | Push imports to `POST /api/v1/ingest/{source}`. |
| `admin_tokens` | array of secrets | `[]` | Read, ingest and run administrative operations. |
| `allow_anonymous_read` | boolean | `false` | Allow read requests without a token. |

## `[model]`

| Key | Type | Default | Meaning |
| --- | --- | --- | --- |
| `precedence` | array of strings | `[]` | Source names in descending priority. Unlisted sources follow in name order. |
| `merge` | set of strings | `["fqdn", "serial", "vm-uuid", "ref"]` | Exact identity kinds for cross-source merges. |
| `placeholders` | set of strings | See below | Values to exclude from identity matching and aliases. |
| `attributes` | map of string arrays | `{}` | Ordered source list for each field. |
| `classes` | map of string maps | `{}` | For each source, map source classes to canonical classes before built-in mappings. |
| `guards` | table | [Guard defaults](#guards) | Check the merged entity count before activating a snapshot. |

Setting `merge` or `placeholders` replaces the corresponding set. Matching
trims and lowercases incoming values. The default placeholders are
`""`, `"0"`, `"none"`, `"n/a"`, `"unknown"`, `"default string"`,
`"to be filled by o.e.m."`, `"system serial number"` and
`"00000000-0000-0000-0000-000000000000"`.

In `[model.attributes]`, use `name`, `class`, `type`, `subtype`, `group`
(owner group), `org_path` or `attr.<key>`. Quote dotted field names to keep
each one a single TOML key. For example, prefer the directory for ownership
and the inventory for the environment attribute.

```toml
[model.attributes]
group = ["directory", "inventory"]
"attr.env" = ["inventory"]

[model.classes.inventory]
server = "host"
```

## Guards

Use `[model.guards]` for snapshots and `[sources.guards]` for the preceding
`[[sources]]` entry. Each table has independent limits. **Omitting the entire
table sets the maximum to 500000 entities.** If you specify the table,
include `max_entities = 500000` explicitly to retain that cap.

| Key | Type | Default within a table | Meaning |
| --- | --- | --- | --- |
| `min_entities` | u64 | `0` | Reject counts below this minimum. Zero disables the lower bound. |
| `max_entities` | u64 | unset | Reject counts above this maximum. An unset maximum imposes no upper bound. |
| `max_change_pct` | f64 | unset | Maximum absolute change in count divided by the previous count, from `0.0` to `1.0` inclusive. |

For example, `max_change_pct = 0.25` rejects a count increase or decrease
greater than 25%. The comparison uses the previous accepted source import
or the active snapshot. It skips the fractional check if the previous count
is zero or unavailable.

## `[retention]`

Retention pruning removes expired snapshot history and `entity_change` rows.
Scheduled pruning is opt-in. `cadastrum prune` and
`POST /api/v1/admin/prune` apply the same limits on demand, whether or not
`enabled` is set.

| Key | Type | Default | Meaning |
| --- | --- | --- | --- |
| `enabled` | bool | `false` | Prune inside `cadastrum serve`: once at startup, then every `prune_interval`. |
| `keep_snapshots` | u32 | `30` | Most recent snapshots that are never deleted and keep their archive for snapshot diffs. Must be at least `1`. Values below `2` behave as `2`. |
| `snapshot_max_age` | duration | `"90d"` | Delete inactive snapshots activated longer ago than this, once they fall outside `keep_snapshots`. From `1h` to `3650d`. |
| `change_log_max_age` | duration | `"90d"` | Delete `entity_change` rows older than this. From `1h` to `3650d`. |
| `prune_interval` | duration | `"1h"` | Pause between scheduled runs. From `1m` to `30d`. |

Write a duration as a whole number and one unit: `s`, `m`, `h`, `d` or `w`,
for example `"36h"` or `"2w"`. Cadastrum rejects unknown keys in this
section, including the retired `change_log_days` and `snapshots_to_keep`.

Outside the `keep_snapshots` window, superseded, expired and rejected
snapshots older than `snapshot_max_age` are deleted. Younger superseded ones
keep their row but release their stored archive: they become `expired` and
can no longer be compared.

## `[[sources]]`

Declare one entry per source. Pull connectors accept `sql`, `ldap`,
`infoblox`, `aap`, `k8s`, `servicenow`, `ucmdb`, `netbox`, `foreman` and
`strataplane` as kinds. Use `push` for submitted imports.

| Key | Type | Default | Meaning |
| --- | --- | --- | --- |
| `name` | string | required | Unique, nonblank source name. |
| `kind` | string | required | One of the kinds above. |
| `enabled` | boolean | `true` | Include the source in pull syncs. This setting does not block push requests. |
| `schedule_seconds` | u64 | `900` | Positive pull interval in seconds. The scheduler uses at least 10 seconds. Ignored for `push`. |
| `guards` | table | [Guard defaults](#guards) | Check this source's entity count before accepting an import. |
| `allowed_hosts` | array of strings | `[]` | Allowed outbound hostnames. An empty list leaves hosts unrestricted by this setting. |
| `url` | secret | unset | Connector endpoint URL or database connection string. |
| `username` | string | unset | Connector login name. |
| `credential` | secret | unset | Connector password or bearer token. |
| `ca_cert_path` | string | unset | Path to a CA certificate for outbound TLS where supported. |
| `options` | map of JSON values | `{}` | Connector-specific settings under `[sources.options]`, such as queries or filters. |

## `[[enrichment]]`

Declare one entry per bundle. On snapshot activation, Cadastrum can publish
to a local file, an OCI registry or both. See the [CLI reference](cli.md)
for manual export and registry authentication.

| Key | Type | Default | Meaning |
| --- | --- | --- | --- |
| `name` | string | required | Unique bundle name. |
| `format` | string | required | `csv` or `json_v1`. |
| `classes` | array of strings | `[]` | Include present entities of these classes. Empty includes all classes. |
| `columns` | array of strings | `[]` | Ordered CSV columns. Empty selects the defaults below. JSON v1 ignores this list. |
| `ttl_seconds` | u64 | `1800` | Positive lifetime in seconds from snapshot activation. |
| `required_sources` | array of strings | `[]` | Configured sources that must have records in the snapshot for compilation to succeed. |
| `output_path` | string | unset | Destination for atomic file publication. |
| `oci_target` | string | unset | Registry destination such as `registry.example.org/catalog/hosts:v1`. The tag defaults to `latest`. |

Default CSV columns, in order, are `entity_id`, `name`, `fqdn`, `ip`,
`class`, `owner_group`, `org_path` and `services`. Other column names select
entity attributes.

## `[[target_views]]`

Each view selects present entities for `GET /api/v1/targets/{name}`. All
filters must match. The result skips entities without a usable address,
lowercases addresses and removes duplicate addresses.

| Key | Type | Default | Meaning |
| --- | --- | --- | --- |
| `name` | string | required | Unique view name used in the URL. |
| `classes` | array of strings | `[]` | Match any listed class. Empty allows all classes. |
| `where_attrs` | map of strings | `{}` | Require exact matches for every attribute in `[target_views.where_attrs]`. |
| `org_prefix` | array of strings | `[]` | Match the first components of the organization path in order. Empty allows all paths. |
| `address_kind` | string | `"fqdn"` | Use `fqdn` with IP fallback, `ip` for IP only or `name` for the entity name. |
