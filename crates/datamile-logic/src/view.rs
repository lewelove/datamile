//! The View query: one predicate, one sequence, optional split buckets, and
//! optional branch trees over the one universe `U`.
//!
//! A View runs no Lua. The engine evaluates the predicate to one bitmap, walks
//! the sequence, and keeps the uids in the predicate. The target order is the
//! sequence order. Branches project each Entity's Lock into a tree keyed by
//! Media type and Entity id. Buckets nest in the requested facet order.

use std::collections::BTreeMap;

use anyhow::{Result, bail};
use datamile_lock::{Locator, Step, Steps, parse_locator};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use crate::engine::{EntityRecord, LogicEngine};
use crate::predicate::{
    FacetLeaf, PredicateExpr, Sequence, Split, field_path, json_type,
};

/// One branch list: a list of `Steps` paths inside the Entity.
pub type BranchList = Vec<Steps>;

/// The branches of a View request: one branch list per Media type.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Branches(BTreeMap<String, BranchList>);

impl Branches {
    fn get(&self, media: &str) -> Option<&BranchList> {
        self.0.get(media)
    }
}

/// One View request over the one universe `U`.
///
/// An omitted `predicate` means `true`, and an omitted `sequence` means the
/// builtin identity sequence over `(media_type, id)`.
#[derive(Clone, Debug, Default)]
pub struct ViewRequest {
    pub predicate: PredicateExpr,
    pub sequence: Sequence,
    pub split: Option<Split>,
    pub branches: Option<Branches>,
}

/// One target reference: the Media type and the Entity id.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ViewTarget {
    pub media: String,
    pub id: String,
}

/// One bucket: a Facet name, one facet value, its member targets, and the
/// nested buckets for the next split level.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct ViewBucket {
    pub facet: String,
    pub value: String,
    pub targets: Vec<ViewTarget>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub buckets: Option<Vec<ViewBucket>>,
}

/// Projected trees keyed by Media type and Entity id.
pub type ViewTrees = BTreeMap<String, BTreeMap<String, Value>>;

/// One View response: the ordered targets and, when requested, their trees and
/// buckets.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct ViewResponse {
    pub targets: Vec<ViewTarget>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub trees: Option<ViewTrees>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub buckets: Option<Vec<ViewBucket>>,
}

/// Why one View request failed.
#[derive(Debug)]
pub enum ViewError {
    /// The request names an unknown unit, Media type, or facet, or its shape
    /// does not match the predicate, sequence, split, or branches grammar.
    Invalid(String),
    /// A stored Lock could not be read for a tree projection.
    CorruptLock {
        media: String,
        id: String,
        message: String,
    },
}

impl ViewError {
    fn invalid(error: &anyhow::Error) -> Self {
        Self::Invalid(format!("{error:#}"))
    }
}

impl std::fmt::Display for ViewError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Invalid(message) => formatter.write_str(message),
            Self::CorruptLock { media, id, message } => write!(
                formatter,
                "stored lock for ('{media}', '{id}') is unreadable: {message}"
            ),
        }
    }
}

impl std::error::Error for ViewError {}

fn request_object(value: &Value) -> Result<&Map<String, Value>> {
    let Value::Object(map) = value else {
        bail!("request body: expected an object, got {}", json_type(value));
    };
    Ok(map)
}

fn reject_unknown_top_level_keys(map: &Map<String, Value>) -> Result<()> {
    let mut unknown: Vec<&String> = map
        .keys()
        .filter(|key| {
            !matches!(
                key.as_str(),
                "predicate" | "sequence" | "split" | "branches"
            )
        })
        .collect();
    unknown.sort_by(|left, right| left.as_bytes().cmp(right.as_bytes()));
    if let Some(key) = unknown.first() {
        bail!("unknown field `{key}`");
    }
    Ok(())
}

fn parse_map_field<T: DeserializeOwned>(
    map: &Map<String, Value>,
    field: &str,
) -> Result<Option<T>> {
    let Some(value) = map.get(field) else {
        return Ok(None);
    };
    T::deserialize(value).map(Some).map_err(anyhow::Error::from)
}

fn sorted_branch_entries(map: &Map<String, Value>) -> Vec<(&String, &Value)> {
    let mut entries: Vec<(&String, &Value)> = map.iter().collect();
    entries.sort_by(|left, right| left.0.as_bytes().cmp(right.0.as_bytes()));
    entries
}

fn parse_branch_list(items: &[Value], field: &str) -> Result<BranchList> {
    let mut list = Vec::with_capacity(items.len());
    for (index, item) in items.iter().enumerate() {
        let path = format!("{field}[{index}]");
        list.push(parse_steps(item, &path)?);
    }
    Ok(list)
}

fn parse_steps(value: &Value, field: &str) -> Result<Steps> {
    let Value::Array(items) = value else {
        bail!(
            "{field}: expected a list of steps, got {}",
            json_type(value)
        );
    };

    let mut steps = Vec::with_capacity(items.len());
    for (index, item) in items.iter().enumerate() {
        let path = format!("{field}[{index}]");
        match item {
            Value::String(key) => steps.push(Step::Key(key.clone())),
            Value::Number(number) => {
                let Some(value) = number.as_u64() else {
                    bail!("{path}: expected a positive index, got {number}");
                };
                let Ok(value) = usize::try_from(value) else {
                    bail!("{path}: index {value} is too large");
                };
                steps.push(Step::Index(value));
            }
            other => bail!(
                "{path}: expected a string key or a number index, got {}",
                json_type(other)
            ),
        }
    }

    parse_locator(Locator::Steps(steps.clone()))
        .map_err(|error| anyhow::anyhow!("{field}: {error}"))?;

    if matches!(steps.first(), Some(Step::Index(_))) {
        bail!("{field}: a branch must start with a key inside the entity");
    }

    Ok(steps)
}

impl LogicEngine {
    /// Parses one View request from JSON and checks every field against the
    /// manifest in the documented order.
    pub fn parse_view_request(
        &self,
        value: &Value,
    ) -> std::result::Result<ViewRequest, ViewError> {
        let map = request_object(value).map_err(|error| ViewError::invalid(&error))?;
        reject_unknown_top_level_keys(map).map_err(|error| ViewError::invalid(&error))?;

        let predicate = parse_map_field(map, "predicate")
            .map_err(|error| ViewError::invalid(&error))?;
        let predicate = predicate.unwrap_or_default();
        self.validate_predicate(&predicate)
            .map_err(|error| ViewError::invalid(&error))?;

        let sequence = parse_map_field(map, "sequence")
            .map_err(|error| ViewError::invalid(&error))?;
        let sequence = sequence.unwrap_or_default();
        self.validate_sequence(&sequence)
            .map_err(|error| ViewError::invalid(&error))?;

        let split =
            parse_map_field(map, "split").map_err(|error| ViewError::invalid(&error))?;
        if let Some(split) = &split {
            self.validate_split(split)?;
        }

        let branches = match map.get("branches") {
            Some(value) => Some(self.parse_branches_checked(value)?),
            None => None,
        };

        Ok(ViewRequest {
            predicate,
            sequence,
            split,
            branches,
        })
    }

    fn parse_branches_checked(
        &self,
        value: &Value,
    ) -> std::result::Result<Branches, ViewError> {
        let Value::Object(map) = value else {
            return Err(ViewError::Invalid(format!(
                "branches: expected an object, got {}",
                json_type(value)
            )));
        };
        let mut branches = BTreeMap::new();
        for (media, paths) in sorted_branch_entries(map) {
            let field = field_path("branches", media);
            self.ensure_declared_branch_media(media)?;
            let Value::Array(items) = paths else {
                return Err(ViewError::Invalid(format!(
                    "{field}: expected a list of steps lists, got {}",
                    json_type(paths)
                )));
            };
            let list = parse_branch_list(items, &field)
                .map_err(|error| ViewError::invalid(&error))?;
            branches.insert(media.clone(), list);
        }
        Ok(Branches(branches))
    }

    /// Evaluates one View over the one universe `U`.
    ///
    /// Every name and shape is checked before any Entity is read, so a bad
    /// request fails the same way for an empty index and a full one.
    pub fn view(
        &self,
        request: &ViewRequest,
    ) -> std::result::Result<ViewResponse, ViewError> {
        let set = self
            .evaluate_predicate(&request.predicate)
            .map_err(|error| ViewError::invalid(&error))?;
        let sequence = self
            .sequence(&request.sequence)
            .map_err(|error| ViewError::invalid(&error))?;
        if let Some(split) = &request.split {
            self.validate_split(split)?;
        }
        if let Some(branches) = &request.branches {
            self.validate_branches(branches)?;
        }

        let selected: Vec<u32> = sequence
            .into_iter()
            .filter(|uid| set.contains(*uid))
            .collect();

        let targets: Vec<ViewTarget> =
            selected.iter().map(|&uid| self.target_for(uid)).collect();

        let trees = self.view_trees(&selected, request.branches.as_ref())?;
        let buckets = request
            .split
            .as_ref()
            .map(|split| self.view_buckets(split, &selected));

        Ok(ViewResponse {
            targets,
            trees,
            buckets,
        })
    }

    fn validate_split(&self, split: &Split) -> std::result::Result<(), ViewError> {
        for (index, leaf) in split.leaves().iter().enumerate() {
            if !self.manifest.facets.contains_key(&leaf.facet) {
                return Err(ViewError::Invalid(format!(
                    "split[{index}]: unknown facet '{}'",
                    leaf.facet
                )));
            }
        }
        Ok(())
    }

    fn validate_branches(
        &self,
        branches: &Branches,
    ) -> std::result::Result<(), ViewError> {
        for media in branches.0.keys() {
            self.ensure_declared_branch_media(media)?;
        }
        Ok(())
    }

    fn ensure_declared_branch_media(
        &self,
        media: &str,
    ) -> std::result::Result<(), ViewError> {
        if self.media_type_is_declared(media) {
            return Ok(());
        }
        Err(ViewError::Invalid(format!(
            "branches: unknown media type '{media}'"
        )))
    }

    fn target_for(&self, uid: u32) -> ViewTarget {
        let record = self
            .entities
            .get(&uid)
            .expect("a selected uid always names an indexed entity");
        ViewTarget {
            media: record.media_type.clone(),
            id: record.id.clone(),
        }
    }

    fn view_trees(
        &self,
        selected: &[u32],
        branches: Option<&Branches>,
    ) -> std::result::Result<Option<ViewTrees>, ViewError> {
        let Some(branches) = branches else {
            return Ok(None);
        };
        let mut trees: ViewTrees = BTreeMap::new();
        for &uid in selected {
            let record = self
                .entities
                .get(&uid)
                .expect("a selected uid always names an indexed entity");
            if let Some(tree) = row_tree(record, branches)? {
                trees
                    .entry(record.media_type.clone())
                    .or_default()
                    .insert(record.id.clone(), tree);
            }
        }
        Ok(Some(trees))
    }

    fn view_buckets(&self, split: &Split, selected: &[u32]) -> Vec<ViewBucket> {
        self.build_bucket_level(split.leaves(), selected)
    }

    fn build_bucket_level(
        &self,
        leaves: &[FacetLeaf],
        members: &[u32],
    ) -> Vec<ViewBucket> {
        let Some((leaf, rest)) = leaves.split_first() else {
            return Vec::new();
        };

        let mut buckets = Vec::new();
        for value in self.ordered_facet_values(&leaf.facet) {
            let matched: Vec<u32> = members
                .iter()
                .copied()
                .filter(|uid| {
                    self.evaluated_logic.get(uid).is_some_and(|eval| {
                        eval.facets.get(&leaf.facet).is_some_and(|values| {
                            values.iter().any(|item| item == &value)
                        })
                    })
                })
                .collect();
            if matched.is_empty() {
                continue;
            }

            let mut sorted = matched.clone();
            sorted.sort_by(|&a, &b| self.compare_uid_identity(a, b));
            let targets: Vec<ViewTarget> =
                sorted.iter().map(|&uid| self.target_for(uid)).collect();
            let child_buckets = if rest.is_empty() {
                None
            } else {
                Some(self.build_bucket_level(rest, &matched))
            };
            buckets.push(ViewBucket {
                facet: leaf.facet.clone(),
                value,
                targets,
                buckets: child_buckets,
            });
        }

        buckets
    }

    fn ordered_facet_values(&self, facet: &str) -> Vec<String> {
        if let Some(def) = self.manifest.facets.get(facet)
            && !def.values.is_empty()
        {
            return def.values.clone();
        }

        let mut values: Vec<String> = match self.facets_cache.get(facet) {
            Some(entries) => entries.keys().cloned().collect(),
            None => Vec::new(),
        };
        values.sort_by(|a, b| alphanumeric_sort::compare_str(a, b));
        values
    }

    fn compare_uid_identity(&self, left: u32, right: u32) -> std::cmp::Ordering {
        let left = self
            .entities
            .get(&left)
            .expect("compared uid names an indexed entity");
        let right = self
            .entities
            .get(&right)
            .expect("compared uid names an indexed entity");
        alphanumeric_sort::compare_str(&left.media_type, &right.media_type)
            .then_with(|| alphanumeric_sort::compare_str(&left.id, &right.id))
    }
}

/// Projects one row's Lock into a tree, or `None` when the branches map has no
/// entry for the row's Media type.
fn row_tree(
    record: &EntityRecord,
    branches: &Branches,
) -> std::result::Result<Option<Value>, ViewError> {
    let Some(list) = branches.get(&record.media_type) else {
        return Ok(None);
    };

    let lock: Value =
        serde_json::from_str(record.raw_json.as_ref()).map_err(|error| {
            ViewError::CorruptLock {
                media: record.media_type.clone(),
                id: record.id.clone(),
                message: error.to_string(),
            }
        })?;

    // An empty branch list has no paths, so the row keeps the full Lock
    // envelope without a thinning walk.
    if list.is_empty() {
        return Ok(Some(lock));
    }

    let Some(entity) = lock.get(&record.media_type) else {
        return Err(ViewError::CorruptLock {
            media: record.media_type.clone(),
            id: record.id.clone(),
            message: format!("the lock has no '{}' entity", record.media_type),
        });
    };

    // One empty path selects the whole entity object.
    if list.len() == 1 && list[0].is_empty() {
        return Ok(Some(entity.clone()));
    }

    let root = branch_tree(list);
    let Some(tree) = extract_tree(&root, entity) else {
        return Err(ViewError::CorruptLock {
            media: record.media_type.clone(),
            id: record.id.clone(),
            message: "the entity object does not match the branch tree".to_string(),
        });
    };
    Ok(Some(tree))
}

/// One node of the branch trie.
///
/// A leaf selects its whole value. Otherwise the children combine by shared
/// prefix, and a path that is a prefix of another sets `leaf` and wins.
#[derive(Debug, Default)]
struct BranchNode {
    leaf: bool,
    children: BTreeMap<Step, Self>,
}

impl BranchNode {
    fn insert(&mut self, steps: &[Step]) {
        if self.leaf {
            return;
        }
        let Some((first, rest)) = steps.split_first() else {
            self.leaf = true;
            self.children.clear();
            return;
        };
        self.children.entry(first.clone()).or_default().insert(rest);
    }
}

fn branch_tree(branches: &[Steps]) -> BranchNode {
    let mut root = BranchNode::default();
    for steps in branches {
        root.insert(steps);
    }
    root
}

/// Extracts the branch tree from one Entity object.
///
/// A key the Lock does not hold stays absent. An array keeps the source length
/// with `null` gaps at unselected positions.
fn extract_tree(node: &BranchNode, source: &Value) -> Option<Value> {
    if node.leaf {
        return Some(source.clone());
    }

    match source {
        Value::Object(map) => extract_object(node, map),
        Value::Array(items) => extract_array(node, items),
        _ => None,
    }
}

fn extract_object(node: &BranchNode, map: &Map<String, Value>) -> Option<Value> {
    let mut out = Map::new();
    let mut applicable = false;

    for (step, child) in &node.children {
        let Step::Key(key) = step else {
            continue;
        };
        applicable = true;
        let Some(value) = map.get(key) else {
            continue;
        };
        if let Some(extracted) = extract_tree(child, value) {
            out.insert(key.clone(), extracted);
        }
    }

    if !applicable {
        return None;
    }
    Some(Value::Object(out))
}

fn extract_array(node: &BranchNode, items: &[Value]) -> Option<Value> {
    let mut out = vec![Value::Null; items.len()];
    let mut applicable = false;

    for (step, child) in &node.children {
        let Step::Index(index) = step else {
            continue;
        };
        applicable = true;
        let Some(position) = index.checked_sub(1) else {
            continue;
        };
        let Some(item) = items.get(position) else {
            continue;
        };
        if let Some(extracted) = extract_tree(child, item) {
            out[position] = extracted;
        }
    }

    if !applicable {
        return None;
    }
    Some(Value::Array(out))
}
