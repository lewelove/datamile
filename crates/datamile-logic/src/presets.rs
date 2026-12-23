//! Presets: named interface records over Logic primitives.
//!
//! A Preset carries ready-made View values, display text, an optional Action
//! offering, and ordered child references. The logic layer validates the data
//! at configuration load and never evaluates it.

use std::collections::{BTreeMap, BTreeSet, HashSet};

use anyhow::{Result, bail};
use serde::{Deserialize, Serialize};

use crate::manifest::LogicManifest;
use crate::predicate::{PredicateExpr, Sequence, Split, validate_predicate_expression};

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

/// One declared Preset, emitted exactly as declared.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PresetDef {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub action: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub predicate: Option<PredicateExpr>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sequence: Option<Sequence>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub split: Option<Split>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub presets: Option<Vec<PresetRef>>,
}

impl PresetDef {
    /// The child references in declared order.
    #[must_use]
    pub fn references(&self) -> &[PresetRef] {
        self.presets.as_deref().unwrap_or(&[])
    }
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
    /// Identity, references, duplicates, cycles, and the predicate, sequence,
    /// and split grammar are checked here. Every error names the Preset and the
    /// field.
    pub fn validate_presets(
        &self,
        declared_media: &[String],
        declared_actions: &[String],
    ) -> Result<()> {
        let declared: BTreeSet<String> = declared_media.iter().cloned().collect();
        let actions: BTreeSet<&str> =
            declared_actions.iter().map(String::as_str).collect();

        for (role, name, def) in self.presets.iter() {
            validate_identity_part("preset role", role)?;
            validate_identity_part("preset name", name)?;
            let owner = format!("preset ['{role}', '{name}']");
            validate_preset_def(self, &declared, &actions, &owner, def)?;
        }

        validate_preset_cycles(&self.presets)
    }
}

fn validate_identity_part(label: &str, name: &str) -> Result<()> {
    let valid = !name.is_empty()
        && name
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_')
        && name.chars().any(|c| !c.is_ascii_digit());

    if valid {
        return Ok(());
    }

    bail!("{label} '{name}' must match [a-z0-9_]+ and contain a non-digit")
}

fn validate_preset_def(
    manifest: &LogicManifest,
    declared: &BTreeSet<String>,
    actions: &BTreeSet<&str>,
    owner: &str,
    def: &PresetDef,
) -> Result<()> {
    validate_preset_text(owner, "label", def.label.as_deref())?;
    validate_preset_text(owner, "description", def.description.as_deref())?;
    if let Some(action) = &def.action {
        if action.is_empty() {
            bail!("{owner}: 'action' must be a non-empty string");
        }
        if !actions.contains(action.as_str()) {
            bail!("{owner}: unknown action '{action}' in 'action'");
        }
    }

    if let Some(predicate) = &def.predicate {
        validate_predicate_expression(manifest, declared, predicate)
            .map_err(|error| anyhow::anyhow!("{owner}: {error:#}"))?;
    }
    if let Some(sequence) = &def.sequence {
        validate_preset_sequence(manifest, owner, sequence)?;
    }
    if let Some(split) = &def.split {
        validate_preset_split(manifest, owner, split)?;
    }
    if let Some(references) = &def.presets {
        validate_preset_refs(manifest, owner, references)?;
    }

    Ok(())
}

fn validate_preset_text(owner: &str, field: &str, value: Option<&str>) -> Result<()> {
    if value.is_some_and(str::is_empty) {
        bail!("{owner}: '{field}' must be a non-empty string");
    }
    Ok(())
}

fn validate_preset_sequence(
    manifest: &LogicManifest,
    owner: &str,
    sequence: &Sequence,
) -> Result<()> {
    if sequence.order.is_none() && sequence.reverse.is_none() {
        bail!("{owner}: 'sequence' must carry 'order' or 'reverse'");
    }
    if let Some(order) = &sequence.order
        && !manifest.orders.contains_key(order)
    {
        bail!("{owner}: sequence field 'order': unknown order '{order}'");
    }
    Ok(())
}

fn validate_preset_split(
    manifest: &LogicManifest,
    owner: &str,
    split: &Split,
) -> Result<()> {
    for (index, leaf) in split.leaves().iter().enumerate() {
        if !manifest.facets.contains_key(&leaf.facet) {
            bail!("{owner}: split[{index}]: unknown facet '{}'", leaf.facet);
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
        validate_identity_part("preset reference role", &reference.role)?;
        validate_identity_part("preset reference name", &reference.name)?;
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
        for child in def.references() {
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
