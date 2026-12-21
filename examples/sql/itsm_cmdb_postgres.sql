-- Generic read-only CMDB / ITSM SQL query templates for PostgreSQL sources.
-- Copy and adapt column/view names to your read-only CMDB replica.
-- Cadastrum always executes SQL connectors inside `BEGIN TRANSACTION READ ONLY`
-- with a `statement_timeout` and final `ROLLBACK`.

-- 1. Entities query (`options.entities_query`)
SELECT
    ci.ci_id                         AS id,
    ci.display_name                  AS name,
    ci.ci_type                       AS source_type,
    ci.ci_subtype                    AS subtype,
    ci.lifecycle_state               AS state,
    ci.fqdn                          AS fqdn,
    ci.primary_ip                    AS ip,
    ci.mac_address                   AS mac,
    ci.support_group                 AS owner_group,
    ci.org_hierarchy                 AS org_path,
    ci.operating_system              AS os,
    ci.environment                   AS environment,
    ci.datacenter                    AS location,
    ci.updated_at::text              AS observed_at
FROM cmdb_ro.v_configuration_items ci
WHERE ci.lifecycle_state <> 'purged';

-- 2. Additional aliases query (`options.aliases_query`)
SELECT
    a.ci_id      AS entity_id,
    a.alias_val  AS alias,
    a.alias_kind AS kind
FROM cmdb_ro.v_ci_aliases a;

-- 3. Directed topology edges query (`options.edges_query`)
SELECT
    r.source_ci_id  AS from_id,
    r.target_ci_id  AS to_id,
    r.relation_type AS kind
FROM cmdb_ro.v_ci_relations r;

-- 4. Business & technical services query (`options.services_query`)
SELECT
    s.service_id        AS id,
    s.service_name      AS name,
    s.criticality_tier  AS criticality,
    s.support_hours     AS hours,
    s.support_group     AS owner_group,
    s.external_ref      AS itsm_ref,
    s.parent_service_id AS parent_id,
    s.org_hierarchy     AS org_path
FROM cmdb_ro.v_services s;

-- 5. Entity-to-service membership query (`options.entity_services_query`)
SELECT
    m.ci_id      AS entity_id,
    m.service_id AS service_id
FROM cmdb_ro.v_ci_service_links m;
