# AGENTS.md — Cadastrum

If `AGENTS.local.md` exists at the repository root, read it too.

Cadastrum is an independent, Apache-2.0 open-source Rust + PostgreSQL operational entity and enrichment catalog (multi-source ingestion, deterministic identity reconciliation, `catalog_v1` read-only SQL views, and versioned enrichment artifact publishing).

## Public Mirror Hygiene

This repository is intended to be mirrored publicly to GitHub under the Apache-2.0 license.

- Keep all code, tests, examples, SQL query templates, and documentation **100% generic and public-safe**.
- Never commit customer-specific names, internal hostnames, proprietary database view names, LDAP DNs, pricing figures, or credentials. Use generic synthetic examples (`example.internal`, `ou=users,dc=example,dc=org`, `env="prod"`, `service="billing"`).
- Keep all code clean-room and vendor-neutral.
- `bash scripts/check-public-hygiene.sh` and `mise run chart` use `ops/ci-kit`. Set `CI_KIT_DIR` to a local checkout to override the sibling checkout or pinned download.

## Architectural Guardrails

- **Read-only catalog only:** Do not add manual CI authoring forms, ITIL ticketing workflows, or active network/host discovery agents.
- **Deterministic reconciliation:** Identity merges must rely on exact keys (`fqdn`, `serial`, `vm-uuid`, `ref`), explicit source precedence, ambiguity quarantine, and blast-radius guards on immutable snapshots.
- **No time-series KPIs:** Operational counters and SLA time series belong in a TSDB, not in the entity catalog.

## Development & Landing Rules

- Work on a feature branch from `origin/main`, open a pull request, and comment `/merge` to enqueue via `forgejo-merge-queue` (`mq/main`). Direct pushes to `main` are blocked (`apply_to_admins = true`).
- Local hooks (`hk.pkl`) enforce `gitleaks` and `forgejo-workflow-lint` (switch to `hk/rust.pkl` once the Cargo workspace is introduced).
- Run `mise run check` before pushing.
- Once Rust crates are added, keep `[workspace.package] publish = false` and inherit `publish.workspace = true` in every member crate so `cargo-deny` stays green until crates.io publication is explicitly enabled.
