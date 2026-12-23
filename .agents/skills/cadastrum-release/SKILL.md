---
name: cadastrum-release
description: Guide a human maintainer through the v0.1.0 release of Cadastrum, from final checks through publication, consumer verification and rollback.
---

# Release Cadastrum v0.1.0

Only a human maintainer may authorize and push the release tag. Stop if any
gate is open or the reviewed commit changes.

## Prepare the candidate

1. Confirm humans have resolved all three P1 findings. Check the exact outgoing
   history, metadata and approved refs (#6), a public multi-architecture build
   serving the real Explorer (#7), and HTTP, edge and server TLS probes and
   scraping in Kubernetes (#8). Keep public sync on hold until #6 is resolved.
2. Review dependency updates. Require fresh Rust, npm and container scans of
   the candidate with zero High or Critical CVEs. Resolve the chart signing
   policy before publishing either artifact.
3. Date the [changelog](../../../CHANGELOG.md) in the final review. Preserve
   the v1 interfaces and document any incompatibilities, including during 0.x.
   Check deployment values, secrets, network policy and migration order.
4. From a clean checkout of the candidate on `origin/main`, verify the
   [release contract](../../../.obsigio/catalog.toml) and require green CI.
   The preflight command comes from the shared `convexio-release` skill.

   ```sh
   git fetch origin --tags
   test "$(git rev-parse HEAD)" = "$(git rev-parse origin/main)"
   cargo metadata --locked --no-deps --format-version 1 |
     jq -e 'all(.packages[]; .version == "0.1.0")'
   grep -H -E '^(version:|appVersion:|  version:|  "version":)' \
     charts/cadastrum/Chart.yaml docs/openapi.yaml web/package.json site/package.json
   ~/.agents/skills/convexio-release/scripts/convexio-release-preflight 0.1.0 --strict --check-main-ci
   mise run check
   bash scripts/check-public-hygiene.sh
   ci-kit repo-lint --root .
   bash scripts/chart-check
   ```

   Stop on any failure. Every workspace member must inherit `0.1.0`.
   Confirm both chart fields, OpenAPI `info.version` and both Node manifests
   also read `0.1.0`. Require chart validation with all schemas available.

## Rehearse on PostgreSQL 18

Run `cadastrum migrate -c "$CONFIG"` against an empty database. Restore a backup
of each pre-tag installation into a separate database. Compare this query on
each restored copy with the fresh install before running the migration there.

```sql
SELECT success, encode(checksum, 'hex') FROM _sqlx_migrations WHERE version = 1;
```

Stop on drift and investigate the original migration. Never rewrite the SQLx
ledger to force a match. Freeze `0001_initial.sql` at publication and make all
subsequent changes in new forward-only migrations.

## Publish from the authorized SHA

Have CODEOWNERS review the final tree and explicitly authorize the exact
`origin/main` SHA, release notes, tag and both artifacts. Recheck the SHA and
confirm the tag is unused. The maintainer creates the annotated `v0.1.0` tag
on that SHA and pushes only that tag to origin.

Verify the public mirror has the same commit and tag. Its
[Release workflow](../../../.github/workflows/release.yml) independently
publishes the distroless OCI image and Helm OCI chart. Require both jobs to
succeed. Record both digests, verify the image signature with Cosign and
inspect its SBOM, provenance and amd64/arm64 manifests. Check the packaged
chart version and appVersion. Publish the reviewed notes.

## Verify and roll back

- Check [the docs](https://docs.cadastrum.dev/) against the CLI, API and chart.
  The [docs promotion](../../../.forgejo/workflows/promote.yaml) runs on main.
- Pin the image and chart by digest. Canary across replicas and activate a
  snapshot to check cache invalidation. Verify column names and types on all
  11 `catalog_v1` views. As `cadastrum_reader`, confirm schema USAGE and SELECT
  on every view, denied base-table reads and denied writes.
- Check HTTP responses against OpenAPI and test the read-only `/mcp` tools.
  Verify Strataplane hosts, targets and enrichment checksums, then Excubio
  snapshot rows and ETags, including a conditional request returning 304.
- On failure, pause rollout. Restore the previous compatible digests and
  configuration or stop a fresh install. Restore the verified backup if needed.
  Never move a published tag. Ship corrections as a new patch release.
