//! Canonical normalized import records produced by every source connector and
//! serialized as deterministic NDJSON with a SHA-256 content hash.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

/// Lifecycle state of an entity observed by a source.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EntityState {
    #[default]
    Present,
    Absent,
}

impl EntityState {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Present => "present",
            Self::Absent => "absent",
        }
    }
}

/// A single entity/CI observation from one source.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct EntityRecord {
    /// Source-local unique identifier.
    pub id: String,
    /// Human-readable display name.
    pub name: String,
    /// Source-specific or canonical class name.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub class: Option<String>,
    /// Optional raw source type string.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub r#type: Option<String>,
    /// Optional subtype string.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub subtype: Option<String>,
    /// Lifecycle state (`present` by default; `absent` for deprovisioned resources).
    #[serde(default)]
    pub state: EntityState,
    /// Owning operational/support group in the source system.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub grp: Option<String>,
    /// Optional hierarchical organizational coordinates (e.g. `["prod", "payments", "checkout", "eu"]`).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub org_path: Vec<String>,
    /// Flat string key-value attributes.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub attrs: BTreeMap<String, String>,
    /// Optional desired specification payload (e.g. Git/IaC/AAP `extra_vars`) for drift detection.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub desired_spec: Option<serde_json::Value>,
    /// Optional actual observed payload (e.g. AAP artifacts, live cloud state) for drift detection.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub actual_result: Option<serde_json::Value>,
    /// Optional RFC 3339 observation timestamp from the source.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub observed_at: Option<String>,
}

impl EntityRecord {
    /// Convenience constructor for minimal entity records.
    pub fn new(id: impl Into<String>, name: impl Into<String>) -> Self {
        Self {
            id: id.into(),
            name: name.into(),
            class: None,
            r#type: None,
            subtype: None,
            state: EntityState::Present,
            grp: None,
            org_path: Vec::new(),
            attrs: BTreeMap::new(),
            desired_spec: None,
            actual_result: None,
            observed_at: None,
        }
    }
}

/// A lower-cased alias attached to an entity record.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct AliasRecord {
    pub entity_id: String,
    pub alias: String,
    pub kind: String,
}

/// A directed relationship edge between two source-local entity IDs.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct EdgeRecord {
    pub from_id: String,
    pub to_id: String,
    pub kind: String,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub attrs: BTreeMap<String, String>,
}

/// A business or IT service record.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct ServiceRecord {
    pub id: String,
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub criticality: Option<i32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hours: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub grp: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub itsm_ref: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent_id: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub org_path: Vec<String>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub attrs: BTreeMap<String, String>,
}

/// Association linking an entity to a service.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct EntityServiceRecord {
    pub entity_id: String,
    pub service_id: String,
}

/// Alternate service hint name.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct ServiceAliasRecord {
    pub service_id: String,
    pub alias: String,
}

/// A scheduled maintenance window attached to an entity or service.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct MaintenanceRecord {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub entity_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub service_id: Option<String>,
    /// Microseconds since UNIX epoch (UTC).
    pub starts_at_micros: i64,
    /// Microseconds since UNIX epoch (UTC).
    pub ends_at_micros: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

/// The complete normalized output of one source import run.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Import {
    #[serde(default)]
    pub entities: Vec<EntityRecord>,
    #[serde(default)]
    pub aliases: Vec<AliasRecord>,
    #[serde(default)]
    pub edges: Vec<EdgeRecord>,
    #[serde(default)]
    pub services: Vec<ServiceRecord>,
    #[serde(default)]
    pub service_aliases: Vec<ServiceAliasRecord>,
    #[serde(default)]
    pub entity_services: Vec<EntityServiceRecord>,
    #[serde(default)]
    pub maintenance: Vec<MaintenanceRecord>,
}

#[derive(Serialize)]
#[serde(tag = "k", rename_all = "snake_case")]
enum NdjsonLine<'a> {
    Entity(&'a EntityRecord),
    Alias(&'a AliasRecord),
    Edge(&'a EdgeRecord),
    Service(&'a ServiceRecord),
    ServiceAlias(&'a ServiceAliasRecord),
    EntityService(&'a EntityServiceRecord),
    Maintenance(&'a MaintenanceRecord),
}

#[derive(Deserialize)]
#[serde(tag = "k", rename_all = "snake_case")]
enum OwnedNdjsonLine {
    Entity(EntityRecord),
    Alias(AliasRecord),
    Edge(EdgeRecord),
    Service(ServiceRecord),
    ServiceAlias(ServiceAliasRecord),
    EntityService(EntityServiceRecord),
    Maintenance(MaintenanceRecord),
}

fn is_trimmed_lowercase_ascii(s: &str) -> bool {
    !s.is_empty() && s.trim().len() == s.len() && s.bytes().all(|b| b.is_ascii() && !b.is_ascii_uppercase())
}

fn normalize_lower_in_place(s: &mut String) {
    let trimmed = s.trim();
    if trimmed.len() == s.len() && trimmed.bytes().all(|b| b.is_ascii()) {
        s.make_ascii_lowercase();
    } else if trimmed.bytes().all(|b| b.is_ascii() && !b.is_ascii_uppercase()) {
        *s = trimmed.to_owned();
    } else {
        *s = trimmed.to_lowercase();
    }
}

impl Import {
    /// Normalizes all aliases (lower-cased, trimmed, deduplicated, auto-deriving short
    /// `host` aliases from `fqdn` aliases) and sorts every collection into canonical order.
    pub fn normalize(&mut self) {
        let mut derived_hosts = Vec::new();
        for a in &mut self.aliases {
            normalize_lower_in_place(&mut a.alias);
            normalize_lower_in_place(&mut a.kind);
            if a.kind == "fqdn"
                && let Some((short, _)) = a.alias.split_once('.')
                && !short.is_empty()
            {
                derived_hosts.push(AliasRecord { entity_id: a.entity_id.clone(), alias: short.to_owned(), kind: "host".to_owned() });
            }
        }
        self.aliases.extend(derived_hosts);
        self.aliases.retain(|a| !a.alias.is_empty());

        for a in &mut self.service_aliases {
            normalize_lower_in_place(&mut a.alias);
        }
        self.service_aliases.retain(|a| !a.alias.is_empty());

        self.entities.sort_by(|a, b| a.id.cmp(&b.id));
        self.entities.dedup_by(|a, b| a.id == b.id);

        self.aliases.sort();
        self.aliases.dedup();

        self.edges.sort_by(|a, b| (&a.from_id, &a.to_id, &a.kind).cmp(&(&b.from_id, &b.to_id, &b.kind)));
        self.edges.dedup_by(|a, b| a.from_id == b.from_id && a.to_id == b.to_id && a.kind == b.kind);

        self.services.sort_by(|a, b| a.id.cmp(&b.id));
        self.services.dedup_by(|a, b| a.id == b.id);

        self.service_aliases.sort();
        self.service_aliases.dedup();

        self.entity_services.sort();
        self.entity_services.dedup();

        self.maintenance.sort();
        self.maintenance.dedup();
    }

    /// Fast O(N) check verifying whether this import is already in canonical normalized form.
    pub fn is_normalized(&self) -> bool {
        if !self.entities.windows(2).all(|w| w[0].id < w[1].id) {
            return false;
        }
        if !self.aliases.windows(2).all(|w| w[0] < w[1]) {
            return false;
        }
        if !self.edges.windows(2).all(|w| (&w[0].from_id, &w[0].to_id, &w[0].kind) < (&w[1].from_id, &w[1].to_id, &w[1].kind)) {
            return false;
        }
        if !self.services.windows(2).all(|w| w[0].id < w[1].id) {
            return false;
        }
        if !self.service_aliases.windows(2).all(|w| w[0] < w[1]) {
            return false;
        }
        if !self.entity_services.windows(2).all(|w| w[0] < w[1]) {
            return false;
        }
        if !self.maintenance.windows(2).all(|w| w[0] < w[1]) {
            return false;
        }
        for a in &self.service_aliases {
            if !is_trimmed_lowercase_ascii(&a.alias) && (a.alias.is_empty() || a.alias != a.alias.trim().to_lowercase()) {
                return false;
            }
        }
        for a in &self.aliases {
            if !is_trimmed_lowercase_ascii(&a.alias) && (a.alias.is_empty() || a.alias != a.alias.trim().to_lowercase()) {
                return false;
            }
            if !is_trimmed_lowercase_ascii(&a.kind) && a.kind != a.kind.trim().to_lowercase() {
                return false;
            }
            if a.kind == "fqdn"
                && let Some((short, _)) = a.alias.split_once('.')
                && !short.is_empty()
                && self
                    .aliases
                    .binary_search_by(|cand| {
                        cand.entity_id
                            .as_str()
                            .cmp(a.entity_id.as_str())
                            .then_with(|| cand.alias.as_str().cmp(short))
                            .then_with(|| cand.kind.as_str().cmp("host"))
                    })
                    .is_err()
            {
                return false;
            }
        }
        true
    }

    fn write_canonical_ndjson_assuming_normalized(&self) -> Result<(Vec<u8>, [u8; 32]), serde_json::Error> {
        let est_cap = self.entities.len() * 256
            + self.aliases.len() * 96
            + self.edges.len() * 128
            + self.services.len() * 192
            + self.service_aliases.len() * 64
            + self.entity_services.len() * 64
            + self.maintenance.len() * 128;
        let mut buf = Vec::with_capacity(est_cap);
        let mut write_line = |line: NdjsonLine<'_>| -> Result<(), serde_json::Error> {
            serde_json::to_writer(&mut buf, &line)?;
            buf.push(b'\n');
            Ok(())
        };
        for item in &self.entities {
            write_line(NdjsonLine::Entity(item))?;
        }
        for item in &self.aliases {
            write_line(NdjsonLine::Alias(item))?;
        }
        for item in &self.edges {
            write_line(NdjsonLine::Edge(item))?;
        }
        for item in &self.services {
            write_line(NdjsonLine::Service(item))?;
        }
        for item in &self.service_aliases {
            write_line(NdjsonLine::ServiceAlias(item))?;
        }
        for item in &self.entity_services {
            write_line(NdjsonLine::EntityService(item))?;
        }
        for item in &self.maintenance {
            write_line(NdjsonLine::Maintenance(item))?;
        }
        let digest: [u8; 32] = Sha256::digest(&buf).into();
        Ok((buf, digest))
    }

    /// Serializes the normalized import into canonical NDJSON bytes and computes its SHA-256 digest.
    pub fn to_canonical_ndjson(&self) -> Result<(Vec<u8>, [u8; 32]), serde_json::Error> {
        if self.is_normalized() {
            return self.write_canonical_ndjson_assuming_normalized();
        }
        let mut copy = self.clone();
        copy.normalize();
        copy.write_canonical_ndjson_assuming_normalized()
    }

    /// Normalizes and serializes this import, returning the NDJSON bytes, SHA-256 digest,
    /// and a normalized owned copy (reusing `self` without re-normalizing when already canonical).
    pub fn to_canonical_ndjson_and_normalized(&self) -> Result<(Vec<u8>, [u8; 32], Self), serde_json::Error> {
        if self.is_normalized() {
            let (buf, digest) = self.write_canonical_ndjson_assuming_normalized()?;
            return Ok((buf, digest, self.clone()));
        }
        let mut copy = self.clone();
        copy.normalize();
        let (buf, digest) = copy.write_canonical_ndjson_assuming_normalized()?;
        Ok((buf, digest, copy))
    }

    /// Deserializes an import from canonical NDJSON bytes.
    pub fn from_ndjson(bytes: &[u8]) -> Result<Self, serde_json::Error> {
        let mut import = Self::default();
        for line in bytes.split(|b| *b == b'\n') {
            if line.is_empty() {
                continue;
            }
            match serde_json::from_slice::<OwnedNdjsonLine>(line)? {
                OwnedNdjsonLine::Entity(v) => import.entities.push(v),
                OwnedNdjsonLine::Alias(v) => import.aliases.push(v),
                OwnedNdjsonLine::Edge(v) => import.edges.push(v),
                OwnedNdjsonLine::Service(v) => import.services.push(v),
                OwnedNdjsonLine::ServiceAlias(v) => import.service_aliases.push(v),
                OwnedNdjsonLine::EntityService(v) => import.entity_services.push(v),
                OwnedNdjsonLine::Maintenance(v) => import.maintenance.push(v),
            }
        }
        Ok(import)
    }

    /// Summary counts per record kind.
    pub fn counts_json(&self) -> serde_json::Value {
        serde_json::json!({
            "entities": self.entities.len(),
            "aliases": self.aliases.len(),
            "edges": self.edges.len(),
            "services": self.services.len(),
            "service_aliases": self.service_aliases.len(),
            "entity_services": self.entity_services.len(),
            "maintenance": self.maintenance.len(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn canonical_ndjson_roundtrip_and_fqdn_short_host_derivation() {
        let mut imp = Import::default();
        imp.entities.push(EntityRecord::new("srv-1", "app01.example.internal"));
        imp.aliases.push(AliasRecord { entity_id: "srv-1".into(), alias: "APP01.Example.Internal ".into(), kind: "FQDN".into() });
        let (bytes, hash1) = imp.to_canonical_ndjson().unwrap();
        let decoded = Import::from_ndjson(&bytes).unwrap();
        assert_eq!(decoded.aliases.len(), 2);
        assert!(decoded.aliases.iter().any(|a| a.kind == "fqdn" && a.alias == "app01.example.internal"));
        assert!(decoded.aliases.iter().any(|a| a.kind == "host" && a.alias == "app01"));
        let (_, hash2) = decoded.to_canonical_ndjson().unwrap();
        assert_eq!(hash1, hash2);
    }
}
