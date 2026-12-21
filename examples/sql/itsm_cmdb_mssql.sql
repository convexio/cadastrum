-- Generic read-only CMDB / ITSM SQL query templates for Microsoft SQL Server
-- (`options.driver = "mssql"`). Cadastrum opens a read-only TDS connection
-- (`ApplicationIntent=ReadOnly`) and rolls back the transaction on completion.

-- 1. Entities query (`options.entities_query`)
SELECT
    CAST(ci.CI_ID AS NVARCHAR(128))            AS id,
    ci.HOST_NAME                               AS name,
    ci.CI_CLASS                                AS source_type,
    ci.LIFECYCLE_STATUS                        AS state,
    ci.FQDN                                    AS fqdn,
    ci.PRIMARY_IP                              AS ip,
    ci.SUPPORT_GROUP                           AS owner_group,
    ci.ORG_PATH                                AS org_path,
    ci.OS_NAME                                 AS os,
    ci.ENVIRONMENT                             AS environment,
    CONVERT(NVARCHAR(33), ci.UPDATED_AT, 127)  AS observed_at
FROM dbo.V_CMDB_HOSTS ci
WHERE ci.LIFECYCLE_STATUS <> 'DELETED';

-- 2. Services query (`options.services_query`)
SELECT
    CAST(s.SERVICE_ID AS NVARCHAR(128)) AS id,
    s.SERVICE_NAME                      AS name,
    s.CRITICALITY                       AS criticality,
    s.SERVICE_HOURS                     AS hours,
    s.OWNER_GROUP                       AS owner_group,
    s.PARENT_SERVICE_ID                 AS parent_id
FROM dbo.V_CMDB_SERVICES s;
