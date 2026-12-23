//! ReconcileModel and blast-radius guard configuration.

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};

use crate::classes::{DEFAULT_MERGE_KINDS, DEFAULT_PLACEHOLDERS};

/// Multi-source reconciliation policy (1:1 compatible with Excubio `InventoryModel`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReconcileModel {
    /// Ordered list of source names from highest to lowest precedence.
    #[serde(default)]
    pub precedence: Vec<String>,
    /// Identity alias kinds that merge records across sources.
    #[serde(default = "default_merge_set")]
    pub merge: BTreeSet<String>,
    /// Lower-cased, trimmed values rejected as non-identifying placeholders.
    #[serde(default = "default_placeholders_set")]
    pub placeholders: BTreeSet<String>,
    /// Per-attribute source precedence overrides (keys like `"name"`, `"class"`,
    /// `"group"`, `"org_path"`, or `"attr.<key>"`).
    #[serde(default)]
    pub attributes: BTreeMap<String, Vec<String>>,
    /// Per-source custom class mappings (`source_name -> source_class -> canonical_class`).
    #[serde(default)]
    pub classes: BTreeMap<String, BTreeMap<String, String>>,
}

fn default_merge_set() -> BTreeSet<String> {
    DEFAULT_MERGE_KINDS.iter().map(|k| (*k).to_owned()).collect()
}

fn default_placeholders_set() -> BTreeSet<String> {
    DEFAULT_PLACEHOLDERS.iter().map(|p| (*p).to_owned()).collect()
}

impl Default for ReconcileModel {
    fn default() -> Self {
        Self {
            precedence: Vec::new(),
            merge: default_merge_set(),
            placeholders: default_placeholders_set(),
            attributes: BTreeMap::new(),
            classes: BTreeMap::new(),
        }
    }
}

impl ReconcileModel {
    /// Returns true if `value` is a placeholder and must never identify or alias an entity.
    pub fn is_placeholder(&self, value: &str) -> bool {
        let trimmed = value.trim();
        if trimmed.bytes().all(|b| !b.is_ascii_uppercase() && b.is_ascii()) {
            self.placeholders.contains(trimmed)
        } else {
            self.placeholders.contains(&trimmed.to_lowercase())
        }
    }

    /// Fast-path placeholder check for an already trimmed, lower-cased string.
    pub fn is_placeholder_normalized(&self, normalized: &str) -> bool {
        self.placeholders.contains(normalized)
    }

    /// Extends built-in placeholders with additional trimmed, lower-cased entries.
    pub fn with_extra_placeholders<I, S>(mut self, extra: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: AsRef<str>,
    {
        for item in extra {
            self.placeholders.insert(item.as_ref().trim().to_lowercase());
        }
        self
    }
}

/// Fail-closed blast-radius guards evaluated before accepting an import or activating a snapshot.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct BlastGuards {
    /// Minimum required entities (0 disables the lower bound).
    #[serde(default)]
    pub min_entities: u64,
    /// Maximum permitted entities (`None` uses the server default).
    #[serde(default)]
    pub max_entities: Option<u64>,
    /// Maximum allowed fractional entity turnover vs. the previous accepted count (`0.0..=1.0`).
    /// For example `0.25` rejects a run that adds/removes more than 25% of entities.
    #[serde(default)]
    pub max_change_pct: Option<f64>,
}

impl Default for BlastGuards {
    fn default() -> Self {
        Self { min_entities: 0, max_entities: Some(500_000), max_change_pct: None }
    }
}
