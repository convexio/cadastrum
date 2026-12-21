//! Read-only Model Context Protocol (MCP) JSON-RPC 2.0 endpoint for verified
//! infrastructure grounding (e.g. Obsigio IT Ops and remediation Spaces).
//!
//! Strictly read-only: exposes zero mutation tools.

use cadastrum_core::TopologyGraph;
use cadastrum_store::{EntityFilter, Store};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

#[derive(Debug, Deserialize)]
pub struct JsonRpcRequest {
    #[allow(dead_code)]
    pub jsonrpc: Option<String>,
    pub id: Option<Value>,
    pub method: String,
    #[serde(default)]
    pub params: Value,
}

#[derive(Debug, Serialize)]
pub struct JsonRpcResponse {
    pub jsonrpc: &'static str,
    pub id: Value,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub result: Option<Value>,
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
        "get_entity_detail" => {
            let eid = args.get("entity_id").and_then(Value::as_str).ok_or("missing entity_id")?;
            let detail = store.get_entity_detail(eid).await.map_err(|e| e.to_string())?;
            Ok(serde_json::to_value(detail).map_err(|e| e.to_string())?)
        }
        "blast_radius" => {
            let eid = args.get("entity_id").and_then(Value::as_str).ok_or("missing entity_id")?;
            let depth = args.get("max_depth").and_then(Value::as_u64).unwrap_or(4).clamp(1, 10) as usize;
            let Some((_, snap)) = store.load_active_snapshot().await.map_err(|e| e.to_string())? else {
                return Err("no active snapshot".into());
            };
            let g = TopologyGraph::from_snapshot(&snap.rows);
            Ok(serde_json::to_value(g.blast_radius(eid, depth)).map_err(|e| e.to_string())?)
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
            let Some((_, snap)) = store.load_active_snapshot().await.map_err(|e| e.to_string())? else {
                return Err("no active snapshot".into());
            };
            let g = TopologyGraph::from_snapshot(&snap.rows);
            Ok(serde_json::to_value(g.probable_root_causes(&ids, depth)).map_err(|e| e.to_string())?)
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
