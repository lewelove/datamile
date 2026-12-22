//! The logic manifest: every declared filter, grouper, order, library, shelf,
//! cabinet, and Preset, in the order the user wrote them.
//!
//! The manifest is pure data. It is built once from Lua, normalized for the
//! web app wire format, and validated by Phase 0 before any directory is
//! touched.

use std::collections::HashSet;

use anyhow::{Result, bail};
use datamile_lock::{Locator, expand_locator};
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

/// The one media type a declared list names, or `None` for zero or several.
///
/// A caller that must pick one media type uses this instead of guessing the
/// first entry of a multi-media unit.
#[must_use]
pub fn single_media(media: &[String]) -> Option<&str> {
    match media {
        [only] => Some(only),
        _ => None,
    }
}

/// One logic unit that declares the media types it applies to.
pub(crate) trait MediaScope {
    fn media(&self) -> &[String];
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

impl MediaScope for FilterDef {
    fn media(&self) -> &[String] {
        &self.media
    }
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
    #[serde(default)]
    pub index: Option<bool>,
    #[serde(default)]
    pub count: Option<bool>,
    #[serde(default)]
    pub reverse: bool,
}

impl MediaScope for GrouperDef {
    fn media(&self) -> &[String] {
        &self.media
    }
}

#[derive(Deserialize, Serialize, Clone, Debug, Default)]
pub struct OrderDef {
    #[serde(default, deserialize_with = "one_or_many")]
    pub media: Vec<String>,
    #[serde(default, deserialize_with = "one_or_many")]
    pub reads: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    #[serde(default)]
    pub reverse: bool,
}

impl MediaScope for OrderDef {
    fn media(&self) -> &[String] {
        &self.media
    }
}

#[derive(Deserialize, Serialize, Clone, Debug, Default)]
pub struct LibraryDef {
    #[serde(default, deserialize_with = "one_or_many")]
    pub media: Vec<String>,
    pub label: String,
    #[serde(default)]
    pub filters: Vec<String>,
    #[serde(default)]
    pub groupers: Vec<String>,
    #[serde(default)]
    pub orders: Vec<String>,
    #[serde(skip_deserializing, default)]
    pub(crate) allowed_filters: Vec<String>,
    #[serde(skip_deserializing, default)]
    pub(crate) allowed_groupers: Vec<String>,
    #[serde(skip_deserializing, default)]
    pub(crate) allowed_orders: Vec<String>,
}

impl MediaScope for LibraryDef {
    fn media(&self) -> &[String] {
        &self.media
    }
}

#[derive(Deserialize, Serialize, Clone, Debug, Default)]
pub struct ShelfDef {
    #[serde(default, deserialize_with = "one_or_many")]
    pub media: Vec<String>,
    pub label: String,
    #[serde(default)]
    pub reverse: bool,
}

impl MediaScope for ShelfDef {
    fn media(&self) -> &[String] {
        &self.media
    }
}

#[derive(Deserialize, Serialize, Clone, Debug, Default)]
pub struct CabinetDef {
    #[serde(default, deserialize_with = "one_or_many")]
    pub media: Vec<String>,
    pub label: String,
    #[serde(default)]
    pub shelves: Vec<String>,
    #[serde(default)]
    pub orders: Vec<String>,
    #[serde(skip_deserializing, default)]
    pub(crate) allowed_shelves: Vec<String>,
    #[serde(skip_deserializing, default)]
    pub(crate) allowed_orders: Vec<String>,
}

impl MediaScope for CabinetDef {
    fn media(&self) -> &[String] {
        &self.media
    }
}

#[derive(Deserialize, Serialize, Clone, Debug, Default)]
pub struct LogicManifest {
    #[serde(default)]
    pub filters: IndexMap<String, FilterDef>,
    #[serde(default)]
    pub groupers: IndexMap<String, GrouperDef>,
    #[serde(default)]
    pub orders: IndexMap<String, OrderDef>,
    #[serde(default)]
    pub libraries: IndexMap<String, LibraryDef>,
    #[serde(default)]
    pub shelves: IndexMap<String, ShelfDef>,
    #[serde(default)]
    pub cabinets: IndexMap<String, CabinetDef>,
    #[serde(default, skip_serializing_if = "PresetRegistry::is_empty")]
    pub presets: PresetRegistry,
    #[serde(default)]
    pub(crate) filters_order: Vec<String>,
    #[serde(default)]
    pub(crate) groupers_order: Vec<String>,
    #[serde(default)]
    pub(crate) orders_order: Vec<String>,
    #[serde(default)]
    pub(crate) libraries_order: Vec<String>,
    #[serde(default)]
    pub(crate) shelves_order: Vec<String>,
    #[serde(default)]
    pub(crate) cabinets_order: Vec<String>,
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
    /// Sorts every map into declaration order, fills the grouper defaults and
    /// records the targets the web app may offer.
    ///
    /// Unknown target names are left out of `allowed_*`, because the web app
    /// must only offer targets that exist. [`Self::validate_targets`] reports
    /// them so Phase 0 can fail instead of hiding the typo.
    pub fn normalize(&mut self) {
        self.normalize_ordering();
        self.normalize_grouper_defaults();
        self.resolve_allowed_targets();
    }

    fn normalize_ordering(&mut self) {
        sort_ordered_map(&mut self.filters, &mut self.filters_order);
        sort_ordered_map(&mut self.groupers, &mut self.groupers_order);
        sort_ordered_map(&mut self.orders, &mut self.orders_order);
        sort_ordered_map(&mut self.libraries, &mut self.libraries_order);
        sort_ordered_map(&mut self.shelves, &mut self.shelves_order);
        sort_ordered_map(&mut self.cabinets, &mut self.cabinets_order);
    }

    fn normalize_grouper_defaults(&mut self) {
        for g in self.groupers.values_mut() {
            let idx = g.index.unwrap_or(false);
            g.index = Some(idx);
            if g.count.is_none() {
                g.count = Some(!idx);
            }
        }
    }

    fn resolve_allowed_targets(&mut self) {
        for library in self.libraries.values_mut() {
            library.allowed_filters = known_targets(&library.filters, &self.filters);
            library.allowed_groupers = known_targets(&library.groupers, &self.groupers);
            library.allowed_orders = known_targets(&library.orders, &self.orders);
        }

        for cabinet in self.cabinets.values_mut() {
            cabinet.allowed_shelves = known_targets(&cabinet.shelves, &self.shelves);
            cabinet.allowed_orders = known_targets(&cabinet.orders, &self.orders);
        }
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

    /// Returns a copy with absent Filter, Grouper, and Order labels set to
    /// their unit names for the legacy manifest wire.
    ///
    /// Presets travel in their own top-level wire object, so the legacy
    /// manifest carries none.
    #[must_use]
    pub fn legacy_wire(&self) -> Self {
        let mut copy = self.clone();
        copy.presets = PresetRegistry::default();
        for (name, def) in &mut copy.filters {
            if def.label.is_none() {
                def.label = Some(name.clone());
            }
        }
        for (name, def) in &mut copy.groupers {
            if def.label.is_none() {
                def.label = Some(name.clone());
            }
        }
        for (name, def) in &mut copy.orders {
            if def.label.is_none() {
                def.label = Some(name.clone());
            }
        }
        copy
    }

    /// The one media type a library declares, or `None` when the name is
    /// unknown or the library spans several media types.
    #[must_use]
    pub fn library_media(&self, name: &str) -> Option<&str> {
        self.libraries
            .get(name)
            .and_then(|def| single_media(&def.media))
    }

    /// The one media type a shelf declares, or `None` when the name is unknown
    /// or the shelf spans several media types.
    #[must_use]
    pub fn shelf_media(&self, name: &str) -> Option<&str> {
        self.shelves
            .get(name)
            .and_then(|def| single_media(&def.media))
    }

    /// Reports every library or cabinet target that is unknown, or that does
    /// not declare every media type of the unit that references it.
    ///
    /// Phase 0 calls this so a typo fails at config load instead of quietly
    /// disappearing from `allowed_*`.
    pub fn validate_targets(&self) -> Result<()> {
        for (name, library) in &self.libraries {
            let owner = Owner {
                kind: "library",
                name,
                media: &library.media,
            };
            validate_refs(&owner, &library.filters, &self.filters, "filter")?;
            validate_refs(&owner, &library.groupers, &self.groupers, "grouper")?;
            validate_refs(&owner, &library.orders, &self.orders, "order")?;
        }

        for (name, cabinet) in &self.cabinets {
            let owner = Owner {
                kind: "cabinet",
                name,
                media: &cabinet.media,
            };
            validate_refs(&owner, &cabinet.shelves, &self.shelves, "shelf")?;
            validate_refs(&owner, &cabinet.orders, &self.orders, "order")?;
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

/// The logic unit that references targets, named for error messages.
struct Owner<'a> {
    kind: &'a str,
    name: &'a str,
    media: &'a [String],
}

/// The referenced names that actually exist, in declaration order.
fn known_targets<V>(names: &[String], declared: &IndexMap<String, V>) -> Vec<String> {
    names
        .iter()
        .filter(|name| declared.contains_key(*name))
        .cloned()
        .collect()
}

/// Every referenced name must exist, and its media types must cover the
/// referencing unit's media types.
fn validate_refs<V: MediaScope>(
    owner: &Owner<'_>,
    referenced: &[String],
    declared: &IndexMap<String, V>,
    target_kind: &str,
) -> Result<()> {
    for name in referenced {
        let Some(target) = declared.get(name) else {
            bail!(
                "{} '{}' references unknown {target_kind} '{name}'",
                owner.kind,
                owner.name
            );
        };

        let uncovered: Vec<&str> = owner
            .media
            .iter()
            .filter(|media| !applies_to(target.media(), media))
            .map(String::as_str)
            .collect();

        if !uncovered.is_empty() {
            bail!(
                "{} '{}' references {target_kind} '{name}', which does not declare media: {}",
                owner.kind,
                owner.name,
                uncovered.join(", ")
            );
        }
    }

    Ok(())
}
