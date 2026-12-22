//! The logic manifest: every declared filter, grouper, order, and Preset, in
//! the order the user wrote them.
//!
//! The manifest is pure data. It is built once from Lua, normalized for the
//! web app wire format, and validated by Phase 0 before any directory is
//! touched.

use std::collections::{BTreeMap, HashSet};

use anyhow::{Result, bail};
use datamile_lock::{Locator, Steps, expand_locator};
use indexmap::IndexMap;
use serde::{Deserialize, Serialize};

use crate::presets::PresetRegistry;

/// One string, or a list of them.
///
/// The Lua DSL accepts a single value and a list for the same field. Both forms
/// land in a [`Vec`], so every consumer treats a single value as a one-element
/// list.
fn one_or_many<'de, D>(deserializer: D) -> std::result::Result<Vec<String>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum OneOrMany {
        One(String),
        Many(Vec<String>),
    }

    match OneOrMany::deserialize(deserializer)? {
        OneOrMany::One(media) => Ok(vec![media]),
        OneOrMany::Many(media) => Ok(media),
    }
}

/// Whether a declared media list names `media_type`.
#[must_use]
pub fn applies_to(media: &[String], media_type: &str) -> bool {
    media.iter().any(|declared| declared == media_type)
}

#[derive(Deserialize, Serialize, Clone, Debug, Default)]
pub struct FilterDef {
    #[serde(default, deserialize_with = "one_or_many")]
    pub media: Vec<String>,
    #[serde(default, deserialize_with = "one_or_many")]
    pub reads: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
}

#[derive(Deserialize, Serialize, Clone, Debug, Default)]
pub struct GrouperDef {
    #[serde(default, deserialize_with = "one_or_many")]
    pub media: Vec<String>,
    #[serde(default, deserialize_with = "one_or_many")]
    pub reads: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    #[serde(default)]
    pub groups: Vec<String>,
}

#[derive(Deserialize, Serialize, Clone, Debug, Default)]
pub struct OrderDef {
    #[serde(default, deserialize_with = "one_or_many")]
    pub media: Vec<String>,
    #[serde(default, deserialize_with = "one_or_many")]
    pub reads: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
}

#[derive(Deserialize, Serialize, Clone, Debug, Default)]
pub struct LogicManifest {
    #[serde(default)]
    pub filters: IndexMap<String, FilterDef>,
    #[serde(default)]
    pub groupers: IndexMap<String, GrouperDef>,
    #[serde(default)]
    pub orders: IndexMap<String, OrderDef>,
    #[serde(default, skip_serializing_if = "PresetRegistry::is_empty")]
    pub presets: PresetRegistry,
    #[serde(default)]
    pub(crate) filters_order: Vec<String>,
    #[serde(default)]
    pub(crate) groupers_order: Vec<String>,
    #[serde(default)]
    pub(crate) orders_order: Vec<String>,
}

fn sort_ordered_map<V>(map: &mut IndexMap<String, V>, order: &mut Vec<String>) {
    if order.is_empty() {
        *order = map.keys().cloned().collect();
    } else {
        map.sort_by_cached_key(|k, _| {
            order.iter().position(|x| x == k).unwrap_or(usize::MAX)
        });
    }
}

impl LogicManifest {
    /// Sorts every map into declaration order.
    pub fn normalize(&mut self) {
        sort_ordered_map(&mut self.filters, &mut self.filters_order);
        sort_ordered_map(&mut self.groupers, &mut self.groupers_order);
        sort_ordered_map(&mut self.orders, &mut self.orders_order);
    }

    /// Every distinct read locator in the manifest, grouped by Media type.
    ///
    /// A read contributes to the Media type its first step names, not to the
    /// unit's `media` field. The returned map is keyed by the read locator text
    /// so a VM can hand each chunk to the hook that declared that text.
    pub fn read_locators(&self) -> Result<BTreeMap<String, BTreeMap<String, Steps>>> {
        let mut by_media: BTreeMap<String, BTreeMap<String, Steps>> = BTreeMap::new();
        let mut add_unit = |kind: &str, name: &str, reads: &[String]| -> Result<()> {
            for read in reads {
                let expanded =
                    expand_locator(Locator::from(read.as_str())).map_err(|error| {
                        anyhow::anyhow!("{kind} '{name}' read '{read}': {error}")
                    })?;
                by_media
                    .entry(expanded.media)
                    .or_default()
                    .insert(read.clone(), expanded.steps);
            }

            Ok(())
        };

        for (name, def) in &self.filters {
            add_unit("filter", name, &def.reads)?;
        }
        for (name, def) in &self.groupers {
            add_unit("grouper", name, &def.reads)?;
        }
        for (name, def) in &self.orders {
            add_unit("order", name, &def.reads)?;
        }

        Ok(by_media)
    }

    /// The read locators that cover one Media type.
    pub fn read_locators_for(&self, media_type: &str) -> Result<BTreeMap<String, Steps>> {
        Ok(self.read_locators()?.remove(media_type).unwrap_or_default())
    }

    /// Checks every Filter, Grouper, and Order read against the declared media
    /// types.
    ///
    /// A unit must declare at least one read. Each read must parse, name a
    /// declared media type, and appear once in the unit. An Order must take
    /// exactly one read per media type, because it produces one key per
    /// entity.
    pub fn validate_reads(&self, declared_media: &[String]) -> Result<()> {
        for (name, def) in &self.filters {
            validate_unit_reads(
                "filter",
                name,
                &def.reads,
                declared_media,
                ReadLimit::ManyPerMedia,
            )?;
        }
        for (name, def) in &self.groupers {
            validate_unit_reads(
                "grouper",
                name,
                &def.reads,
                declared_media,
                ReadLimit::ManyPerMedia,
            )?;
        }
        for (name, def) in &self.orders {
            validate_unit_reads(
                "order",
                name,
                &def.reads,
                declared_media,
                ReadLimit::OnePerMedia,
            )?;
        }

        Ok(())
    }
}

/// How many reads one unit may take for the same media type.
#[derive(Clone, Copy)]
enum ReadLimit {
    ManyPerMedia,
    OnePerMedia,
}

/// Checks one unit's reads against the declared media types.
fn validate_unit_reads(
    kind: &str,
    name: &str,
    reads: &[String],
    declared_media: &[String],
    limit: ReadLimit,
) -> Result<()> {
    if reads.is_empty() {
        bail!("{kind} '{name}' must declare at least one read");
    }

    let mut seen = HashSet::new();
    let mut seen_media = HashSet::new();
    for read in reads {
        if !seen.insert(read.as_str()) {
            bail!("{kind} '{name}' declares duplicate read '{read}'");
        }

        let expanded = expand_locator(Locator::from(read.as_str()))
            .map_err(|error| anyhow::anyhow!("{kind} '{name}' read '{read}': {error}"))?;

        if !declared_media.iter().any(|media| media == &expanded.media) {
            bail!(
                "{kind} '{name}' read '{read}' names undeclared media type '{}'",
                expanded.media
            );
        }

        if matches!(limit, ReadLimit::OnePerMedia) && !seen_media.insert(expanded.media) {
            bail!(
                "{kind} '{name}': an order produces one key per entity, so it takes one read per media type"
            );
        }
    }

    Ok(())
}
