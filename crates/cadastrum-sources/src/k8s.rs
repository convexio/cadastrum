//! Read-only Kubernetes / OpenShift connector.
//!
//! Fetches Nodes, Namespaces (including OpenShift/OVN egress IP annotations),
//! Deployments, StatefulSets, and optional Ingresses/Routes, emitting canonical
//! entities, aliases, and `runs_on` / `member_of` topology edges.

use std::collections::BTreeMap;

use async_trait::async_trait;
use cadastrum_core::{AliasRecord, EdgeRecord, EntityRecord, EntityState, Import, SourceConfig};

use crate::http_client::{build_http_client, get_json, opt_str, resolve_base_url};
use crate::{ConnectorError, FetchOutput, SourceConnector};

pub struct K8sConnector;

#[async_trait]
impl SourceConnector for K8sConnector {
    async fn fetch(&self, cfg: &SourceConfig, _cursor: Option<&str>) -> Result<FetchOutput, ConnectorError> {
        let base = resolve_base_url(cfg)?;
        let client = build_http_client(cfg)?;
        let base_str = base.as_str().trim_end_matches('/');
        let cluster = opt_str(cfg, "cluster_name").unwrap_or(&cfg.name);
        let cluster_id = format!("k8s:cluster:{cluster}");

        let mut import = Import::default();
        import.entities.push(EntityRecord {
            id: cluster_id.clone(),
            name: cluster.to_owned(),
            class: Some("cluster".into()),
            r#type: Some("k8s_cluster".into()),
            subtype: None,
            state: EntityState::Present,
            grp: opt_str(cfg, "owner_group").map(ToOwned::to_owned),
            org_path: vec![cluster.to_owned()],
            attrs: BTreeMap::from([("cluster".into(), cluster.to_owned())]),
            desired_spec: None,
            actual_result: None,
            observed_at: None,
        });

        // 1. Nodes
        let nodes_payload = get_json(&client, cfg, &format!("{base_str}/api/v1/nodes")).await?;
        for node in items(&nodes_payload) {
            let Some(name) = meta_name(node) else { continue };
            let id = format!("k8s:node:{cluster}:{name}");
            let mut attrs = labels_to_attrs(node.pointer("/metadata/labels"));
            attrs.insert("cluster".into(), cluster.to_owned());
            if let Some(os) = node.pointer("/status/nodeInfo/osImage").and_then(serde_json::Value::as_str) {
                attrs.insert("os".into(), os.to_owned());
            }
            if let Some(kv) = node.pointer("/status/nodeInfo/kubeletVersion").and_then(serde_json::Value::as_str) {
                attrs.insert("kubelet_version".into(), kv.to_owned());
            }
            import.aliases.push(AliasRecord { entity_id: id.clone(), alias: name.to_owned(), kind: "fqdn".into() });
            if let Some(uid) = node.pointer("/metadata/uid").and_then(serde_json::Value::as_str) {
                import.aliases.push(AliasRecord { entity_id: id.clone(), alias: uid.to_owned(), kind: "k8s_uid".into() });
            }
            if let Some(addrs) = node.pointer("/status/addresses").and_then(serde_json::Value::as_array) {
                for a in addrs {
                    let kind = a.get("type").and_then(serde_json::Value::as_str).unwrap_or("");
                    let Some(val) = a.get("address").and_then(serde_json::Value::as_str) else { continue };
                    if matches!(kind, "InternalIP" | "ExternalIP") {
                        import.aliases.push(AliasRecord { entity_id: id.clone(), alias: val.to_owned(), kind: "ip".into() });
                    } else if kind == "Hostname" {
                        import.aliases.push(AliasRecord { entity_id: id.clone(), alias: val.to_owned(), kind: "host".into() });
                    }
                }
            }
            import.edges.push(EdgeRecord { from_id: id.clone(), to_id: cluster_id.clone(), kind: "member_of".into(), attrs: BTreeMap::new() });
            import.entities.push(EntityRecord {
                id,
                name: name.to_owned(),
                class: Some("host".into()),
                r#type: Some("k8s_node".into()),
                subtype: Some("kubernetes_node".into()),
                state: EntityState::Present,
                grp: attrs.get("owner").or_else(|| attrs.get("team")).cloned(),
                org_path: vec![cluster.to_owned()],
                attrs,
                desired_spec: None,
                actual_result: None,
                observed_at: None,
            });
        }

        // 2. Namespaces (with egress IP annotation extraction)
        let mut ns_owner: BTreeMap<String, Option<String>> = BTreeMap::new();
        let ns_payload = get_json(&client, cfg, &format!("{base_str}/api/v1/namespaces")).await?;
        for ns in items(&ns_payload) {
            let Some(name) = meta_name(ns) else { continue };
            let id = format!("k8s:ns:{cluster}:{name}");
            let mut attrs = labels_to_attrs(ns.pointer("/metadata/labels"));
            attrs.insert("cluster".into(), cluster.to_owned());
            attrs.insert("namespace".into(), name.to_owned());
            let owner = attrs.get("owner").or_else(|| attrs.get("team")).or_else(|| attrs.get("app.kubernetes.io/part-of")).cloned();
            ns_owner.insert(name.to_owned(), owner.clone());

            if let Some(uid) = ns.pointer("/metadata/uid").and_then(serde_json::Value::as_str) {
                import.aliases.push(AliasRecord { entity_id: id.clone(), alias: uid.to_owned(), kind: "k8s_uid".into() });
            }
            // Extract OVN / OpenShift egress IP annotations.
            if let Some(anns) = ns.pointer("/metadata/annotations").and_then(serde_json::Value::as_object) {
                for key in ["k8s.ovn.org/egress-ips", "netnamespace.network.openshift.io/egress-ips"] {
                    if let Some(raw) = anns.get(key).and_then(serde_json::Value::as_str) {
                        for ip in extract_egress_ips(raw) {
                            import.aliases.push(AliasRecord { entity_id: id.clone(), alias: ip, kind: "ip".into() });
                        }
                    }
                }
            }
            import.edges.push(EdgeRecord { from_id: id.clone(), to_id: cluster_id.clone(), kind: "member_of".into(), attrs: BTreeMap::new() });
            import.entities.push(EntityRecord {
                id,
                name: name.to_owned(),
                class: Some("namespace".into()),
                r#type: Some("k8s_namespace".into()),
                subtype: None,
                state: EntityState::Present,
                grp: owner,
                org_path: vec![cluster.to_owned(), name.to_owned()],
                attrs,
                desired_spec: None,
                actual_result: None,
                observed_at: None,
            });
        }

        // 3. Workloads (Deployments + StatefulSets)
        for (path, kind_label) in [("/apis/apps/v1/deployments", "deployment"), ("/apis/apps/v1/statefulsets", "statefulset")] {
            let Ok(payload) = get_json(&client, cfg, &format!("{base_str}{path}")).await else { continue };
            for wl in items(&payload) {
                let Some(name) = meta_name(wl) else { continue };
                let ns = wl.pointer("/metadata/namespace").and_then(serde_json::Value::as_str).unwrap_or("default");
                let id = format!("k8s:{kind_label}:{cluster}:{ns}:{name}");
                let ns_id = format!("k8s:ns:{cluster}:{ns}");
                let mut attrs = labels_to_attrs(wl.pointer("/metadata/labels"));
                attrs.insert("cluster".into(), cluster.to_owned());
                attrs.insert("namespace".into(), ns.to_owned());
                attrs.insert("workload_kind".into(), kind_label.to_owned());
                if let Some(uid) = wl.pointer("/metadata/uid").and_then(serde_json::Value::as_str) {
                    import.aliases.push(AliasRecord { entity_id: id.clone(), alias: uid.to_owned(), kind: "k8s_uid".into() });
                }
                let desired_spec = wl.pointer("/spec/replicas").map(|r| serde_json::json!({ "replicas": r }));
                let actual_result = wl.pointer("/status/readyReplicas").map(|r| serde_json::json!({ "replicas": r }));
                import.edges.push(EdgeRecord { from_id: id.clone(), to_id: ns_id, kind: "runs_on".into(), attrs: BTreeMap::new() });
                import.entities.push(EntityRecord {
                    id,
                    name: format!("{ns}/{name}"),
                    class: Some("workload".into()),
                    r#type: Some(format!("k8s_{kind_label}")),
                    subtype: Some(kind_label.to_owned()),
                    state: EntityState::Present,
                    grp: attrs.get("owner").or_else(|| attrs.get("team")).cloned().or_else(|| ns_owner.get(ns).cloned().flatten()),
                    org_path: vec![cluster.to_owned(), ns.to_owned()],
                    attrs,
                    desired_spec,
                    actual_result,
                    observed_at: None,
                });
            }
        }

        // 4. Kubernetes Ingresses (optional if RBAC/endpoint available)
        if let Ok(payload) = get_json(&client, cfg, &format!("{base_str}/apis/networking.k8s.io/v1/ingresses")).await {
            for ing in items(&payload) {
                let Some(name) = meta_name(ing) else { continue };
                let ns = ing.pointer("/metadata/namespace").and_then(serde_json::Value::as_str).unwrap_or("default");
                let id = format!("k8s:ingress:{cluster}:{ns}:{name}");
                let ns_id = format!("k8s:ns:{cluster}:{ns}");
                let mut attrs = labels_to_attrs(ing.pointer("/metadata/labels"));
                attrs.insert("cluster".into(), cluster.to_owned());
                attrs.insert("namespace".into(), ns.to_owned());
                if let Some(rules) = ing.pointer("/spec/rules").and_then(serde_json::Value::as_array) {
                    for rule in rules {
                        if let Some(host) = rule.get("host").and_then(serde_json::Value::as_str).filter(|s| !s.is_empty()) {
                            import.aliases.push(AliasRecord { entity_id: id.clone(), alias: host.to_owned(), kind: "fqdn".into() });
                        }
                    }
                }
                import.edges.push(EdgeRecord { from_id: id.clone(), to_id: ns_id, kind: "routes_to".into(), attrs: BTreeMap::new() });
                import.entities.push(EntityRecord {
                    id,
                    name: format!("{ns}/{name}"),
                    class: Some("network".into()),
                    r#type: Some("k8s_ingress".into()),
                    subtype: Some("ingress".into()),
                    state: EntityState::Present,
                    grp: ns_owner.get(ns).cloned().flatten(),
                    org_path: vec![cluster.to_owned(), ns.to_owned()],
                    attrs,
                    desired_spec: None,
                    actual_result: None,
                    observed_at: None,
                });
            }
        }

        // 5. OpenShift Routes (optional; silently skipped on non-OpenShift clusters)
        if let Ok(payload) = get_json(&client, cfg, &format!("{base_str}/apis/route.openshift.io/v1/routes")).await {
            for route in items(&payload) {
                let Some(name) = meta_name(route) else { continue };
                let ns = route.pointer("/metadata/namespace").and_then(serde_json::Value::as_str).unwrap_or("default");
                let id = format!("k8s:route:{cluster}:{ns}:{name}");
                let ns_id = format!("k8s:ns:{cluster}:{ns}");
                let mut attrs = labels_to_attrs(route.pointer("/metadata/labels"));
                attrs.insert("cluster".into(), cluster.to_owned());
                attrs.insert("namespace".into(), ns.to_owned());
                if let Some(host) = route.pointer("/spec/host").and_then(serde_json::Value::as_str).filter(|s| !s.is_empty()) {
                    attrs.insert("route_host".into(), host.to_owned());
                    import.aliases.push(AliasRecord { entity_id: id.clone(), alias: host.to_owned(), kind: "fqdn".into() });
                }
                if let Some(target_svc) = route.pointer("/spec/to/name").and_then(serde_json::Value::as_str) {
                    attrs.insert("target_service".into(), target_svc.to_owned());
                }
                import.edges.push(EdgeRecord { from_id: id.clone(), to_id: ns_id, kind: "routes_to".into(), attrs: BTreeMap::new() });
                import.entities.push(EntityRecord {
                    id,
                    name: format!("{ns}/{name}"),
                    class: Some("network".into()),
                    r#type: Some("openshift_route".into()),
                    subtype: Some("route".into()),
                    state: EntityState::Present,
                    grp: ns_owner.get(ns).cloned().flatten(),
                    org_path: vec![cluster.to_owned(), ns.to_owned()],
                    attrs,
                    desired_spec: None,
                    actual_result: None,
                    observed_at: None,
                });
            }
        }

        import.normalize();
        Ok(FetchOutput { import, next_cursor: None })
    }
}

fn items(payload: &serde_json::Value) -> Vec<&serde_json::Value> {
    payload.get("items").and_then(serde_json::Value::as_array).map(|a| a.iter().collect()).unwrap_or_default()
}

fn meta_name(obj: &serde_json::Value) -> Option<&str> {
    obj.pointer("/metadata/name").and_then(serde_json::Value::as_str).map(str::trim).filter(|s| !s.is_empty())
}

fn labels_to_attrs(val: Option<&serde_json::Value>) -> BTreeMap<String, String> {
    let mut out = BTreeMap::new();
    if let Some(map) = val.and_then(serde_json::Value::as_object) {
        for (k, v) in map {
            if let Some(s) = v.as_str() {
                out.insert(k.clone(), s.to_owned());
            }
        }
    }
    out
}

fn extract_egress_ips(raw: &str) -> Vec<String> {
    let trimmed = raw.trim();
    if let Ok(arr) = serde_json::from_str::<Vec<String>>(trimmed) {
        return arr.into_iter().map(|s| s.trim().to_owned()).filter(|s| !s.is_empty()).collect();
    }
    trimmed.split([',', ' ']).map(|s| s.trim().to_owned()).filter(|s| !s.is_empty()).collect()
}
