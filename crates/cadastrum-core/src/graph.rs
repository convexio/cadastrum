//! Pure deterministic topology graph queries and probable root-cause ranking
//! over a reconciled [`SnapshotRows`].

use std::collections::{BTreeSet, HashMap, HashSet, VecDeque};

use serde::{Deserialize, Serialize};

use crate::merge::{EdgeRow, SnapshotRows};

/// Impact blast radius computed from a seed entity.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct BlastRadius {
    pub root_entity_id: String,
    pub affected_entities: Vec<String>,
    pub affected_services: Vec<String>,
    pub affected_org_paths: Vec<Vec<String>>,
}

/// Candidate upstream root-cause entity ranked by causal coverage of an affected set.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProbableCause {
    pub entity_id: String,
    pub covered_entities: usize,
    pub max_distance: usize,
}

/// Multi-hop neighborhood subgraph centered on a seed entity.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SubgraphNode {
    pub entity_id: String,
    /// Signed hop relative to the root (`0` = root, negative = inbound dependents, positive = outbound dependencies).
    pub hop: i32,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct TopologySubgraph {
    pub root_entity_id: String,
    pub depth: usize,
    pub nodes: Vec<SubgraphNode>,
    pub truncated: bool,
}

/// Adjacency index over a reconciled snapshot's directed edges and service links.
#[derive(Clone, Debug, Default)]
pub struct TopologyGraph {
    /// `from -> [(to, kind)]` (e.g. VM `runs_on` Hypervisor, App `depends_on` DB).
    outbound: HashMap<String, Vec<(String, String)>>,
    /// `to -> [(from, kind)]` (dependents impacted when `to` degrades).
    inbound: HashMap<String, Vec<(String, String)>>,
    /// `entity_id -> service_ids`.
    entity_services: HashMap<String, BTreeSet<String>>,
    /// `entity_id -> org_path`.
    org_paths: HashMap<String, Vec<String>>,
}

impl TopologyGraph {
    pub fn from_snapshot(rows: &SnapshotRows) -> Self {
        let mut g = Self {
            outbound: HashMap::with_capacity(rows.edges.len()),
            inbound: HashMap::with_capacity(rows.edges.len()),
            entity_services: HashMap::with_capacity(rows.entity_services.len()),
            org_paths: HashMap::with_capacity(rows.entities.len()),
        };
        for (id, ent) in &rows.entities {
            if !ent.org_path.is_empty() {
                g.org_paths.insert(id.clone(), ent.org_path.clone());
            }
        }
        for EdgeRow { from_id, to_id, kind, .. } in &rows.edges {
            g.outbound.entry(from_id.clone()).or_default().push((to_id.clone(), kind.clone()));
            g.inbound.entry(to_id.clone()).or_default().push((from_id.clone(), kind.clone()));
        }
        for (entity_id, service_id) in &rows.entity_services {
            g.entity_services.entry(entity_id.clone()).or_default().insert(service_id.clone());
        }
        g
    }

    /// Returns all directly or transitively connected neighbors (undirected) up to `max_depth`.
    pub fn neighbors(&self, seed: &str, max_depth: usize) -> Vec<String> {
        let mut visited: HashSet<&str> = HashSet::from([seed]);
        let mut queue: VecDeque<(&str, usize)> = VecDeque::from([(seed, 0usize)]);
        let mut result = Vec::new();
        while let Some((node, depth)) = queue.pop_front() {
            if depth >= max_depth {
                continue;
            }
            for (next, _) in self.outbound.get(node).into_iter().flatten().chain(self.inbound.get(node).into_iter().flatten()) {
                if visited.insert(next.as_str()) {
                    result.push(next.clone());
                    queue.push_back((next.as_str(), depth + 1));
                }
            }
        }
        result.sort();
        result
    }

    /// Extracts a bounded multi-hop neighborhood subgraph centered on `seed`.
    ///
    /// Outbound dependencies (`seed -> target`) receive positive hops (`+1`, `+2`, ...),
    /// while inbound dependents (`source -> seed`) receive negative hops (`-1`, `-2`, ...),
    /// producing natural left-to-right column ranks for layered topology rendering.
    pub fn subgraph(&self, seed: &str, max_depth: usize, max_nodes: usize) -> TopologySubgraph {
        let cap = max_nodes.max(1);
        let mut hops: HashMap<&str, i32> = HashMap::from([(seed, 0)]);
        let mut truncated = false;

        // BFS outbound dependencies (positive hops).
        let mut out_q: VecDeque<(&str, usize)> = VecDeque::from([(seed, 0usize)]);
        while let Some((node, d)) = out_q.pop_front() {
            if d >= max_depth {
                continue;
            }
            if let Some(nexts) = self.outbound.get(node) {
                for (next, _) in nexts {
                    if !hops.contains_key(next.as_str()) {
                        if hops.len() >= cap {
                            truncated = true;
                            break;
                        }
                        hops.insert(next.as_str(), (d + 1) as i32);
                        out_q.push_back((next.as_str(), d + 1));
                    }
                }
            }
        }

        // BFS inbound dependents (negative hops).
        let mut in_q: VecDeque<(&str, usize)> = VecDeque::from([(seed, 0usize)]);
        while let Some((node, d)) = in_q.pop_front() {
            if d >= max_depth {
                continue;
            }
            if let Some(prevs) = self.inbound.get(node) {
                for (prev, _) in prevs {
                    if !hops.contains_key(prev.as_str()) {
                        if hops.len() >= cap {
                            truncated = true;
                            break;
                        }
                        hops.insert(prev.as_str(), -((d + 1) as i32));
                        in_q.push_back((prev.as_str(), d + 1));
                    }
                }
            }
        }

        let mut nodes: Vec<SubgraphNode> = hops.into_iter().map(|(entity_id, hop)| SubgraphNode { entity_id: entity_id.to_owned(), hop }).collect();
        nodes.sort_by(|a, b| a.hop.cmp(&b.hop).then_with(|| a.entity_id.cmp(&b.entity_id)));
        TopologySubgraph { root_entity_id: seed.to_owned(), depth: max_depth, nodes, truncated }
    }

    /// Computes downstream blast radius: all entities that depend on or run on `root` (following inbound edges).
    pub fn blast_radius(&self, root: &str, max_depth: usize) -> BlastRadius {
        let mut visited: HashSet<&str> = HashSet::from([root]);
        let mut queue: VecDeque<(&str, usize)> = VecDeque::from([(root, 0usize)]);
        while let Some((node, depth)) = queue.pop_front() {
            if depth >= max_depth {
                continue;
            }
            if let Some(dependents) = self.inbound.get(node) {
                for (dep, _) in dependents {
                    if visited.insert(dep.as_str()) {
                        queue.push_back((dep.as_str(), depth + 1));
                    }
                }
            }
        }
        let mut affected_services = BTreeSet::new();
        let mut affected_orgs = BTreeSet::new();
        for &ent in &visited {
            if let Some(svcs) = self.entity_services.get(ent) {
                affected_services.extend(svcs.iter().cloned());
            }
            if let Some(org) = self.org_paths.get(ent) {
                affected_orgs.insert(org.clone());
            }
        }
        visited.remove(root);
        let mut affected_entities: Vec<String> = visited.into_iter().map(str::to_owned).collect();
        affected_entities.sort();
        BlastRadius {
            root_entity_id: root.to_owned(),
            affected_entities,
            affected_services: affected_services.into_iter().collect(),
            affected_org_paths: affected_orgs.into_iter().collect(),
        }
    }

    /// Ranks candidate upstream root-cause entities for a set of simultaneously alerting entities.
    ///
    /// An upstream entity `u` covers affected entity `a` if `a` can reach `u` via outbound
    /// dependency edges (`runs_on`, `depends_on`, `belongs_to`, `routes_to`) within `max_depth`.
    pub fn probable_root_causes(&self, affected: &[String], max_depth: usize) -> Vec<ProbableCause> {
        let mut coverage: HashMap<&str, (usize, usize)> = HashMap::new();
        for start in affected {
            let mut visited: HashMap<&str, usize> = HashMap::from([(start.as_str(), 0usize)]);
            let mut queue: VecDeque<(&str, usize)> = VecDeque::from([(start.as_str(), 0usize)]);
            while let Some((node, depth)) = queue.pop_front() {
                if depth >= max_depth {
                    continue;
                }
                if let Some(upstreams) = self.outbound.get(node) {
                    for (up, _) in upstreams {
                        if !visited.contains_key(up.as_str()) {
                            visited.insert(up.as_str(), depth + 1);
                            queue.push_back((up.as_str(), depth + 1));
                        }
                    }
                }
            }
            for (candidate, dist) in visited {
                let entry = coverage.entry(candidate).or_insert((0, 0));
                entry.0 += 1;
                entry.1 = entry.1.max(dist);
            }
        }
        let mut ranked: Vec<ProbableCause> = coverage
            .into_iter()
            .map(|(entity_id, (covered_entities, max_distance))| ProbableCause { entity_id: entity_id.to_owned(), covered_entities, max_distance })
            .collect();
        ranked.sort_by(|a, b| {
            b.covered_entities.cmp(&a.covered_entities).then_with(|| a.max_distance.cmp(&b.max_distance)).then_with(|| a.entity_id.cmp(&b.entity_id))
        });
        ranked
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use super::*;
    use crate::merge::{EntityRow, SnapshotRows};
    use crate::records::EntityState;

    fn ent(name: &str, org: &[&str]) -> EntityRow {
        EntityRow {
            name: name.into(),
            class: "host".into(),
            source_type: None,
            subtype: None,
            state: EntityState::Present,
            owner_group: None,
            owner_group_source: None,
            org_path: org.iter().map(|s| (*s).to_owned()).collect(),
            attrs: BTreeMap::new(),
            provenance: BTreeMap::new(),
        }
    }

    #[test]
    fn computes_blast_radius_and_probable_root_cause() {
        let mut rows = SnapshotRows::default();
        rows.entities.insert("hv-1".into(), ent("hv-1", &["prod", "infra"]));
        rows.entities.insert("vm-1".into(), ent("vm-1", &["prod", "payments"]));
        rows.entities.insert("vm-2".into(), ent("vm-2", &["prod", "billing"]));
        rows.edges.insert(EdgeRow { from_id: "vm-1".into(), to_id: "hv-1".into(), kind: "runs_on".into(), source: "vc".into(), attrs: BTreeMap::new() });
        rows.edges.insert(EdgeRow { from_id: "vm-2".into(), to_id: "hv-1".into(), kind: "runs_on".into(), source: "vc".into(), attrs: BTreeMap::new() });
        rows.entity_services.insert(("vm-1".into(), "svc/payments".into()));
        rows.entity_services.insert(("vm-2".into(), "svc/billing".into()));

        let graph = TopologyGraph::from_snapshot(&rows);
        let br = graph.blast_radius("hv-1", 3);
        assert_eq!(br.affected_entities, vec!["vm-1", "vm-2"]);
        assert_eq!(br.affected_services, vec!["svc/billing", "svc/payments"]);

        let causes = graph.probable_root_causes(&["vm-1".into(), "vm-2".into()], 3);
        assert_eq!(causes[0].entity_id, "hv-1");
        assert_eq!(causes[0].covered_entities, 2);

        let sg = graph.subgraph("vm-1", 2, 50);
        assert_eq!(sg.root_entity_id, "vm-1");
        assert!(!sg.truncated);
        assert!(sg.nodes.iter().any(|n| n.entity_id == "vm-1" && n.hop == 0));
        assert!(sg.nodes.iter().any(|n| n.entity_id == "hv-1" && n.hop == 1));
    }
}
