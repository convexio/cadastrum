-- Cadastrum PostgreSQL 18 schema (zero extensions required).
-- Internal mutable state lives in schema `cadastrum`.
-- Versioned read-only views for Grafana and SQL consumers live in `catalog_v1`.

CREATE SCHEMA IF NOT EXISTS cadastrum;
CREATE SCHEMA IF NOT EXISTS catalog_v1;

DO $$
BEGIN
    IF NOT EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'cadastrum_reader') THEN
        CREATE ROLE cadastrum_reader NOLOGIN;
    END IF;
END
$$;

CREATE TYPE cadastrum.import_state AS ENUM (
    'importing',
    'accepted',
    'unchanged',
    'rejected',
    'superseded'
);

CREATE TYPE cadastrum.snapshot_state AS ENUM (
    'importing',
    'active',
    'superseded',
    'expired',
    'rejected'
);

-- One row per source sync / push attempt. Normalized records are stored as a
-- zstd-compressed canonical NDJSON blob on accepted imports only.
CREATE TABLE cadastrum.source_import (
    id           uuid PRIMARY KEY,
    source       text NOT NULL,
    source_kind  text NOT NULL,
    state        cadastrum.import_state NOT NULL DEFAULT 'importing',
    counts       jsonb NOT NULL DEFAULT '{}'::jsonb,
    report       jsonb,
    content_hash bytea,
    content      bytea,
    started_at   timestamptz NOT NULL DEFAULT now(),
    finished_at  timestamptz,
    CHECK ((state = 'accepted') = (content IS NOT NULL))
);

CREATE UNIQUE INDEX source_import_one_running
    ON cadastrum.source_import (source)
    WHERE state = 'importing';

CREATE UNIQUE INDEX source_import_last_good
    ON cadastrum.source_import (source)
    WHERE state = 'accepted';

CREATE INDEX source_import_started_idx
    ON cadastrum.source_import (started_at DESC, id);

CREATE SEQUENCE cadastrum.catalog_snapshot_number;

CREATE TABLE cadastrum.catalog_snapshot (
    id           uuid PRIMARY KEY,
    number       bigint UNIQUE,
    state        cadastrum.snapshot_state NOT NULL DEFAULT 'importing',
    imports      uuid[] NOT NULL DEFAULT ARRAY[]::uuid[],
    counts       jsonb NOT NULL DEFAULT '{}'::jsonb,
    changes      jsonb NOT NULL DEFAULT '{}'::jsonb,
    report       jsonb,
    content      bytea,
    started_at   timestamptz NOT NULL DEFAULT now(),
    finished_at  timestamptz,
    activated_at timestamptz,
    CHECK ((state IN ('importing', 'rejected')) = (number IS NULL))
);

CREATE UNIQUE INDEX catalog_snapshot_one_active
    ON cadastrum.catalog_snapshot ((true))
    WHERE state = 'active';

CREATE UNIQUE INDEX catalog_snapshot_one_importing
    ON cadastrum.catalog_snapshot ((true))
    WHERE state = 'importing';

-- Active reconciled entity table.
CREATE TABLE cadastrum.entity (
    id                 text PRIMARY KEY,
    name               text NOT NULL,
    class              text NOT NULL,
    source_type        text,
    subtype            text,
    state              text NOT NULL DEFAULT 'present' CHECK (state IN ('present', 'absent')),
    owner_group        text,
    owner_group_source text,
    org_path           text[] NOT NULL DEFAULT ARRAY[]::text[],
    attrs              jsonb NOT NULL DEFAULT '{}'::jsonb,
    provenance         jsonb NOT NULL DEFAULT '{}'::jsonb,
    updated_at         timestamptz NOT NULL DEFAULT now()
);

CREATE INDEX entity_class_idx ON cadastrum.entity (class);
CREATE INDEX entity_state_idx ON cadastrum.entity (state);
CREATE INDEX entity_owner_group_idx ON cadastrum.entity (owner_group);
CREATE INDEX entity_org_path_gin ON cadastrum.entity USING gin (org_path);
CREATE INDEX entity_attrs_gin ON cadastrum.entity USING gin (attrs);

-- Per-source provenance records merged into each canonical entity.
CREATE TABLE cadastrum.entity_record (
    source        text NOT NULL,
    source_ref    text NOT NULL,
    entity_id     text NOT NULL REFERENCES cadastrum.entity(id) ON DELETE CASCADE,
    desired_spec  jsonb,
    actual_result jsonb,
    observed_at   text,
    PRIMARY KEY (source, source_ref)
);

CREATE INDEX entity_record_entity_idx ON cadastrum.entity_record (entity_id);

-- Lower-cased identity and lookup aliases.
CREATE TABLE cadastrum.entity_alias (
    alias     text NOT NULL,
    entity_id text NOT NULL REFERENCES cadastrum.entity(id) ON DELETE CASCADE,
    kind      text NOT NULL CHECK (kind IN ('fqdn', 'host', 'ip', 'serial', 'vm-uuid', 'ref')),
    PRIMARY KEY (alias, entity_id)
);

CREATE INDEX entity_alias_entity_idx ON cadastrum.entity_alias (entity_id);
CREATE INDEX entity_alias_kind_alias_idx ON cadastrum.entity_alias (kind, alias);

-- Directed topology edges between canonical entities.
CREATE TABLE cadastrum.entity_edge (
    from_id text NOT NULL REFERENCES cadastrum.entity(id) ON DELETE CASCADE,
    to_id   text NOT NULL REFERENCES cadastrum.entity(id) ON DELETE CASCADE,
    kind    text NOT NULL,
    source  text NOT NULL,
    attrs   jsonb NOT NULL DEFAULT '{}'::jsonb,
    PRIMARY KEY (from_id, to_id, kind, source)
);

CREATE INDEX entity_edge_to_idx ON cadastrum.entity_edge (to_id);

-- Reconciled business and IT services.
CREATE TABLE cadastrum.service (
    id                 text PRIMARY KEY,
    name               text NOT NULL,
    criticality        integer,
    hours              text,
    owner_group        text,
    owner_group_source text,
    itsm_ref           text,
    parent_id          text,
    org_path           text[] NOT NULL DEFAULT ARRAY[]::text[],
    attrs              jsonb NOT NULL DEFAULT '{}'::jsonb
);

CREATE TABLE cadastrum.service_alias (
    alias      text NOT NULL,
    service_id text NOT NULL REFERENCES cadastrum.service(id) ON DELETE CASCADE,
    PRIMARY KEY (alias, service_id)
);

CREATE TABLE cadastrum.entity_service (
    entity_id  text NOT NULL REFERENCES cadastrum.entity(id) ON DELETE CASCADE,
    service_id text NOT NULL REFERENCES cadastrum.service(id) ON DELETE CASCADE,
    PRIMARY KEY (entity_id, service_id)
);

CREATE INDEX entity_service_service_idx ON cadastrum.entity_service (service_id);

-- Maintenance windows from authoritative sources.
CREATE TABLE cadastrum.maintenance_window (
    id         uuid PRIMARY KEY,
    entity_id  text REFERENCES cadastrum.entity(id) ON DELETE CASCADE,
    service_id text REFERENCES cadastrum.service(id) ON DELETE CASCADE,
    starts_at  timestamptz NOT NULL,
    ends_at    timestamptz NOT NULL CHECK (ends_at > starts_at),
    reason     text,
    CHECK ((entity_id IS NULL) <> (service_id IS NULL))
);

-- Desired-vs-actual drift findings for the active snapshot.
CREATE TABLE cadastrum.entity_drift (
    entity_id  text NOT NULL REFERENCES cadastrum.entity(id) ON DELETE CASCADE,
    source     text NOT NULL,
    source_ref text NOT NULL,
    field_path text NOT NULL,
    desired    jsonb NOT NULL,
    actual     jsonb NOT NULL,
    PRIMARY KEY (entity_id, source, source_ref, field_path)
);

-- Data-quality findings for the active snapshot.
CREATE TABLE cadastrum.quality_issue (
    id              bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    snapshot_number bigint NOT NULL,
    source          text NOT NULL,
    issue_kind      text NOT NULL,
    entity_id       text,
    detail          jsonb NOT NULL DEFAULT '{}'::jsonb
);

CREATE INDEX quality_issue_snapshot_idx ON cadastrum.quality_issue (snapshot_number);

-- TTL-pruned transition log across snapshots.
CREATE TABLE cadastrum.entity_change (
    id              bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    snapshot_number bigint NOT NULL,
    entity_id       text NOT NULL,
    change_kind     text NOT NULL CHECK (change_kind IN ('created', 'updated', 'removed')),
    old_state       text,
    new_state       text,
    diff            jsonb NOT NULL DEFAULT '{}'::jsonb,
    changed_at      timestamptz NOT NULL DEFAULT now()
);

CREATE INDEX entity_change_changed_at_idx ON cadastrum.entity_change (changed_at DESC);
CREATE INDEX entity_change_entity_idx ON cadastrum.entity_change (entity_id, changed_at DESC);

-- Distributed source sync cursor / metadata.
CREATE TABLE cadastrum.source_cursor (
    source       text PRIMARY KEY,
    cursor_value text NOT NULL,
    updated_at   timestamptz NOT NULL DEFAULT now()
);

-- =============================================================================
-- Versioned Read-Only Views (`catalog_v1.*`) for Grafana & SQL consumers.
-- =============================================================================
-- Views run as the definer (owner) so `cadastrum_reader` can read strictly
-- these versioned projections without direct SELECT access on `cadastrum.*`.

CREATE OR REPLACE VIEW catalog_v1.entities AS
SELECT
    id,
    name,
    class,
    source_type,
    subtype,
    state,
    owner_group,
    owner_group_source,
    org_path,
    attrs,
    provenance,
    updated_at
FROM cadastrum.entity;

CREATE OR REPLACE VIEW catalog_v1.entity_aliases AS
SELECT alias, entity_id, kind
FROM cadastrum.entity_alias;

CREATE OR REPLACE VIEW catalog_v1.entity_edges AS
SELECT from_id, to_id, kind, source, attrs
FROM cadastrum.entity_edge;

CREATE OR REPLACE VIEW catalog_v1.services AS
SELECT
    id,
    name,
    criticality,
    hours,
    owner_group,
    owner_group_source,
    itsm_ref,
    parent_id,
    org_path,
    attrs
FROM cadastrum.service;

CREATE OR REPLACE VIEW catalog_v1.entity_services AS
SELECT entity_id, service_id
FROM cadastrum.entity_service;

CREATE OR REPLACE VIEW catalog_v1.entity_provenance AS
SELECT source, source_ref, entity_id, desired_spec, actual_result, observed_at
FROM cadastrum.entity_record;

CREATE OR REPLACE VIEW catalog_v1.entity_drift AS
SELECT entity_id, source, source_ref, field_path, desired, actual
FROM cadastrum.entity_drift;

CREATE OR REPLACE VIEW catalog_v1.entity_changes AS
SELECT id, snapshot_number, entity_id, change_kind, old_state, new_state, diff, changed_at
FROM cadastrum.entity_change;

CREATE OR REPLACE VIEW catalog_v1.maintenance_windows AS
SELECT id, entity_id, service_id, starts_at, ends_at, reason
FROM cadastrum.maintenance_window;

CREATE OR REPLACE VIEW catalog_v1.snapshot_health AS
SELECT
    s.number AS active_snapshot_number,
    s.activated_at,
    s.counts,
    s.changes,
    s.report,
    (SELECT count(*) FROM cadastrum.source_import i WHERE i.state = 'accepted') AS accepted_sources,
    (SELECT max(i.finished_at) FROM cadastrum.source_import i WHERE i.state = 'accepted') AS latest_import_at
FROM cadastrum.catalog_snapshot s
WHERE s.state = 'active';

CREATE OR REPLACE VIEW catalog_v1.quality_issues AS
SELECT id, snapshot_number, source, issue_kind, entity_id, detail
FROM cadastrum.quality_issue;

REVOKE ALL ON SCHEMA cadastrum FROM PUBLIC;
REVOKE ALL ON ALL TABLES IN SCHEMA cadastrum FROM PUBLIC;
GRANT USAGE ON SCHEMA catalog_v1 TO cadastrum_reader;
GRANT SELECT ON ALL TABLES IN SCHEMA catalog_v1 TO cadastrum_reader;
