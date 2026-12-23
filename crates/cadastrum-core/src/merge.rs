//! Deterministic multi-source reconciliation engine.
//!
//! Preserves 1:1 behavioral parity with Excubio's `ex-inventory::merge` while
//! adding attribute-level provenance tracking, directed topology edges,
//! organizational paths, desired-vs-actual drift calculation, duplicate-IP
//! detection, and fail-closed blast-radius guards.

use std::borrow::Cow;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use uuid::Uuid;

use crate::classes::builtin_class;
use crate::model::{BlastGuards, ReconcileModel};
use crate::records::{EntityRecord, EntityState, Import, ServiceRecord};

/// One source's last-good import fed into reconciliation.
pub struct SourceImport<'a> {
    pub name: &'a str,
    /// Connector kind (`sql`, `ldap`, `infoblox`, `aap`, `k8s`, `servicenow`, `ucmdb`, `netbox`, `foreman`, `push`, ...).
    pub kind: &'a str,
    pub import: &'a Import,
}

/// Per-source reconciliation summary.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SourceReport {
    pub records: i64,
    pub merged: i64,
    pub ambiguous: Vec<String>,
    pub placeholders: Vec<String>,
    pub unmapped_classes: Vec<String>,
    pub orphan_edges: i64,
    pub drifted_records: i64,
}

/// A reconciled entity in the active snapshot.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct EntityRow {
    pub name: String,
    pub class: String,
    pub source_type: Option<String>,
    pub subtype: Option<String>,
    pub state: EntityState,
    pub owner_group: Option<String>,
    pub owner_group_source: Option<String>,
    pub org_path: Vec<String>,
    pub attrs: BTreeMap<String, String>,
    /// Field/attribute key -> winning source name (e.g. `"name"`, `"class"`, `"owner_group"`, `"attr.os"`).
    pub provenance: BTreeMap<String, String>,
}

/// Provenance link from one source record into a canonical entity, including desired/actual payloads.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct EntityRecordProvenance {
    pub source: String,
    pub source_ref: String,
    pub entity_id: String,
    pub desired_spec: Option<serde_json::Value>,
    pub actual_result: Option<serde_json::Value>,
    pub observed_at: Option<String>,
}

/// A resolved directed topology edge between two canonical entities.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct EdgeRow {
    pub from_id: String,
    pub to_id: String,
    pub kind: String,
    pub source: String,
    pub attrs: BTreeMap<String, String>,
}

/// A reconciled service in the active snapshot (after ancestor attribute inheritance).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ServiceRow {
    pub name: String,
    pub criticality: Option<i32>,
    pub hours: Option<String>,
    pub owner_group: Option<String>,
    pub owner_group_source: Option<String>,
    pub itsm_ref: Option<String>,
    pub parent_id: Option<String>,
    pub org_path: Vec<String>,
    pub attrs: BTreeMap<String, String>,
}

/// A resolved maintenance window attached to a canonical entity or service.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct MaintenanceRow {
    pub entity_id: Option<String>,
    pub service_id: Option<String>,
    pub starts_at_micros: i64,
    pub ends_at_micros: i64,
    pub reason: Option<String>,
}

/// A single desired-vs-actual field mismatch detected on a source record.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DriftDiff {
    pub entity_id: String,
    pub source: String,
    pub source_ref: String,
    pub field_path: String,
    pub desired: serde_json::Value,
    pub actual: serde_json::Value,
}

/// Category of a data-quality finding emitted during reconciliation.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum QualityIssueKind {
    AmbiguousKey,
    DuplicateIp,
    PlaceholderIgnored,
    UnmappedClass,
    OrphanEdge,
    SpecResultDrift,
}

impl QualityIssueKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::AmbiguousKey => "ambiguous_key",
            Self::DuplicateIp => "duplicate_ip",
            Self::PlaceholderIgnored => "placeholder_ignored",
            Self::UnmappedClass => "unmapped_class",
            Self::OrphanEdge => "orphan_edge",
            Self::SpecResultDrift => "spec_result_drift",
        }
    }
}

/// A structured data-quality issue surfaced by reconciliation.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct QualityIssue {
    pub source: String,
    pub kind: QualityIssueKind,
    pub entity_id: Option<String>,
    pub detail: serde_json::Value,
}

/// All reconciled tables of one snapshot.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SnapshotRows {
    pub entities: BTreeMap<String, EntityRow>,
    /// `(alias, entity_id) -> highest-precedence kind`.
    #[serde(with = "alias_map_serde")]
    pub aliases: BTreeMap<(String, String), String>,
    pub edges: BTreeSet<EdgeRow>,
    pub services: BTreeMap<String, ServiceRow>,
    /// `(alias, service_id)`.
    pub service_aliases: BTreeSet<(String, String)>,
    /// `(entity_id, service_id)`.
    pub entity_services: BTreeSet<(String, String)>,
    pub maintenance: BTreeMap<Uuid, MaintenanceRow>,
    pub drifts: Vec<DriftDiff>,
    pub quality_issues: Vec<QualityIssue>,
}

mod alias_map_serde {
    use std::collections::BTreeMap;

    use serde::{Deserialize, Deserializer, Serialize, Serializer};

    #[derive(Serialize)]
    struct EntryRef<'a> {
        alias: &'a str,
        entity_id: &'a str,
        kind: &'a str,
    }

    #[derive(Deserialize)]
    struct Entry {
        alias: String,
        entity_id: String,
        kind: String,
    }

    pub fn serialize<S: Serializer>(map: &BTreeMap<(String, String), String>, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.collect_seq(map.iter().map(|((alias, entity_id), kind)| EntryRef { alias, entity_id, kind }))
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(deserializer: D) -> Result<BTreeMap<(String, String), String>, D::Error> {
        let entries = Vec::<Entry>::deserialize(deserializer)?;
        Ok(entries.into_iter().map(|e| ((e.alias, e.entity_id), e.kind)).collect())
    }
}

/// The complete output of [`merge`].
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct MergedSnapshot {
    pub rows: SnapshotRows,
    /// Per-source record provenance and desired/actual payloads.
    pub records: Vec<EntityRecordProvenance>,
    pub report: BTreeMap<String, SourceReport>,
}

#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum MergeError {
    #[error("the service hierarchy has a cycle through {0}")]
    Cycle(String),
}

#[derive(Debug, thiserror::Error, PartialEq)]
pub enum GuardError {
    #[error("{scope}: entity count {actual} is below minimum {min}")]
    BelowMinimum { scope: String, actual: u64, min: u64 },
    #[error("{scope}: entity count {actual} exceeds maximum {max}")]
    AboveMaximum { scope: String, actual: u64, max: u64 },
    #[error("{scope}: entity count changed by {change_pct:.1}% ({previous} -> {actual}), exceeding limit {max_pct:.1}%")]
    ExcessiveChange { scope: String, previous: u64, actual: u64, change_pct: f64, max_pct: f64 },
}

/// Evaluates fail-closed guards for a single source import.
pub fn evaluate_import_guards(source: &str, actual: u64, previous: Option<u64>, guards: &BlastGuards) -> Result<(), GuardError> {
    evaluate_guards(&format!("source '{source}'"), actual, previous, guards)
}

/// Evaluates fail-closed guards for a merged global snapshot.
pub fn evaluate_snapshot_guards(actual: u64, previous: Option<u64>, guards: &BlastGuards) -> Result<(), GuardError> {
    evaluate_guards("snapshot", actual, previous, guards)
}

fn evaluate_guards(scope: &str, actual: u64, previous: Option<u64>, guards: &BlastGuards) -> Result<(), GuardError> {
    if actual < guards.min_entities {
        return Err(GuardError::BelowMinimum { scope: scope.to_owned(), actual, min: guards.min_entities });
    }
    if let Some(max) = guards.max_entities
        && actual > max
    {
        return Err(GuardError::AboveMaximum { scope: scope.to_owned(), actual, max });
    }
    if let (Some(prev), Some(max_frac)) = (previous, guards.max_change_pct)
        && prev > 0
    {
        let diff = actual.abs_diff(prev) as f64;
        let frac = diff / (prev as f64);
        if frac > max_frac {
            return Err(GuardError::ExcessiveChange { scope: scope.to_owned(), previous: prev, actual, change_pct: frac * 100.0, max_pct: max_frac * 100.0 });
        }
    }
    Ok(())
}

struct UnionFind(Vec<usize>);

impl UnionFind {
    fn new(n: usize) -> Self {
        Self((0..n).collect())
    }

    fn find(&mut self, mut x: usize) -> usize {
        while self.0[x] != x {
            self.0[x] = self.0[self.0[x]];
            x = self.0[x];
        }
        x
    }

    fn union(&mut self, a: usize, b: usize) {
        let (a, b) = (self.find(a), self.find(b));
        if a != b {
            let (lo, hi) = if a < b { (a, b) } else { (b, a) };
            self.0[hi] = lo;
        }
    }
}

enum SmallIdx {
    One(usize),
    Two(usize, usize),
    Many(Vec<usize>),
}

impl SmallIdx {
    fn push(&mut self, idx: usize) {
        match self {
            Self::One(a) => *self = Self::Two(*a, idx),
            Self::Two(a, b) => *self = Self::Many(vec![*a, *b, idx]),
            Self::Many(v) => v.push(idx),
        }
    }
}

enum IpOwner<'a> {
    One(&'a str),
    Many(BTreeSet<&'a str>),
}

impl<'a> IpOwner<'a> {
    fn insert(&mut self, entity_id: &'a str) {
        match self {
            Self::One(existing) => {
                if *existing != entity_id {
                    let mut set = BTreeSet::new();
                    set.insert(*existing);
                    set.insert(entity_id);
                    *self = Self::Many(set);
                }
            }
            Self::Many(set) => {
                set.insert(entity_id);
            }
        }
    }
}

struct Rec<'a> {
    rank: usize,
    source: &'a str,
    kind: &'a str,
    entity: &'a EntityRecord,
    aliases: Vec<(Cow<'a, str>, &'a str)>,
}

/// Source-qualified canonical entity or service ID.
pub fn qualified(source: &str, id: &str) -> String {
    format!("{source}/{id}")
}

/// Deterministic maintenance window UUID derived from `(source, record, starts_at_micros)`.
pub fn maintenance_id(source: &str, record: &str, starts_at_micros: i64) -> Uuid {
    let mut h = Sha256::new();
    h.update(source.as_bytes());
    h.update([0]);
    h.update(record.as_bytes());
    h.update([0]);
    h.update(starts_at_micros.to_be_bytes());
    let d = h.finalize();
    let mut bytes = [0u8; 16];
    bytes.copy_from_slice(&d[..16]);
    uuid::Builder::from_sha1_bytes(bytes).into_uuid()
}

/// Deterministically merges multi-source imports into a canonical snapshot.
///
/// `precedence` lists source names from highest to lowest authority.
/// `prior` maps `(source, source_ref)` to the entity ID it belonged to in the
/// previous active snapshot so canonical entity IDs remain stable across churn.
pub fn merge(
    sources: &[SourceImport<'_>],
    model: &ReconcileModel,
    precedence: &[String],
    prior: &HashMap<(String, String), String>,
) -> Result<MergedSnapshot, MergeError> {
    let prior_ref: HashMap<(&str, &str), &str> =
        if prior.is_empty() { HashMap::new() } else { prior.iter().map(|((s, r), id)| ((s.as_str(), r.as_str()), id.as_str())).collect() };
    merge_with_prior_refs(sources, model, precedence, &prior_ref)
}

/// Zero-copy-prior variant of [`merge`] avoiding `String` clones when callers already
/// hold a prior snapshot in memory.
pub fn merge_with_prior_refs(
    sources: &[SourceImport<'_>],
    model: &ReconcileModel,
    precedence: &[String],
    prior_ref: &HashMap<(&str, &str), &str>,
) -> Result<MergedSnapshot, MergeError> {
    let rank = |s: &str| precedence.iter().position(|p| p == s).unwrap_or(precedence.len());
    let mut ordered: Vec<&SourceImport<'_>> = sources.iter().collect();
    ordered.sort_by_key(|s| (rank(s.name), s.name));

    let mut report: BTreeMap<String, SourceReport> = BTreeMap::new();
    let mut quality_issues: Vec<QualityIssue> = Vec::new();
    let placeholders_set: HashSet<&str> = model.placeholders.iter().map(String::as_str).collect();
    let merge_kinds: HashSet<&str> = model.merge.iter().map(String::as_str).collect();

    // 1. Collect entity records & filter placeholder aliases.
    let total_entities: usize = ordered.iter().map(|s| s.import.entities.len()).sum();
    let total_aliases_est: usize = ordered.iter().map(|s| s.import.aliases.len()).sum();
    let mut recs: Vec<Rec<'_>> = Vec::with_capacity(total_entities);
    let mut has_ref_aliases = false;
    for s in &ordered {
        let s_rank = rank(s.name);
        let r = report.entry(s.name.to_owned()).or_default();
        r.records = s.import.entities.len() as i64;
        let mut by_entity: HashMap<&str, Vec<(Cow<'_, str>, &str)>> = HashMap::with_capacity(s.import.entities.len());
        let mut placeholders = BTreeSet::new();
        for a in &s.import.aliases {
            let trimmed = a.alias.trim();
            let norm: Cow<'_, str> =
                if trimmed.bytes().all(|b| !b.is_ascii_uppercase() && b.is_ascii()) { Cow::Borrowed(trimmed) } else { Cow::Owned(trimmed.to_lowercase()) };
            if placeholders_set.contains(norm.as_ref()) {
                placeholders.insert(norm.into_owned());
                continue;
            }
            if a.kind == "ref" {
                has_ref_aliases = true;
            }
            by_entity.entry(a.entity_id.as_str()).or_default().push((norm, a.kind.as_str()));
        }
        for p in &placeholders {
            quality_issues.push(QualityIssue {
                source: s.name.to_owned(),
                kind: QualityIssueKind::PlaceholderIgnored,
                entity_id: None,
                detail: serde_json::json!({ "value": p }),
            });
        }
        r.placeholders = placeholders.into_iter().collect();
        for entity in &s.import.entities {
            let aliases = by_entity.remove(entity.id.as_str()).unwrap_or_default();
            recs.push(Rec { rank: s_rank, source: s.name, kind: s.kind, entity, aliases });
        }
    }

    // 2. Transitive Union-Find over configured identity keys.
    let mut uf = UnionFind::new(recs.len());
    let mut keys: HashMap<(&str, &str), SmallIdx> = HashMap::with_capacity(recs.len() * 2);
    let merge_refs = has_ref_aliases && merge_kinds.contains("ref");
    let mut ids: HashMap<String, Vec<usize>> = if merge_refs { HashMap::with_capacity(recs.len() * 2) } else { HashMap::new() };
    for (i, r) in recs.iter().enumerate() {
        if merge_refs {
            ids.entry(r.entity.id.to_lowercase()).or_default().push(i);
            ids.entry(qualified(r.source, &r.entity.id).to_lowercase()).or_default().push(i);
        }
        for (alias, kind) in &r.aliases {
            if *kind != "ref" && merge_kinds.contains(*kind) {
                keys.entry((*kind, alias.as_ref())).and_modify(|h| h.push(i)).or_insert(SmallIdx::One(i));
            }
        }
    }

    let mut ambiguous: BTreeSet<usize> = BTreeSet::new();
    for hit in keys.values() {
        match hit {
            SmallIdx::One(_) => {}
            SmallIdx::Two(a, b) => {
                if recs[*a].source == recs[*b].source {
                    ambiguous.insert(*a);
                    ambiguous.insert(*b);
                } else {
                    uf.union(*a, *b);
                }
            }
            SmallIdx::Many(members) => {
                let mut by_src: HashMap<&str, Vec<usize>> = HashMap::new();
                for &i in members {
                    by_src.entry(recs[i].source).or_default().push(i);
                }
                for mine in by_src.values() {
                    if mine.len() > 1 {
                        ambiguous.extend(mine.iter().copied());
                    }
                }
                if by_src.len() > 1 {
                    for w in members.windows(2) {
                        uf.union(w[0], w[1]);
                    }
                }
            }
        }
    }
    if merge_refs {
        for i in 0..recs.len() {
            let src_i = recs[i].source;
            for (v, k) in &recs[i].aliases {
                if *k == "ref"
                    && let Some(targets) = ids.get(v.as_ref())
                {
                    for &j in targets {
                        if recs[j].source != src_i {
                            uf.union(i, j);
                        }
                    }
                }
            }
        }
    }

    let mut components: HashMap<usize, SmallIdx> = HashMap::with_capacity(recs.len());
    for i in 0..recs.len() {
        let root = uf.find(i);
        components.entry(root).and_modify(|h| h.push(i)).or_insert(SmallIdx::One(i));
    }

    // Never merge two records from the same source into one canonical entity.
    let mut groups: Vec<Vec<usize>> = Vec::with_capacity(components.len());
    for hit in components.into_values() {
        match hit {
            SmallIdx::One(a) => groups.push(vec![a]),
            SmallIdx::Two(a, b) => {
                if recs[a].source != recs[b].source {
                    groups.push(vec![a, b]);
                } else {
                    ambiguous.insert(a);
                    ambiguous.insert(b);
                    groups.push(vec![a]);
                    groups.push(vec![b]);
                }
            }
            SmallIdx::Many(members) => {
                let mut seen = HashSet::with_capacity(members.len());
                if members.iter().all(|i| seen.insert(recs[*i].source)) {
                    groups.push(members);
                } else {
                    ambiguous.extend(members.iter().copied());
                    groups.extend(members.into_iter().map(|i| vec![i]));
                }
            }
        }
    }

    for i in &ambiguous {
        let r = &recs[*i];
        report.entry(r.source.to_owned()).or_default().ambiguous.push(r.entity.id.clone());
        quality_issues.push(QualityIssue {
            source: r.source.to_owned(),
            kind: QualityIssueKind::AmbiguousKey,
            entity_id: None,
            detail: serde_json::json!({ "source_ref": r.entity.id, "name": r.entity.name }),
        });
    }
    for g in &groups {
        if g.len() > 1 {
            for i in g {
                report.entry(recs[*i].source.to_owned()).or_default().merged += 1;
            }
        }
    }
    for g in &mut groups {
        if g.len() > 1 {
            g.sort_by_key(|i| (recs[*i].rank, recs[*i].source, &recs[*i].entity.id));
        }
    }
    groups.sort_by_key(|g| (recs[g[0]].rank, recs[g[0]].source, &recs[g[0]].entity.id));

    // 3. Stable canonical entity IDs.
    let mut winner: HashMap<&str, (usize, (usize, &str, &str))> = HashMap::with_capacity(prior_ref.len().min(groups.len()));
    if !prior_ref.is_empty() {
        for (n, g) in groups.iter().enumerate() {
            for i in g {
                let r = &recs[*i];
                if let Some(&old) = prior_ref.get(&(r.source, r.entity.id.as_str())) {
                    let key = (r.rank, r.source, r.entity.id.as_str());
                    let entry = winner.entry(old).or_insert((n, key));
                    if key < entry.1 {
                        *entry = (n, key);
                    }
                }
            }
        }
    }
    let mut kept: HashMap<usize, (&(usize, &str, &str), &str)> = HashMap::with_capacity(winner.len());
    for (old, (n, key)) in &winner {
        let entry = kept.entry(*n).or_insert((key, old));
        if *key < *entry.0 {
            *entry = (key, old);
        }
    }
    let kept_used: HashSet<&str> = kept.values().map(|(_, id)| *id).collect();
    let mut new_used: HashSet<String> = HashSet::with_capacity(groups.len().saturating_sub(kept_used.len()));
    let mut entity_ids: Vec<String> = Vec::with_capacity(groups.len());
    for (n, g) in groups.iter().enumerate() {
        let id = match kept.get(&n) {
            Some((_, id)) => (*id).to_owned(),
            None => {
                let first = &recs[g[0]];
                let base = qualified(first.source, &first.entity.id);
                let mut candidate = base.clone();
                let mut suffix = 2;
                while kept_used.contains(candidate.as_str()) || new_used.contains(&candidate) {
                    candidate = format!("{base}~{suffix}");
                    suffix += 1;
                }
                new_used.insert(candidate.clone());
                candidate
            }
        };
        entity_ids.push(id);
    }

    // 4. Attribute precedence, provenance, class mapping, and desired-vs-actual drift.
    let mut rows = SnapshotRows::default();
    let mut records = Vec::with_capacity(recs.len());
    let mut record_entity: HashMap<(&str, &str), &str> = HashMap::with_capacity(recs.len());
    let mut unmapped: BTreeMap<&str, BTreeSet<String>> = BTreeMap::new();
    let has_attr_overrides = !model.attributes.is_empty();
    let mut members: Vec<&Rec<'_>> = Vec::with_capacity(ordered.len().max(2));
    let mut member_classes: Vec<Option<&str>> = Vec::with_capacity(ordered.len().max(2));
    // Collect borrowed (alias, entity_id, kind) tuples to sort/dedup once without cloning duplicate keys.
    let mut raw_aliases: Vec<(&str, &str, &str)> = Vec::with_capacity(total_aliases_est);

    for (g, id) in groups.iter().zip(&entity_ids) {
        members.clear();
        members.extend(g.iter().map(|i| &recs[*i]));
        let mut provenance: BTreeMap<String, String> = BTreeMap::new();

        let pick_ref = |field: &str, get: &dyn for<'r> Fn(&'r Rec<'_>) -> Option<&'r str>| -> Option<(&str, &str)> {
            match model.attributes.get(field) {
                Some(allowed) => allowed.iter().find_map(|s| members.iter().find(|m| m.source == s).and_then(|m| get(m).map(|v| (v, m.source)))),
                None => members.iter().find_map(|m| get(m).map(|v| (v, m.source))),
            }
        };

        // Resolve canonical class once per member (and record unmapped classes in the same pass).
        member_classes.clear();
        for m in &members {
            let resolved = m.entity.class.as_deref().map(|class| {
                let mapped = model.classes.get(m.source).and_then(|t| t.get(class)).map(String::as_str).or_else(|| builtin_class(m.kind, class));
                if mapped.is_none() {
                    unmapped.entry(m.source).or_default().insert(class.to_owned());
                }
                mapped.unwrap_or("other")
            });
            member_classes.push(resolved);
        }

        let (name, name_src) = if has_attr_overrides {
            pick_ref("name", &|m| Some(m.entity.name.as_str())).unwrap_or((members[0].entity.name.as_str(), members[0].source))
        } else {
            (members[0].entity.name.as_str(), members[0].source)
        };
        provenance.insert("name".into(), name_src.to_owned());

        let (class, class_src) = match model.attributes.get("class") {
            Some(allowed) => allowed
                .iter()
                .find_map(|s| members.iter().zip(&member_classes).find(|(m, _)| m.source == s).and_then(|(m, cls)| cls.map(|c| (c, m.source))))
                .unwrap_or(("other", members[0].source)),
            None => members.iter().zip(&member_classes).find_map(|(m, cls)| cls.map(|c| (c, m.source))).unwrap_or(("other", members[0].source)),
        };
        provenance.insert("class".into(), class_src.to_owned());

        let source_type = pick_ref("type", &|m| m.entity.r#type.as_deref().or(m.entity.class.as_deref())).map(|(v, src)| {
            provenance.insert("type".into(), src.to_owned());
            v.to_owned()
        });
        let subtype = pick_ref("subtype", &|m| m.entity.subtype.as_deref()).map(|(v, src)| {
            provenance.insert("subtype".into(), src.to_owned());
            v.to_owned()
        });
        let grp = pick_ref("group", &|m| m.entity.grp.as_deref());
        if let Some((_, src)) = grp {
            provenance.insert("owner_group".into(), src.to_owned());
        }

        let state = if members.iter().any(|m| m.entity.state == EntityState::Present) { EntityState::Present } else { EntityState::Absent };

        let org_path = match model.attributes.get("org_path") {
            Some(allowed) => allowed.iter().find_map(|s| {
                members.iter().find(|m| m.source == s && !m.entity.org_path.is_empty()).map(|m| (m.entity.org_path.clone(), m.source.to_owned()))
            }),
            None => members.iter().find(|m| !m.entity.org_path.is_empty()).map(|m| (m.entity.org_path.clone(), m.source.to_owned())),
        }
        .map(|(path, src)| {
            provenance.insert("org_path".into(), src);
            path
        })
        .unwrap_or_default();

        let mut attrs = BTreeMap::new();
        if !has_attr_overrides {
            for m in &members {
                for (k, v) in &m.entity.attrs {
                    if !attrs.contains_key(k) {
                        attrs.insert(k.clone(), v.clone());
                        let mut pk = String::with_capacity(5 + k.len());
                        pk.push_str("attr.");
                        pk.push_str(k);
                        provenance.insert(pk, m.source.to_owned());
                    }
                }
            }
        } else {
            let attr_names: BTreeSet<&String> = members.iter().flat_map(|m| m.entity.attrs.keys()).collect();
            for a in attr_names {
                let mut prov_key = String::with_capacity(5 + a.len());
                prov_key.push_str("attr.");
                prov_key.push_str(a);
                if let Some((v, src)) = pick_ref(&prov_key, &|m| m.entity.attrs.get(a).map(String::as_str)) {
                    attrs.insert(a.clone(), v.to_owned());
                    provenance.insert(prov_key, src.to_owned());
                }
            }
        }

        rows.entities.insert(
            id.clone(),
            EntityRow {
                name: name.to_owned(),
                class: class.to_owned(),
                source_type,
                subtype,
                state,
                owner_group: grp.map(|(g, _)| g.to_owned()),
                owner_group_source: grp.map(|(_, s)| s.to_owned()),
                org_path,
                attrs,
                provenance,
            },
        );

        for m in &members {
            records.push(EntityRecordProvenance {
                source: m.source.to_owned(),
                source_ref: m.entity.id.clone(),
                entity_id: id.clone(),
                desired_spec: m.entity.desired_spec.clone(),
                actual_result: m.entity.actual_result.clone(),
                observed_at: m.entity.observed_at.clone(),
            });
            record_entity.insert((m.source, m.entity.id.as_str()), id.as_str());

            for (alias, kind) in &m.aliases {
                raw_aliases.push((alias.as_ref(), id.as_str(), *kind));
            }

            if let (Some(desired), Some(actual)) = (&m.entity.desired_spec, &m.entity.actual_result) {
                let mut diffs = Vec::new();
                collect_json_drift("", desired, actual, &mut diffs);
                if !diffs.is_empty() {
                    report.entry(m.source.to_owned()).or_default().drifted_records += 1;
                    for (path, d, a) in diffs {
                        quality_issues.push(QualityIssue {
                            source: m.source.to_owned(),
                            kind: QualityIssueKind::SpecResultDrift,
                            entity_id: Some(id.clone()),
                            detail: serde_json::json!({ "field": path, "desired": d, "actual": a }),
                        });
                        rows.drifts.push(DriftDiff {
                            entity_id: id.clone(),
                            source: m.source.to_owned(),
                            source_ref: m.entity.id.clone(),
                            field_path: path,
                            desired: d,
                            actual: a,
                        });
                    }
                }
            }
        }
    }

    // Deduplicate aliases in sorted order (preserving lowest identity_kind_pos per (alias, entity_id))
    // so duplicate cross-source aliases allocate zero Strings and BTreeMap construction is linear.
    raw_aliases.sort_by(|a, b| a.0.cmp(b.0).then_with(|| a.1.cmp(b.1)));
    let mut ip_owners: HashMap<&str, IpOwner<'_>> = HashMap::with_capacity(groups.len());
    let mut alias_iter = raw_aliases.into_iter();
    if let Some((mut cur_alias, mut cur_eid, mut cur_kind)) = alias_iter.next() {
        for (alias, eid, kind) in alias_iter {
            if alias == cur_alias && eid == cur_eid {
                if identity_kind_pos(kind) < identity_kind_pos(cur_kind) {
                    cur_kind = kind;
                }
            } else {
                if cur_kind == "ip" && rows.entities.get(cur_eid).is_some_and(|e| e.state == EntityState::Present) {
                    ip_owners.entry(cur_alias).and_modify(|o| o.insert(cur_eid)).or_insert(IpOwner::One(cur_eid));
                }
                rows.aliases.insert((cur_alias.to_owned(), cur_eid.to_owned()), cur_kind.to_owned());
                cur_alias = alias;
                cur_eid = eid;
                cur_kind = kind;
            }
        }
        if cur_kind == "ip" && rows.entities.get(cur_eid).is_some_and(|e| e.state == EntityState::Present) {
            ip_owners.entry(cur_alias).and_modify(|o| o.insert(cur_eid)).or_insert(IpOwner::One(cur_eid));
        }
        rows.aliases.insert((cur_alias.to_owned(), cur_eid.to_owned()), cur_kind.to_owned());
    }

    for (src, classes) in unmapped {
        for c in &classes {
            quality_issues.push(QualityIssue {
                source: src.to_owned(),
                kind: QualityIssueKind::UnmappedClass,
                entity_id: None,
                detail: serde_json::json!({ "class": c }),
            });
        }
        report.entry(src.to_owned()).or_default().unmapped_classes = classes.into_iter().collect();
    }

    // Detect duplicate IPs across distinct present entities (deterministic order by IP).
    let mut dup_ips: Vec<(&str, BTreeSet<&str>)> = ip_owners
        .into_iter()
        .filter_map(|(ip, owner)| match owner {
            IpOwner::One(_) => None,
            IpOwner::Many(owners) => Some((ip, owners)),
        })
        .collect();
    dup_ips.sort_by_key(|(ip, _)| *ip);
    for (ip, owners) in dup_ips {
        quality_issues.push(QualityIssue {
            source: "reconciler".into(),
            kind: QualityIssueKind::DuplicateIp,
            entity_id: None,
            detail: serde_json::json!({ "ip": ip, "entities": owners }),
        });
    }

    // 5. Merge services by itsm_ref, else case-insensitive name.
    let mut srecs: Vec<(usize, &str, &ServiceRecord)> = Vec::new();
    for s in &ordered {
        for sv in &s.import.services {
            srecs.push((rank(s.name), s.name, sv));
        }
    }
    let mut suf = UnionFind::new(srecs.len());
    let mut by_ref: HashMap<String, usize> = HashMap::new();
    let mut by_name: HashMap<String, Vec<usize>> = HashMap::new();
    for (i, (_, _, sv)) in srecs.iter().enumerate() {
        if let Some(r) = &sv.itsm_ref {
            let key = r.to_lowercase();
            if let Some(&j) = by_ref.get(&key) {
                suf.union(i, j);
            } else {
                by_ref.insert(key, i);
            }
        }
        by_name.entry(sv.name.to_lowercase()).or_default().push(i);
    }
    for (i, (_, _, sv)) in srecs.iter().enumerate() {
        if sv.itsm_ref.is_none() {
            for &j in &by_name[&sv.name.to_lowercase()] {
                suf.union(i, j);
            }
        }
    }
    let mut sgroups: BTreeMap<usize, Vec<usize>> = BTreeMap::new();
    for i in 0..srecs.len() {
        sgroups.entry(suf.find(i)).or_default().push(i);
    }
    let mut service_of: HashMap<(&str, &str), String> = HashMap::new();
    let mut services: Vec<(String, Vec<usize>)> = Vec::new();
    for mut members in sgroups.into_values() {
        members.sort_by_key(|i| (srecs[*i].0, srecs[*i].1, &srecs[*i].2.id));
        let first = &srecs[members[0]];
        let id = qualified(first.1, &first.2.id);
        for &i in &members {
            service_of.insert((srecs[i].1, srecs[i].2.id.as_str()), id.clone());
        }
        services.push((id, members));
    }
    for (id, members) in &services {
        let first_some = |get: &dyn Fn(&ServiceRecord) -> Option<String>| members.iter().find_map(|&i| get(srecs[i].2).map(|v| (v, srecs[i].1.to_owned())));
        let parent = members
            .iter()
            .find_map(|&i| {
                let (_, source, sv) = srecs[i];
                sv.parent_id.as_deref().and_then(|p| service_of.get(&(source, p))).cloned()
            })
            .filter(|p| p != id);
        let org_path = members.iter().find_map(|&i| (!srecs[i].2.org_path.is_empty()).then(|| srecs[i].2.org_path.clone())).unwrap_or_default();
        let mut attrs = BTreeMap::new();
        for &i in members {
            for (k, v) in &srecs[i].2.attrs {
                attrs.entry(k.clone()).or_insert_with(|| v.clone());
            }
        }
        let grp = first_some(&|s| s.grp.clone());
        rows.services.insert(
            id.clone(),
            ServiceRow {
                name: srecs[members[0]].2.name.clone(),
                criticality: members.iter().find_map(|&i| srecs[i].2.criticality),
                hours: first_some(&|s| s.hours.clone()).map(|v| v.0),
                owner_group: grp.as_ref().map(|g| g.0.clone()),
                owner_group_source: grp.map(|g| g.1),
                itsm_ref: first_some(&|s| s.itsm_ref.clone()).map(|v| v.0),
                parent_id: parent,
                org_path,
                attrs,
            },
        );
        for &i in members {
            let sv = srecs[i].2;
            rows.service_aliases.insert((sv.name.to_lowercase(), id.clone()));
            if let Some(r) = &sv.itsm_ref {
                rows.service_aliases.insert((r.to_lowercase(), id.clone()));
            }
        }
    }
    for s in &ordered {
        for a in &s.import.service_aliases {
            if let Some(id) = service_of.get(&(s.name, a.service_id.as_str())) {
                rows.service_aliases.insert((a.alias.to_lowercase(), id.clone()));
            }
        }
    }

    // Ancestor inheritance & cycle rejection.
    let service_ids: Vec<String> = rows.services.keys().cloned().collect();
    for id in &service_ids {
        let mut seen = BTreeSet::from([id.clone()]);
        let mut at = rows.services[id].parent_id.clone();
        let mut inherited = rows.services[id].clone();
        while let Some(p) = at {
            if !seen.insert(p.clone()) {
                return Err(MergeError::Cycle(rows.services[id].name.clone()));
            }
            let Some(parent) = rows.services.get(&p) else { break };
            inherited.criticality = inherited.criticality.or(parent.criticality);
            if inherited.hours.is_none() {
                inherited.hours.clone_from(&parent.hours);
            }
            if inherited.owner_group.is_none() {
                inherited.owner_group.clone_from(&parent.owner_group);
                inherited.owner_group_source.clone_from(&parent.owner_group_source);
            }
            if inherited.org_path.is_empty() {
                inherited.org_path.clone_from(&parent.org_path);
            }
            for (k, v) in &parent.attrs {
                inherited.attrs.entry(k.clone()).or_insert_with(|| v.clone());
            }
            at = parent.parent_id.clone();
        }
        rows.services.insert(id.clone(), inherited);
    }

    // 6. Edges, entity-service links, and maintenance windows.
    for s in &ordered {
        for edge in &s.import.edges {
            let from = record_entity.get(&(s.name, edge.from_id.as_str())).copied();
            let to = record_entity.get(&(s.name, edge.to_id.as_str())).copied();
            if let (Some(f), Some(t)) = (from, to) {
                rows.edges.insert(EdgeRow {
                    from_id: f.to_owned(),
                    to_id: t.to_owned(),
                    kind: edge.kind.clone(),
                    source: s.name.to_owned(),
                    attrs: edge.attrs.clone(),
                });
            } else {
                report.entry(s.name.to_owned()).or_default().orphan_edges += 1;
                quality_issues.push(QualityIssue {
                    source: s.name.to_owned(),
                    kind: QualityIssueKind::OrphanEdge,
                    entity_id: from.map(str::to_owned),
                    detail: serde_json::json!({ "from_ref": edge.from_id, "to_ref": edge.to_id, "kind": edge.kind }),
                });
            }
        }
        for link in &s.import.entity_services {
            if let (Some(entity), Some(service)) = (record_entity.get(&(s.name, link.entity_id.as_str())), service_of.get(&(s.name, link.service_id.as_str())))
            {
                rows.entity_services.insert(((*entity).to_owned(), service.clone()));
            }
        }
        for m in &s.import.maintenance {
            let (entity_id, service_id, rec_ref) = match (&m.entity_id, &m.service_id) {
                (Some(e), None) => (record_entity.get(&(s.name, e.as_str())).map(|x| (*x).to_owned()), None, e),
                (None, Some(sv)) => (None, service_of.get(&(s.name, sv.as_str())).cloned(), sv),
                _ => continue,
            };
            if entity_id.is_none() && service_id.is_none() {
                continue;
            }
            let id = maintenance_id(s.name, rec_ref, m.starts_at_micros);
            rows.maintenance.insert(
                id,
                MaintenanceRow { entity_id, service_id, starts_at_micros: m.starts_at_micros, ends_at_micros: m.ends_at_micros, reason: m.reason.clone() },
            );
        }
    }

    rows.quality_issues = quality_issues;
    Ok(MergedSnapshot { rows, records, report })
}

fn identity_kind_pos(k: &str) -> Option<usize> {
    match k {
        "fqdn" => Some(0),
        "host" => Some(1),
        "ip" => Some(2),
        "serial" => Some(3),
        "vm-uuid" => Some(4),
        "ref" => Some(5),
        _ => None,
    }
}

fn collect_json_drift(prefix: &str, desired: &serde_json::Value, actual: &serde_json::Value, out: &mut Vec<(String, serde_json::Value, serde_json::Value)>) {
    match (desired, actual) {
        (serde_json::Value::Object(d_map), serde_json::Value::Object(a_map)) => {
            for (k, d_val) in d_map {
                let path = if prefix.is_empty() { k.clone() } else { format!("{prefix}.{k}") };
                match a_map.get(k) {
                    Some(a_val) => collect_json_drift(&path, d_val, a_val, out),
                    None => out.push((path, d_val.clone(), serde_json::Value::Null)),
                }
            }
        }
        _ if desired != actual => {
            let path = if prefix.is_empty() { "$".to_owned() } else { prefix.to_owned() };
            out.push((path, desired.clone(), actual.clone()));
        }
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;

    use super::*;
    use crate::records::{AliasRecord, EdgeRecord, EntityServiceRecord};

    fn mk_entity(id: &str, name: &str, class: &str) -> EntityRecord {
        let mut e = EntityRecord::new(id, name);
        e.class = Some(class.into());
        e
    }

    #[test]
    fn merges_by_fqdn_tracks_provenance_and_detects_drift() {
        let mut cmdb = Import::default();
        let mut e1 = mk_entity("ci-100", "web01.example.internal", "cmdb_ci_linux_server");
        e1.grp = Some("platform-ops".into());
        e1.org_path = vec!["prod".into(), "core".into(), "web".into()];
        e1.attrs.insert("env".into(), "prod".into());
        cmdb.entities.push(e1);
        cmdb.aliases.push(AliasRecord { entity_id: "ci-100".into(), alias: "web01.example.internal".into(), kind: "fqdn".into() });

        let mut aap = Import::default();
        let mut e2 = mk_entity("vm-web01", "web01", "virtual_machine");
        e2.attrs.insert("cpu".into(), "4".into());
        e2.attrs.insert("env".into(), "staging".into());
        e2.desired_spec = Some(serde_json::json!({ "memory_gb": 16, "os": "rhel9" }));
        e2.actual_result = Some(serde_json::json!({ "memory_gb": 8, "os": "rhel9" }));
        aap.entities.push(e2);
        aap.aliases.push(AliasRecord { entity_id: "vm-web01".into(), alias: "web01.example.internal".into(), kind: "fqdn".into() });
        aap.aliases.push(AliasRecord { entity_id: "vm-web01".into(), alias: "10.10.0.5".into(), kind: "ip".into() });

        let model = ReconcileModel::default();
        let prec = vec!["cmdb".into(), "aap".into()];
        let merged = merge(
            &[SourceImport { name: "cmdb", kind: "servicenow", import: &cmdb }, SourceImport { name: "aap", kind: "aap", import: &aap }],
            &model,
            &prec,
            &HashMap::new(),
        )
        .unwrap();

        assert_eq!(merged.rows.entities.len(), 1);
        let (id, ent) = merged.rows.entities.iter().next().unwrap();
        assert_eq!(id, "cmdb/ci-100");
        assert_eq!(ent.class, "host");
        assert_eq!(ent.attrs["env"], "prod");
        assert_eq!(ent.attrs["cpu"], "4");
        assert_eq!(ent.provenance["attr.env"], "cmdb");
        assert_eq!(ent.provenance["attr.cpu"], "aap");
        assert_eq!(merged.rows.drifts.len(), 1);
        assert_eq!(merged.rows.drifts[0].field_path, "memory_gb");
    }

    #[test]
    fn splits_intra_source_ambiguous_merges_and_preserves_prior_ids() {
        let mut s1 = Import::default();
        s1.entities.push(mk_entity("a", "host-a", "host"));
        s1.entities.push(mk_entity("b", "host-b", "host"));
        s1.aliases.push(AliasRecord { entity_id: "a".into(), alias: "dup.example.internal".into(), kind: "fqdn".into() });
        s1.aliases.push(AliasRecord { entity_id: "b".into(), alias: "dup.example.internal".into(), kind: "fqdn".into() });

        let mut s2 = Import::default();
        s2.entities.push(mk_entity("x", "host-x", "vm"));
        s2.aliases.push(AliasRecord { entity_id: "x".into(), alias: "dup.example.internal".into(), kind: "fqdn".into() });

        let prior = HashMap::from([(("s1".into(), "a".into()), "legacy/keep-me".into())]);
        let merged = merge(
            &[SourceImport { name: "s1", kind: "sql", import: &s1 }, SourceImport { name: "s2", kind: "aap", import: &s2 }],
            &ReconcileModel::default(),
            &["s1".into(), "s2".into()],
            &prior,
        )
        .unwrap();

        assert_eq!(merged.rows.entities.len(), 3);
        assert!(merged.rows.entities.contains_key("legacy/keep-me"));
        assert!(!merged.report["s1"].ambiguous.is_empty());
    }

    #[test]
    fn rejects_service_cycles_and_resolves_edges_and_duplicate_ips() {
        let mut imp = Import::default();
        imp.entities.push(mk_entity("vm-1", "vm-1", "vm"));
        imp.entities.push(mk_entity("hv-1", "hv-1", "hypervisor"));
        imp.aliases.push(AliasRecord { entity_id: "vm-1".into(), alias: "10.0.0.1".into(), kind: "ip".into() });
        imp.aliases.push(AliasRecord { entity_id: "hv-1".into(), alias: "10.0.0.1".into(), kind: "ip".into() });
        imp.edges.push(EdgeRecord { from_id: "vm-1".into(), to_id: "hv-1".into(), kind: "runs_on".into(), attrs: BTreeMap::new() });
        imp.edges.push(EdgeRecord { from_id: "vm-1".into(), to_id: "missing".into(), kind: "depends_on".into(), attrs: BTreeMap::new() });
        imp.services.push(ServiceRecord {
            id: "svc-parent".into(),
            name: "Core".into(),
            criticality: Some(4),
            hours: Some("24x7".into()),
            grp: Some("core-ops".into()),
            itsm_ref: None,
            parent_id: None,
            org_path: vec!["prod".into(), "finance".into()],
            attrs: BTreeMap::new(),
        });
        imp.services.push(ServiceRecord {
            id: "svc-child".into(),
            name: "Billing".into(),
            criticality: None,
            hours: None,
            grp: None,
            itsm_ref: None,
            parent_id: Some("svc-parent".into()),
            org_path: Vec::new(),
            attrs: BTreeMap::new(),
        });
        imp.entity_services.push(EntityServiceRecord { entity_id: "vm-1".into(), service_id: "svc-child".into() });

        let merged = merge(&[SourceImport { name: "src", kind: "sql", import: &imp }], &ReconcileModel::default(), &["src".into()], &HashMap::new()).unwrap();

        assert_eq!(merged.rows.edges.len(), 1);
        assert_eq!(merged.report["src"].orphan_edges, 1);
        assert_eq!(merged.rows.services["src/svc-child"].criticality, Some(4));
        assert_eq!(merged.rows.services["src/svc-child"].org_path, vec!["prod", "finance"]);
        assert!(merged.rows.quality_issues.iter().any(|q| q.kind == QualityIssueKind::DuplicateIp));

        // Cycle must error.
        imp.services[0].parent_id = Some("svc-child".into());
        let err = merge(&[SourceImport { name: "src", kind: "sql", import: &imp }], &ReconcileModel::default(), &["src".into()], &HashMap::new()).unwrap_err();
        assert!(matches!(err, MergeError::Cycle(_)));
    }

    #[test]
    fn blast_guards_reject_min_max_and_excessive_turnover() {
        let guards = BlastGuards { min_entities: 10, max_entities: Some(100), max_change_pct: Some(0.20) };
        assert!(evaluate_snapshot_guards(5, Some(50), &guards).is_err());
        assert!(evaluate_snapshot_guards(101, Some(50), &guards).is_err());
        assert!(evaluate_snapshot_guards(30, Some(50), &guards).is_err());
        assert!(evaluate_snapshot_guards(45, Some(50), &guards).is_ok());
    }

    proptest! {
        #[test]
        fn merge_is_independent_of_source_slice_order(
            a_fqdns in proptest::collection::vec("[a-z]{1,4}\\.example\\.internal", 1..6),
            b_fqdns in proptest::collection::vec("[a-z]{1,4}\\.example\\.internal", 1..6),
        ) {
            let mut imp_a = Import::default();
            for (idx, fqdn) in a_fqdns.iter().enumerate() {
                let id = format!("a-{idx}");
                imp_a.entities.push(mk_entity(&id, fqdn, "host"));
                imp_a.aliases.push(AliasRecord { entity_id: id, alias: fqdn.clone(), kind: "fqdn".into() });
            }
            let mut imp_b = Import::default();
            for (idx, fqdn) in b_fqdns.iter().enumerate() {
                let id = format!("b-{idx}");
                imp_b.entities.push(mk_entity(&id, fqdn, "vm"));
                imp_b.aliases.push(AliasRecord { entity_id: id, alias: fqdn.clone(), kind: "fqdn".into() });
            }
            let prec = vec!["a".into(), "b".into()];
            let model = ReconcileModel::default();
            let ab = merge(
                &[
                    SourceImport { name: "a", kind: "sql", import: &imp_a },
                    SourceImport { name: "b", kind: "aap", import: &imp_b },
                ],
                &model,
                &prec,
                &HashMap::new(),
            ).unwrap();
            let ba = merge(
                &[
                    SourceImport { name: "b", kind: "aap", import: &imp_b },
                    SourceImport { name: "a", kind: "sql", import: &imp_a },
                ],
                &model,
                &prec,
                &HashMap::new(),
            ).unwrap();
            prop_assert_eq!(ab.rows.entities, ba.rows.entities);
            prop_assert_eq!(ab.rows.aliases, ba.rows.aliases);
        }
    }
}
