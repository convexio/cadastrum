//! Guards `examples/cadastrum.toml` against settings that Cadastrum parses but never reads.
//!
//! The config structs accept unknown fields, so a renamed or invented setting still loads.
//! These tests compare every key assigned in the example with the fields the typed config
//! keeps and with the option names each connector reads.

use cadastrum_core::{CadastrumConfig, SourceKind};
use serde_json::Value;

const EXAMPLE: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../../examples/cadastrum.toml");

/// Option names each connector reads from `[sources.options]` (`crates/cadastrum-sources/src/<kind>.rs`).
/// HTTP connectors also read `timeout_seconds` through the shared client builder.
fn connector_options(kind: SourceKind) -> &'static [&'static str] {
    match kind {
        SourceKind::Sql => &[
            "driver",
            "max_rows",
            "statement_timeout_ms",
            "trust_server_certificate",
            "entities_query",
            "aliases_query",
            "edges_query",
            "services_query",
            "service_aliases_query",
            "entity_services_query",
            "maintenance_query",
        ],
        SourceKind::Ldap => &[
            "base_dn",
            "filter",
            "class",
            "owner_group_prefix",
            "page_size",
            "starttls",
            "no_tls_verify",
            "attributes",
            "resolve_nested_groups",
            "group_base_dn",
        ],
        SourceKind::Infoblox => &["timeout_seconds", "wapi_version", "page_size", "network_views", "object_types", "exclude_globs", "cidr_allowlist"],
        SourceKind::K8s => &["timeout_seconds", "cluster_name", "owner_group"],
        SourceKind::Servicenow => &["timeout_seconds", "ci_table", "rel_table", "service_table", "page_size"],
        SourceKind::Ucmdb => &["timeout_seconds", "topology_query"],
        SourceKind::Strataplane => &["timeout_seconds", "path"],
        SourceKind::Aap | SourceKind::Netbox | SourceKind::Foreman => &["timeout_seconds", "page_size"],
        SourceKind::Push => &[],
    }
}

/// Collects every key path in `assigned` that has no counterpart in the parsed config.
fn collect_ignored(path: &str, assigned: &Value, supported: &Value, ignored: &mut Vec<String>) {
    match (assigned, supported) {
        (Value::Object(assigned), Value::Object(supported)) => {
            for (key, value) in assigned {
                let child = if path.is_empty() { key.clone() } else { format!("{path}.{key}") };
                match supported.get(key) {
                    Some(known) => collect_ignored(&child, value, known, ignored),
                    None => ignored.push(child),
                }
            }
        }
        (Value::Array(assigned), Value::Array(supported)) => {
            for (index, (value, known)) in assigned.iter().zip(supported).enumerate() {
                collect_ignored(&format!("{path}[{index}]"), value, known, ignored);
            }
        }
        _ => {}
    }
}

/// Returns the key paths `text` assigns that no config field or connector option reads.
fn ignored_keys(text: &str) -> Vec<String> {
    let assigned: Value = toml::from_str(text).expect("config is valid TOML");
    let cfg = CadastrumConfig::from_toml_str(text).expect("config parses and validates");
    // Serializing the typed config yields exactly the fields serde keeps, flattened groups included.
    let supported = serde_json::to_value(&cfg).expect("config serializes");

    let mut ignored = Vec::new();
    collect_ignored("", &assigned, &supported, &mut ignored);
    for (index, source) in cfg.sources.iter().enumerate() {
        let known = connector_options(source.kind);
        ignored.extend(source.options.keys().filter(|key| !known.contains(&key.as_str())).map(|key| format!("sources[{index}].options.{key}")));
    }
    ignored
}

#[test]
fn example_config_assigns_only_supported_settings() {
    let text = std::fs::read_to_string(EXAMPLE).expect("read examples/cadastrum.toml");
    let ignored = ignored_keys(&text);
    assert!(ignored.is_empty(), "examples/cadastrum.toml assigns settings that Cadastrum ignores: {ignored:#?}");
}

#[test]
fn reports_ignored_settings_in_flattened_groups_table_arrays_and_connector_options() {
    let ignored = ignored_keys(
        r#"
        [database]
        url = "${CADASTRUM_DATABASE_URL}"

        [model]
        precedence = ["cmdb"]
        max_merge_size = 8

        [[sources]]
        name = "cmdb"
        kind = "sql"
        [sources.options]
        driver = "postgres"
        wapi_version = "v2.12"

        [[enrichment]]
        name = "hosts"
        format = "csv"
        columns = ["name"]
        key_kinds = ["ip"]

        [[target_views]]
        name = "exporters"
        port = 9100
        [target_views.where_attrs]
        os = "Linux"
        "#,
    );
    assert_eq!(ignored, ["enrichment[0].key_kinds", "model.max_merge_size", "target_views[0].port", "sources[0].options.wapi_version"]);
}
