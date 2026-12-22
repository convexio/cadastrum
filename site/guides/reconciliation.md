---
title: Reconciliation, Provenance & Drift
description: How Cadastrum deterministically merges multi-source entities, tracks attribute provenance, quarantines ambiguities, and enforces blast-radius guards.
---

# Reconciliation, Provenance & Drift

Reconciliation in Cadastrum is **pure, deterministic, and fail-closed**. Given
the same source imports, reconciliation model, and prior ID map, Cadastrum
always produces the exact same canonical entities, provenance map, service
hierarchy, drift findings, and quality issues.

## Identity reconciliation

Multi-source entity records are merged transitively using Union-Find across
explicit **exact identity keys**:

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
- **Intra-source collision quarantine:** If a transitive identity component
  contains two distinct records from the *same* source, Cadastrum splits the
  component into individual records and flags each one as `ambiguous_key`.
- **Stable entity IDs:** Cadastrum retains the prior
  `(source, source_ref) -> entity_id` mapping so canonical entity identifiers
  stay stable across snapshots even as additional sources attach to an entity.

## Per-attribute source precedence & provenance

Configure source authority in `[model]`:

```toml
[model]
precedence = ["cmdb_sql", "infoblox", "ldap_computers", "k8s_prod", "aap_prod", "strataplane"]

[model.guards]
min_entities = 100
max_change_pct = 0.35
```

For each canonical attribute (`name`, `class`, `owner_group`, `org_path`,
`state`, and custom `attrs`), Cadastrum picks the highest-precedence non-empty
value and records the winning source in the entity's `provenance` map. Consumers
can inspect attribute lineage through:

- `GET /api/v1/entities/{id}`
- The `provenance` column of `catalog_v1.entities`
- The embedded read-only explorer UI

To see which source records belong to each entity, query
`catalog_v1.entity_provenance`. It maps each `source` and `source_ref` pair
to an `entity_id`.

## Service hierarchy & inheritance

Services are merged by `itsm_ref` (or case-insensitive name), checked for
cycles (cyclic parent graphs are rejected), and inherit missing attributes such
as `owner_group` and `criticality` from ancestor services.

## Desired-vs-actual drift

Sources that model both intended state (`desired_spec`, such as Ansible
Automation Platform inventory or Git manifests) and observed runtime state
(`actual_result`, such as job outcomes, Kubernetes status, or fleet check-ins)
automatically produce structured drift records:

- Exposed via `GET /api/v1/drifts`
- Exposed in PostgreSQL at `catalog_v1.entity_drift`
- Queryable by AI agents via the read-only `inspect_drift` MCP tool

## Data-quality findings

Reconciliation emits typed quality issues instead of silently dropping or
corrupting data:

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

## Blast-radius guards & immutable snapshots

Before activating a candidate snapshot, Cadastrum evaluates both per-source and
global blast-radius guards:

- `min_entities` / `max_entities` — rejects truncated or runaway imports.
- `max_change_pct` — limits the increase or decrease in **total entity count**
  relative to the previous snapshot (or the previous accepted import for a
  source). With `0.35`, a change of more than 35% fails this guard. Replacing
  every entity at the same count passes it. The guard skips the comparison
  when the previous count is zero or absent.

If any guard fails, the candidate snapshot is recorded as **rejected** with its
exact reason, while the previously active snapshot remains live for all SQL,
HTTP, enrichment, and MCP consumers.

When a snapshot passes all guards, Cadastrum atomically activates the new
numbered snapshot, records state and attribute transitions in `entity_change`,
and triggers enrichment bundle recompilation.

Call `POST /api/v1/admin/prune` with an admin bearer token to delete
`entity_change` rows older than `[retention].change_log_days`. The same call
expires superseded snapshots beyond `[retention].snapshots_to_keep`.
Cadastrum does not schedule pruning.

## Offline dry-run with `cadastrum explain`

Use `cadastrum explain` to preview merges, drifts, and quality issues before
deploying new precedence rules or connector queries:

```bash
cadastrum explain -c /etc/cadastrum/cadastrum.toml \
  cmdb_sql=samples/cmdb.json \
  infoblox=samples/ipam.json \
  -o json
```
