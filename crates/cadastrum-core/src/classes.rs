//! Canonical entity classes, identity kinds, edge kinds, placeholder values,
//! and built-in per-source class mappings.

/// Canonical entity/CI classes (1:1 compatible with Excubio's `CI_CLASSES`).
pub const CI_CLASSES: &[&str] = &[
    "host",
    "vm",
    "hypervisor",
    "compute-cluster",
    "k8s-cluster",
    "k8s-node",
    "namespace",
    "workload",
    "container",
    "application",
    "database",
    "middleware",
    "network-device",
    "load-balancer",
    "firewall",
    "storage",
    "datastore",
    "cloud-resource",
    "site",
    "other",
];

/// Supported alias/identity kinds in precedence order (`ip` and `host` never merge).
pub const IDENTITY_KINDS: &[&str] = &["fqdn", "host", "ip", "serial", "vm-uuid", "ref"];

/// Default identity kinds used for transitive cross-source merging.
pub const DEFAULT_MERGE_KINDS: &[&str] = &["fqdn", "serial", "vm-uuid", "ref"];

/// Supported directed topology edge kinds.
pub const EDGE_KINDS: &[&str] = &["runs_on", "belongs_to", "owned_by", "depends_on", "routes_to", "contains", "member_of"];

/// Built-in placeholder strings that never identify an entity and are excluded from aliases.
pub const DEFAULT_PLACEHOLDERS: &[&str] =
    &["", "0", "none", "n/a", "unknown", "default string", "to be filled by o.e.m.", "system serial number", "00000000-0000-0000-0000-000000000000"];

const SERVICENOW: &[(&str, &str)] = &[
    ("cmdb_ci_server", "host"),
    ("cmdb_ci_linux_server", "host"),
    ("cmdb_ci_win_server", "host"),
    ("cmdb_ci_unix_server", "host"),
    ("cmdb_ci_aix_server", "host"),
    ("cmdb_ci_solaris_server", "host"),
    ("cmdb_ci_computer", "host"),
    ("cmdb_ci_vm_instance", "vm"),
    ("cmdb_ci_vmware_instance", "vm"),
    ("cmdb_ci_esx_server", "hypervisor"),
    ("cmdb_ci_hyper_v_server", "hypervisor"),
    ("cmdb_ci_cluster", "compute-cluster"),
    ("cmdb_ci_vcenter_cluster", "compute-cluster"),
    ("cmdb_ci_kubernetes_cluster", "k8s-cluster"),
    ("cmdb_ci_kubernetes_node", "k8s-node"),
    ("cmdb_ci_kubernetes_namespace", "namespace"),
    ("cmdb_ci_kubernetes_workload", "workload"),
    ("cmdb_ci_docker_container", "container"),
    ("cmdb_ci_appl", "application"),
    ("cmdb_ci_app_server", "middleware"),
    ("cmdb_ci_web_server", "middleware"),
    ("cmdb_ci_db_instance", "database"),
    ("cmdb_ci_db_mssql_instance", "database"),
    ("cmdb_ci_db_ora_instance", "database"),
    ("cmdb_ci_db_postgresql_instance", "database"),
    ("cmdb_ci_db_mysql_instance", "database"),
    ("cmdb_ci_netgear", "network-device"),
    ("cmdb_ci_ip_switch", "network-device"),
    ("cmdb_ci_ip_router", "network-device"),
    ("cmdb_ci_lb", "load-balancer"),
    ("cmdb_ci_lb_bigip", "load-balancer"),
    ("cmdb_ci_ip_firewall", "firewall"),
    ("cmdb_ci_storage_device", "storage"),
    ("cmdb_ci_san", "storage"),
    ("cmdb_ci_storage_pool", "datastore"),
    ("cmdb_ci_vcenter_datastore", "datastore"),
    ("cmdb_ci_cloud_service_account", "cloud-resource"),
    ("cmdb_ci_vm_object", "cloud-resource"),
    ("cmn_location", "site"),
];

const UCMDB: &[(&str, &str)] = &[
    ("node", "host"),
    ("host_node", "host"),
    ("unix", "host"),
    ("nt", "host"),
    ("vmware_esx_server", "hypervisor"),
    ("hypervisor", "hypervisor"),
    ("cluster", "compute-cluster"),
    ("vmware_cluster", "compute-cluster"),
    ("k8s_cluster", "k8s-cluster"),
    ("k8s_node", "k8s-node"),
    ("k8s_namespace", "namespace"),
    ("k8s_workload", "workload"),
    ("docker_container", "container"),
    ("business_application", "application"),
    ("running_software", "application"),
    ("application_server", "middleware"),
    ("j2eeserver", "middleware"),
    ("webserver", "middleware"),
    ("database", "database"),
    ("oracle", "database"),
    ("sqlserver", "database"),
    ("postgresql", "database"),
    ("mysql", "database"),
    ("net_device", "network-device"),
    ("switch", "network-device"),
    ("router", "network-device"),
    ("lb", "load-balancer"),
    ("load_balancer", "load-balancer"),
    ("firewall", "firewall"),
    ("storagearray", "storage"),
    ("datastore", "datastore"),
    ("location", "site"),
];

const AAP: &[(&str, &str)] = &[
    ("virtual_machine", "vm"),
    ("host_record", "host"),
    ("cname_record", "network-device"),
    ("nfs_export", "storage"),
    ("s3_tenant", "storage"),
    ("lun", "storage"),
    ("ocp_namespace", "namespace"),
    ("k8s_namespace", "namespace"),
    ("dbaas_instance", "database"),
    ("database", "database"),
    ("load_balancer", "load-balancer"),
    ("firewall", "firewall"),
    ("deployment", "workload"),
];

const K8S: &[(&str, &str)] = &[
    ("cluster", "k8s-cluster"),
    ("node", "k8s-node"),
    ("namespace", "namespace"),
    ("deployment", "workload"),
    ("statefulset", "workload"),
    ("daemonset", "workload"),
    ("pod", "container"),
    ("ingress", "load-balancer"),
    ("route", "load-balancer"),
];

const INFOBLOX: &[(&str, &str)] = &[("ipv4address", "network-device"), ("record:host", "host"), ("network", "site")];

const LDAP: &[(&str, &str)] = &[("computer", "host"), ("server", "host"), ("workstation", "host")];

const NETBOX: &[(&str, &str)] =
    &[("device", "network-device"), ("virtual_machine", "vm"), ("cluster", "compute-cluster"), ("site", "site"), ("prefix", "network-device")];

const FOREMAN: &[(&str, &str)] = &[("host", "host"), ("compute_resource", "hypervisor"), ("location", "site")];

/// Maps a source-specific class name to its canonical Cadastrum/Excubio class.
/// Returns `None` if no mapping exists.
pub fn builtin_class(source_type: &str, class: &str) -> Option<&'static str> {
    let table = class_table(source_type);
    let trimmed = class.trim();
    let owned;
    let lower = if trimmed.bytes().all(|b| !b.is_ascii_uppercase() && b.is_ascii()) {
        trimmed
    } else {
        owned = trimmed.to_lowercase();
        owned.as_str()
    };
    table.iter().find(|(src, _)| *src == lower).map(|(_, canonical)| *canonical).or_else(|| CI_CLASSES.iter().find(|c| **c == lower).copied())
}

/// Built-in class mapping table for a given source kind.
pub fn class_table(source_type: &str) -> &'static [(&'static str, &'static str)] {
    match source_type {
        "servicenow" => SERVICENOW,
        "ucmdb" => UCMDB,
        "aap" => AAP,
        "k8s" => K8S,
        "infoblox" => INFOBLOX,
        "ldap" => LDAP,
        "netbox" => NETBOX,
        "foreman" => FOREMAN,
        _ => &[],
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn maps_servicenow_ucmdb_and_aap_classes() {
        assert_eq!(builtin_class("servicenow", "cmdb_ci_linux_server"), Some("host"));
        assert_eq!(builtin_class("ucmdb", "vmware_esx_server"), Some("hypervisor"));
        assert_eq!(builtin_class("aap", "virtual_machine"), Some("vm"));
        assert_eq!(builtin_class("k8s", "StatefulSet"), Some("workload"));
        assert_eq!(builtin_class("sql", "database"), Some("database"));
        assert_eq!(builtin_class("sql", "totally_custom_widget"), None);
    }
}
