//! Read-only Model Context Protocol (MCP) JSON-RPC 2.0 endpoint for verified
//! infrastructure grounding (e.g. Obsigio IT Ops and remediation Spaces).
//!
//! Strictly read-only: exposes zero mutation tools.

use std::collections::BTreeSet;

use cadastrum_store::{EntityFilter, Store};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use utoipa::ToSchema;

/// JSON-RPC 2.0 request envelope.
#[derive(Debug, Deserialize, ToSchema)]
pub struct JsonRpcRequest {
    /// Protocol version marker (`2.0`).
    #[allow(dead_code)]
    pub jsonrpc: Option<String>,
    /// Request identifier echoed in the response; `null` when omitted.
    pub id: Option<Value>,
    /// One of `initialize`, `tools/list`, or `tools/call`.
    pub method: String,
    /// Method parameters; `tools/call` expects `name` and `arguments`.
    #[serde(default)]
    pub params: Value,
}

/// JSON-RPC 2.0 response envelope carrying either `result` or `error`.
#[derive(Debug, Serialize, ToSchema)]
pub struct JsonRpcResponse {
    /// Always `2.0`.
    pub jsonrpc: &'static str,
    /// Identifier of the request this response answers.
    pub id: Value,
    /// Method result; present on success.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub result: Option<Value>,
    /// Error object with `code` and `message`; present on failure.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<Value>,
}

pub async fn handle_mcp(store: &Store, req: JsonRpcRequest) -> JsonRpcResponse {
    let id = req.id.unwrap_or(Value::Null);
    match req.method.as_str() {
        "initialize" => ok(
            id,
            json!({
                "protocolVersion": "2025-03-26",
                "serverInfo": { "name": "cadastrum", "version": env!("CARGO_PKG_VERSION") },
                "capabilities": { "tools": {} }
            }),
        ),
        "tools/list" => ok(
            id,
            json!({
                "tools": [
                    {
                        "name": "lookup_entity",
                        "description": "Search operational entities by name, ID, FQDN, IP, or class (read-only).",
                        "inputSchema": {
                            "type": "object",
                            "properties": {
                                "query": { "type": "string" },
                                "class": { "type": "string" },
                                "limit": { "type": "integer", "minimum": 1, "maximum": 50 }
                            }
                        }
                    },
                    {
                        "name": "resolve_ip",
                        "description": "Resolve an IPv4/IPv6 address to matching canonical entities, ownership, and services.",
                        "inputSchema": {
                            "type": "object",
                            "required": ["ip"],
                            "properties": { "ip": { "type": "string" } }
                        }
                    },
                    {
                        "name": "find_owner",
                        "description": "Find the authoritative owner group, source provenance, and organizational path for an entity or hostname.",
                        "inputSchema": {
                            "type": "object",
                            "required": ["query"],
                            "properties": { "query": { "type": "string" } }
                        }
                    },
                    {
                        "name": "list_service_dependencies",
                        "description": "List entities, child services, and topology edges supporting a named or ID-referenced service.",
                        "inputSchema": {
                            "type": "object",
                            "required": ["service"],
                            "properties": { "service": { "type": "string" } }
                        }
                    },
                    {
                        "name": "inspect_drift",
                        "description": "Inspect active desired-vs-actual configuration drift findings (optionally filtered by entity_id).",
                        "inputSchema": {
                            "type": "object",
                            "properties": {
                                "entity_id": { "type": "string" },
                                "limit": { "type": "integer", "minimum": 1, "maximum": 100 }
                            }
                        }
                    },
                    {
                        "name": "get_entity_detail",
                        "description": "Inspect canonical entity attributes, source provenance, aliases, topology edges, services, and drift.",
                        "inputSchema": {
                            "type": "object",
                            "required": ["entity_id"],
                            "properties": { "entity_id": { "type": "string" } }
                        }
                    },
                    {
                        "name": "blast_radius",
                        "description": "Compute downstream impacted entities, services, and organizational paths for an entity.",
                        "inputSchema": {
                            "type": "object",
                            "required": ["entity_id"],
                            "properties": {
                                "entity_id": { "type": "string" },
                                "max_depth": { "type": "integer", "minimum": 1, "maximum": 10 }
                            }
                        }
                    },
                    {
                        "name": "probable_causes",
                        "description": "Rank upstream causal candidate entities covering a set of affected entities.",
                        "inputSchema": {
                            "type": "object",
                            "required": ["entity_ids"],
                            "properties": {
                                "entity_ids": { "type": "array", "items": { "type": "string" } },
                                "max_depth": { "type": "integer", "minimum": 1, "maximum": 10 }
                            }
                        }
                    },
                    {
                        "name": "list_quality_issues",
                        "description": "List reconciliation ambiguities, duplicate IPs, unmapped classes, and drift issues.",
                        "inputSchema": {
                            "type": "object",
                            "properties": { "limit": { "type": "integer", "minimum": 1, "maximum": 100 } }
                        }
                    }
                ]
            }),
        ),
        "tools/call" => {
            let name = req.params.get("name").and_then(Value::as_str).unwrap_or("");
            let args = req.params.get("arguments").cloned().unwrap_or_else(|| json!({}));
            match call_tool(store, name, &args).await {
                Ok(data) => ok(
                    id,
                    json!({
                        "content": [{ "type": "text", "text": serde_json::to_string_pretty(&data).unwrap_or_default() }],
                        "structuredContent": data
                    }),
                ),
                Err(msg) => err(id, -32602, &msg),
            }
        }
        other => err(id, -32601, &format!("unsupported MCP method '{other}'")),
    }
}

async fn call_tool(store: &Store, name: &str, args: &Value) -> Result<Value, String> {
    match name {
        "lookup_entity" => {
            let filter = EntityFilter {
                q: args.get("query").and_then(Value::as_str).map(str::to_owned),
                class: args.get("class").and_then(Value::as_str).map(str::to_owned),
                limit: args.get("limit").and_then(Value::as_i64).unwrap_or(20).clamp(1, 50),
                ..Default::default()
            };
            let (items, total) = store.list_entities(&filter).await.map_err(|e| e.to_string())?;
            Ok(json!({ "total": total, "items": items }))
        }
        "resolve_ip" => {
            let ip = args.get("ip").and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty()).ok_or("missing ip")?;
            let Some(cached) = store.active_snapshot_cached().await.map_err(|e| e.to_string())? else {
                return Err("no active snapshot".into());
            };
            let key = ip.to_ascii_lowercase();
            let matches: Vec<Value> = cached
                .ip_index()
                .get(&key)
                .into_iter()
                .flatten()
                .filter_map(|eid| {
                    let e = cached.snapshot.rows.entities.get(eid)?;
                    Some(json!({
                        "entity_id": eid,
                        "name": e.name,
                        "class": e.class,
                        "owner_group": e.owner_group,
                        "org_path": e.org_path,
                    }))
                })
                .collect();
            Ok(json!({ "ip": ip, "ambiguous": matches.len() > 1, "matches": matches }))
        }
        "find_owner" => {
            let query = args.get("query").and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty()).ok_or("missing query")?;
            let (items, _) =
                store.list_entities(&EntityFilter { q: Some(query.to_owned()), limit: 10, ..Default::default() }).await.map_err(|e| e.to_string())?;
            let owners: Vec<Value> = items
                .into_iter()
                .map(|e| {
                    json!({
                        "entity_id": e.id,
                        "name": e.name,
                        "owner_group": e.owner_group,
                        "owner_group_source": e.owner_group_source,
                        "org_path": e.org_path,
                    })
                })
                .collect();
            Ok(json!({ "query": query, "owners": owners }))
        }
        "list_service_dependencies" => {
            let svc_query = args.get("service").and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty()).ok_or("missing service")?;
            let Some(cached) = store.active_snapshot_cached().await.map_err(|e| e.to_string())? else {
                return Err("no active snapshot".into());
            };
            let snap = &cached.snapshot;
            let needle = svc_query.to_lowercase();
            let Some((sid, svc)) = snap.rows.services.iter().find(|(id, s)| id.to_lowercase() == needle || s.name.to_lowercase().contains(&needle)) else {
                return Err(format!("service '{svc_query}' not found"));
            };
            let member_entities: Vec<&String> = snap.rows.entity_services.iter().filter(|(_, s)| s == sid).map(|(e, _)| e).collect();
            let child_services: Vec<&String> =
                snap.rows.services.iter().filter(|(_, s)| s.parent_id.as_deref() == Some(sid.as_str())).map(|(id, _)| id).collect();
            let edges_by_from = cached.edges_by_from();
            let edges_by_to = cached.edges_by_to();
            let mut matched_edges: BTreeSet<&cadastrum_core::EdgeRow> = BTreeSet::new();
            for eid in &member_entities {
                if let Some(out_edges) = edges_by_from.get(eid.as_str()) {
                    matched_edges.extend(out_edges.iter());
                }
                if let Some(in_edges) = edges_by_to.get(eid.as_str()) {
                    matched_edges.extend(in_edges.iter());
                }
            }
            let edges: Vec<Value> = matched_edges
                .into_iter()
                .map(|edge| json!({ "from_id": edge.from_id, "to_id": edge.to_id, "kind": edge.kind, "source": edge.source }))
                .collect();
            Ok(json!({
                "service_id": sid,
                "name": svc.name,
                "owner_group": svc.owner_group,
                "criticality": svc.criticality,
                "member_entities": member_entities,
                "child_services": child_services,
                "edges": edges,
            }))
        }
        "inspect_drift" => {
            let limit = args.get("limit").and_then(Value::as_i64).unwrap_or(100).clamp(1, 100);
            let filter_eid = args.get("entity_id").and_then(Value::as_str);
            let drifts: Vec<_> =
                store.list_drifts(limit).await.map_err(|e| e.to_string())?.into_iter().filter(|d| filter_eid.is_none_or(|eid| d.entity_id == eid)).collect();
            Ok(serde_json::to_value(drifts).map_err(|e| e.to_string())?)
        }
        "get_entity_detail" => {
            let eid = args.get("entity_id").and_then(Value::as_str).ok_or("missing entity_id")?;
            let detail = store.get_entity_detail(eid).await.map_err(|e| e.to_string())?;
            Ok(serde_json::to_value(detail).map_err(|e| e.to_string())?)
        }
        "blast_radius" => {
            let eid = args.get("entity_id").and_then(Value::as_str).ok_or("missing entity_id")?;
            let depth = args.get("max_depth").and_then(Value::as_u64).unwrap_or(4).clamp(1, 10) as usize;
            let Some(cached) = store.active_snapshot_cached().await.map_err(|e| e.to_string())? else {
                return Err("no active snapshot".into());
            };
            Ok(serde_json::to_value(cached.graph().blast_radius(eid, depth)).map_err(|e| e.to_string())?)
        }
        "probable_causes" => {
            let ids: Vec<String> = args
                .get("entity_ids")
                .and_then(Value::as_array)
                .ok_or("missing entity_ids array")?
                .iter()
                .filter_map(Value::as_str)
                .map(str::to_owned)
                .collect();
            let depth = args.get("max_depth").and_then(Value::as_u64).unwrap_or(4).clamp(1, 10) as usize;
            let Some(cached) = store.active_snapshot_cached().await.map_err(|e| e.to_string())? else {
                return Err("no active snapshot".into());
            };
            Ok(serde_json::to_value(cached.graph().probable_root_causes(&ids, depth)).map_err(|e| e.to_string())?)
        }
        "list_quality_issues" => {
            let limit = args.get("limit").and_then(Value::as_i64).unwrap_or(50).clamp(1, 100);
            let issues = store.list_quality_issues(limit).await.map_err(|e| e.to_string())?;
            Ok(serde_json::to_value(issues).map_err(|e| e.to_string())?)
        }
        other => Err(format!("unknown read-only MCP tool '{other}'")),
    }
}

fn ok(id: Value, result: Value) -> JsonRpcResponse {
    JsonRpcResponse { jsonrpc: "2.0", id, result: Some(result), error: None }
}

fn err(id: Value, code: i32, message: &str) -> JsonRpcResponse {
    JsonRpcResponse { jsonrpc: "2.0", id, result: None, error: Some(json!({ "code": code, "message": message })) }
}
