---
title: Reconciliation, Provenance & Drift
description: Trace merged values to their sources, review ambiguous records, and set limits on import and snapshot changes.
---

# Reconciliation, Provenance & Drift

Use this guide to understand why records merged, trace a value to its source,
and set limits before new data reaches the active catalog.

## Identity reconciliation

By default, Cadastrum matches records across sources using these exact keys.
Records can also match through a shared third record.

- `fqdn` — normalized fully-qualified domain name
- `serial` — hardware or chassis serial number
- `vm-uuid` — hypervisor / cloud VM UUID
- `ref` — canonical cross-system reference identifier

### Non-merging lookup aliases

Values that legitimately repeat or collide across environments — such as `ip`
addresses (RFC 1918 overlaps across clusters or VRFs) and short `host` names —
are preserved as **non-merging lookup aliases**. They are queryable in the API,
`catalog_v1.entity_aliases`, and enrichment bundles, but they never trigger
identity merges.

### Placeholder rejection & ambiguity quarantine

- **Placeholder rejection:** Cadastrum discards placeholder aliases before
  matching and records them as `placeholder_ignored` quality findings. Defaults
  include `0`, `n/a`, `unknown`, `default string`, and the nil UUID
  (`00000000-0000-0000-0000-000000000000`). Setting `[model].placeholders`
  replaces the default list.
- **Same-source collisions:** If a group of matches contains two records from
  the same source, Cadastrum keeps every record in the group separate and
  flags each one as `ambiguous_key`.
- **Stable entity IDs:** Cadastrum uses the previous snapshot's source
  records to preserve entity IDs as additional sources report the entity.

## Set source precedence and trace a value

List sources from highest to lowest priority in `[model].precedence`.
Unlisted sources follow in name order.

```toml
[model]
precedence = ["cmdb_sql", "infoblox", "ldap_computers", "k8s_prod", "aap_prod", "strataplane"]

[model.guards]
min_entities = 100
max_change_pct = 0.35
```

Precedence selects values for fields such as `name`, `class`, `owner_group`,
`org_path`, and custom attributes. Use
[`[model.attributes]`](/reference/configuration#model) to set the source
order for an individual field.

An entity is `present` if any matched record reports it present. It is
`absent` when all matched records report it absent. This rule produces no
single winning source for `state`.

Find the winning source for an attribute in one of these places.

- `GET /api/v1/entities/{id}`
- The `provenance` column of `catalog_v1.entities`
- [**Attribute Provenance** in Explorer](/explorer#find-the-source-of-an-attribute)

To see which source records belong to each entity, query
`catalog_v1.entity_provenance`. It maps each `source` and `source_ref` pair
to an `entity_id`.

## Service hierarchy & inheritance

Services are merged by `itsm_ref` (or case-insensitive name), checked for
cycles (a parent hierarchy with a cycle is rejected), and inherit missing attributes such
as `owner_group` and `criticality` from ancestor services.

## Desired-vs-actual drift

When a source record includes both `desired_spec` and `actual_result`,
Cadastrum reports differences between those values.

- Exposed via `GET /api/v1/drifts`
- Exposed in PostgreSQL at `catalog_v1.entity_drift`
- Queryable by AI agents via the read-only `inspect_drift` MCP tool

## Data-quality findings

Use these findings to trace matching, normalization, or drift problems.

| Finding Kind | Meaning |
| --- | --- |
| `ambiguous_key` | Identity key collision within a source or a transitive match linking records from the same source |
| `duplicate_ip` | Multiple present entities share an IP address alias |
| `placeholder_ignored` | Placeholder serial, UUID, or hostname discarded during normalization |
| `unmapped_class` | Upstream `source_type` fell back to default class mapping |
| `orphan_edge` | Topology edge references an entity ID missing from the snapshot |
| `spec_result_drift` | Desired configuration diverges from observed state |

Inspect active quality findings via `GET /api/v1/quality` or
`catalog_v1.quality_issues`.

## Limit import and snapshot changes

Cadastrum checks entity counts at two stages.

1. **Before accepting an import**, the source's `guards` check the
   normalized count with its previous accepted import. On failure, Cadastrum
   records a rejected import and keeps the previous accepted one. For push
   requests this returns HTTP `422`. Find scheduled pull failures in the
   [import history](/api/list-imports).
2. **Before activating a snapshot**, `[model.guards]` checks the merged
   count with the active snapshot. On failure, Cadastrum records a rejected
   snapshot with the reason and keeps serving the previous active snapshot.
   The accepted imports remain available for the next reconciliation.

Both stages support `min_entities`, `max_entities`, and `max_change_pct`.
With `max_change_pct = 0.35`, a count increase or decrease of more than 35%
fails. Replacing records at the same count passes the percentage check. The
percentage check is skipped when the previous count is zero or unavailable.

When a snapshot passes, Cadastrum activates it, records entity changes,
and compiles enrichment bundles with a file or registry destination.

## Prune old history

Every activation adds a snapshot and `entity_change` rows. Enable scheduled
pruning so a long-running deployment keeps bounded storage:

```toml
[retention]
enabled = true
keep_snapshots = 30
snapshot_max_age = "90d"
change_log_max_age = "90d"
prune_interval = "1h"
```

`cadastrum serve` then prunes once at startup and again every
`prune_interval`. A run deletes `entity_change` rows older than
`change_log_max_age` and inactive snapshots older than `snapshot_max_age`.
It also releases the stored archive of younger superseded snapshots outside
`keep_snapshots`, which stay listed but can no longer be compared. The active
snapshot and the `keep_snapshots` most recent snapshots (at least two) are
never touched.

Preview a run before you enable the schedule or tighten a limit:

```console
$ cadastrum prune --config cadastrum.toml --dry-run
would prune: entity_changes=4 snapshots=3 snapshot_archives=1
```

Run `cadastrum prune` without `--dry-run`, or call
`POST /api/v1/admin/prune` with an admin bearer token, to prune on demand.
Both work with `enabled = false`.

Each statement removes a bounded batch (up to 5,000 entity changes or 100
snapshots) and commits on its own, so pruning never holds a long lock.
Batches skip rows that another run has claimed, so repeated runs and runs on
several replicas at once are safe.

Scheduled and API-triggered runs report to `GET /metrics`:

- `cadastrum_retention_pruned_total{kind}` counts removed rows by `kind`:
  `entity_change`, `snapshot` or `snapshot_archive`.
- `cadastrum_retention_last_run_timestamp_seconds{status}` holds the Unix
  time of the latest run with `status` `success` or `failure`.

## Preview a merge offline

Run `cadastrum explain` with saved imports before deploying new precedence
rules or connector queries.

```bash
cadastrum explain -c /etc/cadastrum/cadastrum.toml \
  cmdb_sql=samples/cmdb.json \
  infoblox=samples/ipam.json \
  -o json
```

In the JSON output, use `records` to see which source records joined an
entity, `rows.entities` to check resolved values and their winning sources,
and `rows.quality_issues` to see reported ambiguities. The command uses only
the supplied imports, so it has no prior snapshot IDs or counts for comparison.
It treats inputs as push imports for class mapping and skips the acceptance
and activation guards. With no configured precedence, it uses the order of
the command-line inputs.
