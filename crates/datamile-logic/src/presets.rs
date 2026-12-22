//! Presets: named containers over Logic units.
//!
//! A Preset carries a ready-made View query, ordered option lists, and child
//! references. The logic layer validates the data at configuration load and
//! never evaluates it.

use std::collections::{BTreeMap, BTreeSet, HashSet};

use anyhow::{Result, bail};
use indexmap::IndexMap;
use serde::{Deserialize, Serialize};

use crate::Sequence;
use crate::manifest::LogicManifest;
use crate::set::{SetExpr, validate_set_expression};

/// One Preset identity: its role and its name.
///
/// Configuration and the wire both spell it as `[role, name]`.
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(from = "(String, String)", into = "(String, String)")]
pub struct PresetRef {
    pub role: String,
    pub name: String,
}

impl PresetRef {
    #[must_use]
    pub fn new(role: impl Into<String>, name: impl Into<String>) -> Self {
        Self {
            role: role.into(),
            name: name.into(),
        }
    }
}

impl From<(String, String)> for PresetRef {
    fn from((role, name): (String, String)) -> Self {
        Self { role, name }
    }
}

impl From<PresetRef> for (String, String) {
    fn from(value: PresetRef) -> Self {
        (value.role, value.name)
    }
}

/// One declared Preset, after defaults are applied.
#[derive(Clone, Debug, Default, PartialEq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct PresetDef {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    #[serde(default)]
    pub set: SetExpr,
    #[serde(default)]
    pub sequence: Sequence,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub filters: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub orders: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub groupers: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub presets: Vec<PresetRef>,
}

/// Every declared Preset, nested by role and then name.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct PresetRegistry {
    roles: BTreeMap<String, BTreeMap<String, PresetDef>>,
}

impl PresetRegistry {
    /// Stores one Preset under its role and name.
    pub fn insert(&mut self, role: String, name: String, def: PresetDef) {
        self.roles.entry(role).or_default().insert(name, def);
    }

    #[must_use]
    pub fn contains(&self, reference: &PresetRef) -> bool {
        self.roles
            .get(&reference.role)
            .is_some_and(|names| names.contains_key(&reference.name))
    }

    #[must_use]
    pub fn preset(&self, reference: &PresetRef) -> Option<&PresetDef> {
        self.roles
            .get(&reference.role)
            .and_then(|names| names.get(&reference.name))
    }

    /// Every Preset as `(role, name, definition)`.
    pub fn iter(&self) -> impl Iterator<Item = (&str, &str, &PresetDef)> {
        self.roles.iter().flat_map(|(role, names)| {
            names
                .iter()
                .map(move |(name, def)| (role.as_str(), name.as_str(), def))
        })
    }

    /// Every role with its Presets.
    pub fn roles(&self) -> impl Iterator<Item = (&str, &BTreeMap<String, PresetDef>)> {
        self.roles
            .iter()
            .map(|(role, names)| (role.as_str(), names))
    }

    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.roles.is_empty()
    }
}

impl LogicManifest {
    /// Checks every Preset at configuration load.
    ///
    /// References, duplicates, cycles, and the set and sequence grammar are
    /// checked here. Every error names the Preset and the field.
    pub fn validate_presets(&self, declared_media: &[String]) -> Result<()> {
        let declared: BTreeSet<String> = declared_media.iter().cloned().collect();

        for (role, name, def) in self.presets.iter() {
            let owner = format!("preset ['{role}', '{name}']");
            validate_preset_def(self, &declared, &owner, def)?;
        }

        validate_preset_cycles(&self.presets)
    }
}

fn validate_preset_def(
    manifest: &LogicManifest,
    declared: &BTreeSet<String>,
    owner: &str,
    def: &PresetDef,
) -> Result<()> {
    if let Some(label) = &def.label
        && label.is_empty()
    {
        bail!("{owner}: 'label' must be a non-empty string");
    }

    validate_option_list(owner, "filters", &def.filters, &manifest.filters)?;
    validate_option_list(owner, "orders", &def.orders, &manifest.orders)?;
    validate_option_list(owner, "groupers", &def.groupers, &manifest.groupers)?;
    validate_preset_refs(manifest, owner, &def.presets)?;

    validate_set_expression(manifest, declared, &def.set)
        .map_err(|error| anyhow::anyhow!("{owner}: {error:#}"))?;

    if let Some(order) = &def.sequence.order
        && !manifest.orders.contains_key(order)
    {
        bail!("{owner}: sequence field 'order': unknown order '{order}'");
    }

    Ok(())
}

/// Checks one ordered option list: every name exists and no name repeats.
fn validate_option_list<V>(
    owner: &str,
    field: &str,
    names: &[String],
    declared: &IndexMap<String, V>,
) -> Result<()> {
    let mut seen = HashSet::new();
    for name in names {
        if !seen.insert(name.as_str()) {
            bail!("{owner}: duplicate name '{name}' in '{field}'");
        }
        if !declared.contains_key(name) {
            bail!("{owner}: unknown name '{name}' in '{field}'");
        }
    }

    Ok(())
}

/// Checks the child Preset references: every reference exists and none repeats.
fn validate_preset_refs(
    manifest: &LogicManifest,
    owner: &str,
    references: &[PresetRef],
) -> Result<()> {
    let mut seen = HashSet::new();
    for reference in references {
        if !seen.insert(reference) {
            bail!(
                "{owner}: duplicate preset ['{}', '{}'] in 'presets'",
                reference.role,
                reference.name
            );
        }
        if !manifest.presets.contains(reference) {
            bail!(
                "{owner}: unknown preset ['{}', '{}'] in 'presets'",
                reference.role,
                reference.name
            );
        }
    }

    Ok(())
}

/// One Preset is on the current depth-first walk stack, the other is done.
const ON_STACK: u8 = 1;
const DONE: u8 = 2;

/// Rejects any direct or indirect cycle between Presets.
fn validate_preset_cycles(registry: &PresetRegistry) -> Result<()> {
    let mut state: BTreeMap<PresetRef, u8> = BTreeMap::new();

    for (role, name, _) in registry.iter() {
        let start = PresetRef::new(role, name);
        visit_preset(registry, &start, &mut state, &mut Vec::new())?;
    }

    Ok(())
}

fn visit_preset(
    registry: &PresetRegistry,
    current: &PresetRef,
    state: &mut BTreeMap<PresetRef, u8>,
    stack: &mut Vec<PresetRef>,
) -> Result<()> {
    match state.get(current).copied().unwrap_or(0) {
        ON_STACK => bail!(
            "preset ['{}', '{}']: preset cycle through {}",
            current.role,
            current.name,
            describe_cycle(stack, current)
        ),
        DONE => return Ok(()),
        _ => {}
    }

    state.insert(current.clone(), ON_STACK);
    stack.push(current.clone());

    if let Some(def) = registry.preset(current) {
        for child in &def.presets {
            visit_preset(registry, child, state, stack)?;
        }
    }

    stack.pop();
    state.insert(current.clone(), DONE);

    Ok(())
}

/// The cycle path from the first appearance of `current` back to `current`.
fn describe_cycle(stack: &[PresetRef], current: &PresetRef) -> String {
    let start = stack.iter().position(|item| item == current).unwrap_or(0);
    let mut path: Vec<String> = stack[start..]
        .iter()
        .map(|item| format!("['{}', '{}']", item.role, item.name))
        .collect();
    path.push(format!("['{}', '{}']", current.role, current.name));

    path.join(" -> ")
}
