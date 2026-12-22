//! The View query: one set, one sequence, optional branches, and optional
//! Grouper groups over the one universe `U`.
//!
//! A View runs no Lua. The engine evaluates the set to one bitmap, walks the
//! sequence, and keeps the uids in the set. The row order is the sequence
//! order. Branches project each Entity's Lock into a tree, and groups list the
//! positions of the returned rows.

use std::collections::{BTreeMap, HashMap, HashSet};

use anyhow::{Result, bail};
use datamile_lock::{Locator, Step, Steps, parse_locator};
use serde::de::Error as _;
use serde::{Deserialize, Deserializer, Serialize};
use serde_json::{Map, Value};

use crate::engine::{EntityRecord, LogicEngine};
use crate::set::{Sequence, SetExpr, field_path, json_type};

/// One branch list: a list of `Steps` paths inside the Entity.
pub type BranchList = Vec<Steps>;

/// The branches of a View request: one list for every row, or one list per
/// Media type.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Branches {
    All(BranchList),
    PerMedia(BTreeMap<String, BranchList>),
}

/// One View request over the one universe `U`.
///
/// An omitted `set` means `true`, and an omitted `sequence` means the builtin
/// identity sequence over `(media_type, id)`.
#[derive(Clone, Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ViewRequest {
    #[serde(default)]
    pub set: SetExpr,
    #[serde(default)]
    pub sequence: Sequence,
    /// The Grouper names to group the returned rows by, in chain order.
    /// Omitted means no grouping, and `groups` is then absent from the
    /// response.
    #[serde(default)]
    pub groupers: Option<Vec<String>>,
    /// The tree projection. Omitted means rows carry identity only.
    #[serde(default)]
    pub branches: Option<Branches>,
}

/// One View row: the Entity identity and its optional projected tree.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct ViewRow {
    pub media: String,
    pub id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tree: Option<Value>,
}

/// One View group: a group name and the 0-based positions of the rows in it.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct ViewGroup {
    pub group: String,
    pub indices: Vec<usize>,
    /// The next Grouper level in a chain. Absent on the last level.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub groups: Option<Vec<ViewGroup>>,
}

/// One View response: the ordered rows and, when requested, the groups.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct ViewResponse {
    pub targets: Vec<ViewRow>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub groups: Option<Vec<ViewGroup>>,
}

/// Why one View request failed.
#[derive(Debug)]
pub enum ViewError {
    /// The request names an unknown unit, Media type, or group, or its shape
    /// does not match the set, sequence, or branches grammar.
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

impl<'de> Deserialize<'de> for Branches {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        let value = Value::deserialize(deserializer)?;
        parse_branches(&value).map_err(D::Error::custom)
    }
}

fn parse_branches(value: &Value) -> Result<Branches> {
    match value {
        Value::Array(items) => Ok(Branches::All(parse_branch_list(items, "branches")?)),
        Value::Object(map) => {
            let mut per_media = BTreeMap::new();
            for (media, paths) in map {
                let field = field_path("branches", media);
                let Value::Array(items) = paths else {
                    bail!(
                        "{field}: expected a list of steps lists, got {}",
                        json_type(paths)
                    );
                };
                per_media.insert(media.clone(), parse_branch_list(items, &field)?);
            }
            Ok(Branches::PerMedia(per_media))
        }
        other => bail!(
            "branches: expected a list or an object, got {}",
            json_type(other)
        ),
    }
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
    /// Evaluates one View over the one universe `U`.
    ///
    /// Every name and shape is checked before any Entity is read, so a bad
    /// request fails the same way for an empty index and a full one.
    pub fn view(
        &self,
        request: &ViewRequest,
    ) -> std::result::Result<ViewResponse, ViewError> {
        let set = self
            .evaluate_set(&request.set)
            .map_err(|error| ViewError::invalid(&error))?;
        let sequence = self
            .sequence(&request.sequence)
            .map_err(|error| ViewError::invalid(&error))?;
        if let Some(groupers) = &request.groupers {
            self.validate_groupers(groupers)?;
        }
        if let Some(branches) = &request.branches {
            self.validate_branches(branches)?;
        }

        let selected: Vec<u32> = sequence
            .into_iter()
            .filter(|uid| set.contains(*uid))
            .collect();

        let mut targets = Vec::with_capacity(selected.len());
        for &uid in &selected {
            let record = self
                .entities
                .get(&uid)
                .expect("a sequence uid always names an indexed entity");
            let tree = match &request.branches {
                Some(branches) => row_tree(record, branches)?,
                None => None,
            };
            targets.push(ViewRow {
                media: record.media_type.clone(),
                id: record.id.clone(),
                tree,
            });
        }

        let groups = request
            .groupers
            .as_deref()
            .map(|names| self.view_groups(names, &selected));

        Ok(ViewResponse { targets, groups })
    }

    fn validate_groupers(&self, names: &[String]) -> std::result::Result<(), ViewError> {
        for (index, name) in names.iter().enumerate() {
            if !self.manifest.groupers.contains_key(name) {
                return Err(ViewError::Invalid(format!(
                    "groupers[{index}]: unknown grouper '{name}'"
                )));
            }
        }
        Ok(())
    }

    fn validate_branches(
        &self,
        branches: &Branches,
    ) -> std::result::Result<(), ViewError> {
        if let Branches::PerMedia(map) = branches {
            for media in map.keys() {
                if !self.media_type_is_declared(media) {
                    return Err(ViewError::Invalid(format!(
                        "branches: unknown media type '{media}'"
                    )));
                }
            }
        }
        Ok(())
    }

    fn view_groups(&self, names: &[String], selected: &[u32]) -> Vec<ViewGroup> {
        let entries: Vec<(usize, u32)> = selected.iter().copied().enumerate().collect();
        self.groups_at(names, &entries)
    }

    /// Builds the groups of one Grouper level and, when a next level exists,
    /// nests its groups inside each group.
    ///
    /// One walk over the entries collects the rows that selected each group
    /// name. Every entry keeps its top-level row position, so every level's
    /// indices point at the response `targets` array.
    fn groups_at(&self, names: &[String], entries: &[(usize, u32)]) -> Vec<ViewGroup> {
        let Some((name, rest)) = names.split_first() else {
            return Vec::new();
        };

        let mut members: HashMap<String, Vec<(usize, u32)>> = HashMap::new();
        for &(position, uid) in entries {
            let Some(eval) = self.evaluated_logic.get(&uid) else {
                continue;
            };
            let Some(groups) = eval.groupers.get(name) else {
                continue;
            };
            let mut seen = HashSet::new();
            for group in groups {
                if seen.insert(group.as_str()) {
                    members
                        .entry(group.clone())
                        .or_default()
                        .push((position, uid));
                }
            }
        }

        let mut groups = Vec::new();
        for group in self.ordered_groups(name) {
            let Some(rows) = members.remove(&group) else {
                continue;
            };
            let indices: Vec<usize> =
                rows.iter().map(|(position, _)| *position).collect();
            let children = if rest.is_empty() {
                None
            } else {
                Some(self.groups_at(rest, &rows))
            };
            groups.push(ViewGroup {
                group,
                indices,
                groups: children,
            });
        }

        groups
    }

    /// The group order of one Grouper: the declared `groups` list, or natural
    /// order when the list is empty.
    fn ordered_groups(&self, grouper: &str) -> Vec<String> {
        if let Some(def) = self.manifest.groupers.get(grouper)
            && !def.groups.is_empty()
        {
            return def.groups.clone();
        }

        let mut names: Vec<String> = match self.groupers_cache.get(grouper) {
            Some(groups) => groups.keys().cloned().collect(),
            None => Vec::new(),
        };
        names.sort_by(|a, b| alphanumeric_sort::compare_str(a, b));
        names
    }
}

/// Projects one row's Lock into a tree, or `None` when the branches map has no
/// entry for the row's Media type.
fn row_tree(
    record: &EntityRecord,
    branches: &Branches,
) -> std::result::Result<Option<Value>, ViewError> {
    let list = match branches {
        Branches::All(list) => list,
        Branches::PerMedia(map) => {
            let Some(list) = map.get(&record.media_type) else {
                return Ok(None);
            };
            list
        }
    };

    let lock: Value =
        serde_json::from_str(record.raw_json.as_ref()).map_err(|error| {
            ViewError::CorruptLock {
                media: record.media_type.clone(),
                id: record.id.clone(),
                message: error.to_string(),
            }
        })?;

    // `branches: []` has no paths, so the row keeps the full Lock envelope
    // without a thinning walk.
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
