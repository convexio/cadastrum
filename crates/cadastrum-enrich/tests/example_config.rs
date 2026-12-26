//! Proves the CSV enrichment bundle in `examples/cadastrum.toml` exports the columns it configures.

use std::collections::HashMap;
use std::path::Path;

use cadastrum_core::{AliasRecord, CadastrumConfig, EnrichmentFormat, EntityRecord, Import, SourceImport, merge};
use cadastrum_enrich::compile_bundle;

const EXAMPLE: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../../examples/cadastrum.toml");

#[test]
fn example_csv_bundle_header_matches_configured_columns() {
    let cfg = CadastrumConfig::from_file(Path::new(EXAMPLE)).unwrap();
    let csv = cfg.enrichment.iter().find(|bundle| bundle.format == EnrichmentFormat::Csv).expect("example configures a CSV enrichment bundle");
    assert_eq!(csv.columns, ["ip", "fqdn", "name", "class", "owner_group", "os", "location"]);

    let mut host = EntityRecord::new("h1", "app1");
    host.class = Some("host".into());
    host.grp = Some("team-a".into());
    host.attrs.insert("os".into(), "Linux".into());
    host.attrs.insert("location".into(), "dc1".into());
    let mut import = Import::default();
    import.entities.push(host);
    import.aliases.push(AliasRecord { entity_id: "h1".into(), alias: "10.0.0.1".into(), kind: "ip".into() });
    import.aliases.push(AliasRecord { entity_id: "h1".into(), alias: "app1.example.internal".into(), kind: "fqdn".into() });
    let model = &cfg.model.reconcile;
    let snapshot = merge(&[SourceImport { name: "cmdb_sql", kind: "sql", import: &import }], model, &model.precedence, &HashMap::new()).unwrap();

    let bundle = compile_bundle(csv, 1, &snapshot, "2026-12-21T00:00:00Z", "2026-12-21T01:00:00Z").unwrap();
    let text = String::from_utf8(bundle.bytes).unwrap();
    let mut lines = text.lines();
    assert_eq!(lines.next(), Some(csv.columns.join(",").as_str()));
    // `os` and `location` resolve as entity attribute keys.
    assert_eq!(lines.next(), Some("10.0.0.1,app1.example.internal,app1,host,team-a,Linux,dc1"));
}
