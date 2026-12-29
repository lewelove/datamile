//! Predicate, sequence, and split primitives over the one entity universe `U`.
//!
//! A predicate is `true`, `false`, or one object form. Every leaf evaluates to
//! one bitmap over `U`; `and`, `or`, and `not` combine bitmaps. A sequence
//! walks an Order sequence or the builtin identity sequence. A split is a
//! non-empty ordered list of facet leaves.

use std::collections::{BTreeSet, HashMap};

use anyhow::{Result, bail};
use roaring::RoaringBitmap;
use serde::de::Error as _;
use serde::ser::SerializeMap;
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use serde_json::{Map, Value};

use crate::engine::LogicEngine;
use crate::manifest::LogicManifest;

/// One predicate wire field name.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum PredicateField {
    Media,
    Id,
    Filter,
    Facet,
    Value,
    Order,
    And,
    Or,
    Not,
}

impl PredicateField {
    const ALL: [Self; 9] = [
        Self::Media,
        Self::Id,
        Self::Filter,
        Self::Facet,
        Self::Value,
        Self::Order,
        Self::And,
        Self::Or,
        Self::Not,
    ];

    const fn as_str(self) -> &'static str {
        match self {
            Self::Media => "media",
            Self::Id => "id",
            Self::Filter => "filter",
            Self::Facet => "facet",
            Self::Value => "value",
            Self::Order => "order",
            Self::And => "and",
            Self::Or => "or",
            Self::Not => "not",
        }
    }
}

/// One validated predicate expression.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum PredicateExpr {
    #[default]
    True,
    False,
    Media {
        media: String,
        id: Option<String>,
    },
    Filter(String),
    Facet {
        facet: String,
        value: Option<String>,
    },
    Order(String),
    And(Vec<Self>),
    Or(Vec<Self>),
    Not(Box<Self>),
}

/// One sequence request. An omitted `order` uses the builtin identity
/// sequence over `(media type, id)` natural order.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
pub struct Sequence {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub order: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reverse: Option<bool>,
}

impl Sequence {
    /// Whether the sequence reverses the full sequence.
    #[must_use]
    pub fn reverse_enabled(&self) -> bool {
        self.reverse.unwrap_or(false)
    }
}

/// One facet leaf in a split or a predicate.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct FacetLeaf {
    pub facet: String,
}

/// A non-empty ordered list of unique facet leaves.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Split(Vec<FacetLeaf>);

impl Split {
    /// The facet leaves in declared order.
    #[must_use]
    pub fn leaves(&self) -> &[FacetLeaf] {
        &self.0
    }
}

impl Serialize for PredicateExpr {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self {
            Self::True => serializer.serialize_bool(true),
            Self::False => serializer.serialize_bool(false),
            Self::Media { media, id } => {
                let mut map = serializer.serialize_map(None)?;
                map.serialize_entry(PredicateField::Media.as_str(), media)?;
                if let Some(id) = id {
                    map.serialize_entry(PredicateField::Id.as_str(), id)?;
                }
                map.end()
            }
            Self::Filter(name) => {
                let mut map = serializer.serialize_map(Some(1))?;
                map.serialize_entry(PredicateField::Filter.as_str(), name)?;
                map.end()
            }
            Self::Facet { facet, value } => {
                let mut map = serializer.serialize_map(None)?;
                map.serialize_entry(PredicateField::Facet.as_str(), facet)?;
                if let Some(value) = value {
                    map.serialize_entry(PredicateField::Value.as_str(), value)?;
                }
                map.end()
            }
            Self::Order(name) => {
                let mut map = serializer.serialize_map(Some(1))?;
                map.serialize_entry(PredicateField::Order.as_str(), name)?;
                map.end()
            }
            Self::And(children) => {
                serialize_children(serializer, PredicateField::And, children)
            }
            Self::Or(children) => {
                serialize_children(serializer, PredicateField::Or, children)
            }
            Self::Not(child) => {
                let mut map = serializer.serialize_map(Some(1))?;
                map.serialize_entry(PredicateField::Not.as_str(), child)?;
                map.end()
            }
        }
    }
}

fn serialize_children<S: Serializer>(
    serializer: S,
    field: PredicateField,
    children: &[PredicateExpr],
) -> Result<S::Ok, S::Error> {
    let mut map = serializer.serialize_map(Some(1))?;
    map.serialize_entry(field.as_str(), children)?;
    map.end()
}

impl<'de> Deserialize<'de> for PredicateExpr {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        let value = Value::deserialize(deserializer)?;
        parse_predicate(&value, "").map_err(D::Error::custom)
    }
}

impl<'de> Deserialize<'de> for Sequence {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        let value = Value::deserialize(deserializer)?;
        parse_sequence(&value).map_err(D::Error::custom)
    }
}

impl<'de> Deserialize<'de> for Split {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        let value = Value::deserialize(deserializer)?;
        parse_split(&value).map_err(D::Error::custom)
    }
}

impl LogicEngine {
    pub(crate) fn validate_predicate(&self, expr: &PredicateExpr) -> Result<()> {
        let context = PredicateContext {
            manifest: &self.manifest,
            declared_media: &self.declared_media,
            facets_cache: &self.facets_cache,
            scope: FacetValueScope::Request,
        };
        context.validate(expr)
    }

    /// Validates and evaluates one predicate over `U`.
    pub fn evaluate_predicate(&self, expr: &PredicateExpr) -> Result<RoaringBitmap> {
        self.validate_predicate(expr)?;
        Ok(self.eval_predicate(expr))
    }

    pub(crate) fn validate_sequence(&self, sequence: &Sequence) -> Result<()> {
        if let Some(order) = &sequence.order
            && !self.manifest.orders.contains_key(order)
        {
            bail!("sequence field 'order': unknown order '{order}'");
        }

        Ok(())
    }

    /// Validates and walks one sequence over `U`.
    pub fn sequence(&self, sequence: &Sequence) -> Result<Vec<u32>> {
        self.validate_sequence(sequence)?;

        let mut uids = match &sequence.order {
            Some(order) => sequence_or_empty(self.orders_cache.get(order)),
            None => self.identity_order.clone(),
        };
        if sequence.reverse_enabled() {
            uids.reverse();
        }

        Ok(uids)
    }

    fn eval_predicate(&self, expr: &PredicateExpr) -> RoaringBitmap {
        match expr {
            PredicateExpr::True => self.universe_bitmap(),
            PredicateExpr::False => RoaringBitmap::new(),
            PredicateExpr::Media { media, id } => match id {
                Some(id) => {
                    let mut bitmap = RoaringBitmap::new();
                    if let Some(&uid) = self.id_to_uid.get(&(media.clone(), id.clone())) {
                        bitmap.insert(uid);
                    }
                    bitmap
                }
                None => bitmap_or_empty(self.media_bitmaps.get(media)),
            },
            PredicateExpr::Filter(name) => bitmap_or_empty(self.filters_cache.get(name)),
            PredicateExpr::Facet { facet, value } => {
                if let Some(value) = value {
                    bitmap_or_empty(
                        self.facets_cache
                            .get(facet)
                            .and_then(|values| values.get(value)),
                    )
                } else {
                    let mut bitmap = RoaringBitmap::new();
                    if let Some(values) = self.facets_cache.get(facet) {
                        for value_bitmap in values.values() {
                            bitmap |= value_bitmap;
                        }
                    }
                    bitmap
                }
            }
            PredicateExpr::Order(name) => {
                bitmap_or_empty(self.order_sets_cache.get(name))
            }
            PredicateExpr::And(children) => {
                let mut bitmap = self.universe_bitmap();
                for child in children {
                    bitmap &= self.eval_predicate(child);
                }
                bitmap
            }
            PredicateExpr::Or(children) => {
                let mut bitmap = RoaringBitmap::new();
                for child in children {
                    bitmap |= self.eval_predicate(child);
                }
                bitmap
            }
            PredicateExpr::Not(child) => {
                let mut bitmap = self.universe_bitmap();
                bitmap -= self.eval_predicate(child);
                bitmap
            }
        }
    }

    fn universe_bitmap(&self) -> RoaringBitmap {
        self.entities.keys().copied().collect()
    }
}

/// Which facet value names a validator may accept.
#[derive(Clone, Copy)]
pub(crate) enum FacetValueScope {
    /// Configuration checks only a declared or resolved list. A Facet with no
    /// resolved list accepts any value name until an evaluation pass fills it.
    Config,
    /// A View request checks the resolved list and the observed cache.
    Request,
}

/// One predicate validator against a manifest and its declared media types.
struct PredicateContext<'a> {
    manifest: &'a LogicManifest,
    declared_media: &'a BTreeSet<String>,
    facets_cache: &'a HashMap<String, HashMap<String, RoaringBitmap>>,
    scope: FacetValueScope,
}

impl PredicateContext<'_> {
    fn validate(&self, expr: &PredicateExpr) -> Result<()> {
        self.validate_at(expr, "")
    }

    fn validate_at(&self, expr: &PredicateExpr, path: &str) -> Result<()> {
        match expr {
            PredicateExpr::True | PredicateExpr::False => Ok(()),
            PredicateExpr::Media { media, .. } => self.validate_media(media, path),
            PredicateExpr::Filter(name) => self.validate_filter(name, path),
            PredicateExpr::Facet { facet, value } => {
                self.validate_facet(facet, value.as_deref(), path)
            }
            PredicateExpr::Order(name) => self.validate_order(name, path),
            PredicateExpr::And(children) => {
                self.validate_children(children, PredicateField::And, path)
            }
            PredicateExpr::Or(children) => {
                self.validate_children(children, PredicateField::Or, path)
            }
            PredicateExpr::Not(child) => {
                self.validate_at(child, &field_path(path, PredicateField::Not.as_str()))
            }
        }
    }

    fn validate_media(&self, media: &str, path: &str) -> Result<()> {
        if self.declared_media.contains(media) {
            return Ok(());
        }

        bail!(
            "predicate at {}: unknown media type '{media}'",
            object_label(path)
        )
    }

    fn validate_filter(&self, name: &str, path: &str) -> Result<()> {
        if self.manifest.filters.contains_key(name) {
            return Ok(());
        }

        bail!(
            "predicate at {}: unknown filter '{name}'",
            object_label(path)
        )
    }

    fn validate_facet(&self, facet: &str, value: Option<&str>, path: &str) -> Result<()> {
        let Some(def) = self.manifest.facets.get(facet) else {
            bail!(
                "predicate at {}: unknown facet '{facet}'",
                object_label(path)
            );
        };
        let Some(value) = value else {
            return Ok(());
        };
        if self.facet_value_is_known(facet, def, value) {
            return Ok(());
        }

        bail!(
            "predicate at {}: unknown facet value '{value}' for facet '{facet}'",
            object_label(path)
        )
    }

    fn facet_value_is_known(
        &self,
        facet: &str,
        def: &crate::manifest::FacetDef,
        value: &str,
    ) -> bool {
        if def.values.iter().any(|known| known == value) {
            return true;
        }
        if matches!(self.scope, FacetValueScope::Request)
            && self
                .facets_cache
                .get(facet)
                .is_some_and(|values| values.contains_key(value))
        {
            return true;
        }
        matches!(self.scope, FacetValueScope::Config) && def.values.is_empty()
    }

    fn validate_order(&self, name: &str, path: &str) -> Result<()> {
        if self.manifest.orders.contains_key(name) {
            return Ok(());
        }

        bail!(
            "predicate at {}: unknown order '{name}'",
            object_label(path)
        )
    }

    fn validate_children(
        &self,
        children: &[PredicateExpr],
        field: PredicateField,
        path: &str,
    ) -> Result<()> {
        for (index, child) in children.iter().enumerate() {
            self.validate_at(child, &index_path(path, field.as_str(), index))?;
        }
        Ok(())
    }
}

/// Checks one predicate against a manifest and its declared media types.
///
/// Configuration validation uses this for Presets. A Facet with an empty
/// resolved list accepts any value name until an evaluation pass fills it.
pub(crate) fn validate_predicate_expression(
    manifest: &LogicManifest,
    declared_media: &BTreeSet<String>,
    expr: &PredicateExpr,
) -> Result<()> {
    let context = PredicateContext {
        manifest,
        declared_media,
        facets_cache: &HashMap::new(),
        scope: FacetValueScope::Config,
    };
    context.validate(expr)
}

fn bitmap_or_empty(bitmap: Option<&RoaringBitmap>) -> RoaringBitmap {
    match bitmap {
        Some(bitmap) => bitmap.clone(),
        None => RoaringBitmap::new(),
    }
}

fn sequence_or_empty(uids: Option<&Vec<u32>>) -> Vec<u32> {
    match uids {
        Some(uids) => uids.clone(),
        None => Vec::new(),
    }
}

fn parse_predicate(value: &Value, path: &str) -> Result<PredicateExpr> {
    match value {
        Value::Bool(true) => Ok(PredicateExpr::True),
        Value::Bool(false) => Ok(PredicateExpr::False),
        Value::Object(map) => parse_predicate_object(map, path),
        other => bail!(
            "predicate at {}: expected a boolean or an object, got {}",
            object_label(path),
            json_type(other)
        ),
    }
}

fn parse_predicate_object(map: &Map<String, Value>, path: &str) -> Result<PredicateExpr> {
    let label = object_label(path);
    if map.is_empty() {
        bail!("predicate at {label}: an object must carry one form");
    }
    for key in map.keys() {
        if !PredicateField::ALL
            .iter()
            .any(|field| field.as_str() == key)
        {
            bail!("predicate at {label}: unknown field '{key}'");
        }
    }

    if map.contains_key(PredicateField::Media.as_str()) {
        ensure_only(
            map,
            &[PredicateField::Media, PredicateField::Id],
            PredicateField::Media,
            path,
        )?;
        let media = string_field(map, PredicateField::Media, path)?;
        let id = optional_string_field(map, PredicateField::Id, path)?;
        return Ok(PredicateExpr::Media { media, id });
    }
    if map.contains_key(PredicateField::Filter.as_str()) {
        ensure_only(map, &[PredicateField::Filter], PredicateField::Filter, path)?;
        return Ok(PredicateExpr::Filter(string_field(
            map,
            PredicateField::Filter,
            path,
        )?));
    }
    if map.contains_key(PredicateField::Facet.as_str()) {
        ensure_only(
            map,
            &[PredicateField::Facet, PredicateField::Value],
            PredicateField::Facet,
            path,
        )?;
        let facet = string_field(map, PredicateField::Facet, path)?;
        let value = optional_string_field(map, PredicateField::Value, path)?;
        return Ok(PredicateExpr::Facet { facet, value });
    }
    if map.contains_key(PredicateField::Order.as_str()) {
        ensure_only(map, &[PredicateField::Order], PredicateField::Order, path)?;
        return Ok(PredicateExpr::Order(string_field(
            map,
            PredicateField::Order,
            path,
        )?));
    }
    if map.contains_key(PredicateField::And.as_str()) {
        ensure_only(map, &[PredicateField::And], PredicateField::And, path)?;
        return Ok(PredicateExpr::And(list_field(
            map,
            PredicateField::And,
            path,
        )?));
    }
    if map.contains_key(PredicateField::Or.as_str()) {
        ensure_only(map, &[PredicateField::Or], PredicateField::Or, path)?;
        return Ok(PredicateExpr::Or(list_field(
            map,
            PredicateField::Or,
            path,
        )?));
    }
    if map.contains_key(PredicateField::Not.as_str()) {
        ensure_only(map, &[PredicateField::Not], PredicateField::Not, path)?;
        let child = map
            .get(PredicateField::Not.as_str())
            .expect("not key is present");
        return Ok(PredicateExpr::Not(Box::new(parse_predicate(
            child,
            &field_path(path, PredicateField::Not.as_str()),
        )?)));
    }
    if map.contains_key(PredicateField::Id.as_str()) {
        bail!(
            "predicate at {label}: field '{}' requires '{}'",
            PredicateField::Id.as_str(),
            PredicateField::Media.as_str()
        );
    }
    if map.contains_key(PredicateField::Value.as_str()) {
        bail!(
            "predicate at {label}: field '{}' requires '{}'",
            PredicateField::Value.as_str(),
            PredicateField::Facet.as_str()
        );
    }

    bail!("predicate at {label}: an object must carry one form")
}

fn ensure_only(
    map: &Map<String, Value>,
    allowed: &[PredicateField],
    form: PredicateField,
    path: &str,
) -> Result<()> {
    for key in map.keys() {
        if !allowed.iter().any(|field| field.as_str() == key) {
            bail!(
                "predicate at {}: field '{key}' is not allowed with '{}'",
                object_label(path),
                form.as_str()
            );
        }
    }
    Ok(())
}

fn string_field(
    map: &Map<String, Value>,
    field: PredicateField,
    path: &str,
) -> Result<String> {
    let value = map.get(field.as_str()).expect("field is present");
    let path = field_path(path, field.as_str());
    match value {
        Value::String(text) => Ok(text.clone()),
        other => bail!(
            "predicate at '{path}': expected a string, got {}",
            json_type(other)
        ),
    }
}

fn optional_string_field(
    map: &Map<String, Value>,
    field: PredicateField,
    path: &str,
) -> Result<Option<String>> {
    if !map.contains_key(field.as_str()) {
        return Ok(None);
    }

    string_field(map, field, path).map(Some)
}

fn list_field(
    map: &Map<String, Value>,
    field: PredicateField,
    path: &str,
) -> Result<Vec<PredicateExpr>> {
    let value = map.get(field.as_str()).expect("field is present");
    let Value::Array(items) = value else {
        bail!(
            "predicate at '{}': expected an array, got {}",
            field_path(path, field.as_str()),
            json_type(value)
        );
    };

    let mut expressions = Vec::with_capacity(items.len());
    for (index, item) in items.iter().enumerate() {
        expressions.push(parse_predicate(
            item,
            &index_path(path, field.as_str(), index),
        )?);
    }
    Ok(expressions)
}

fn parse_sequence(value: &Value) -> Result<Sequence> {
    let Value::Object(map) = value else {
        bail!("sequence: expected an object, got {}", json_type(value));
    };
    if map.is_empty() {
        bail!("sequence: must carry 'order' or 'reverse'");
    }
    for key in map.keys() {
        if key != "order" && key != "reverse" {
            bail!("sequence: unknown field '{key}'");
        }
    }

    let order = match map.get("order") {
        None => None,
        Some(Value::String(text)) => Some(text.clone()),
        Some(other) => bail!(
            "sequence at 'order': expected a string, got {}",
            json_type(other)
        ),
    };
    let reverse = match map.get("reverse") {
        None => None,
        Some(Value::Bool(flag)) => Some(*flag),
        Some(other) => bail!(
            "sequence at 'reverse': expected a boolean, got {}",
            json_type(other)
        ),
    };

    Ok(Sequence { order, reverse })
}

fn parse_split(value: &Value) -> Result<Split> {
    let Value::Array(items) = value else {
        bail!("split: expected an array, got {}", json_type(value));
    };
    if items.is_empty() {
        bail!("split: must be a non-empty list");
    }

    let mut leaves = Vec::with_capacity(items.len());
    let mut seen = BTreeSet::new();
    for (index, item) in items.iter().enumerate() {
        let path = format!("split[{index}]");
        let facet = parse_facet_leaf(item, &path)?;
        if !seen.insert(facet.clone()) {
            bail!("{path}: duplicate facet '{facet}'");
        }
        leaves.push(FacetLeaf { facet });
    }

    Ok(Split(leaves))
}

fn parse_facet_leaf(value: &Value, path: &str) -> Result<String> {
    let Value::Object(map) = value else {
        bail!("{path}: expected an object, got {}", json_type(value));
    };
    for key in map.keys() {
        if key != "facet" {
            bail!("{path}: unknown field '{key}'");
        }
    }
    let Some(value) = map.get("facet") else {
        bail!("{path}: missing field 'facet'");
    };
    match value {
        Value::String(text) if !text.is_empty() => Ok(text.clone()),
        Value::String(_) => bail!("{path}.facet: expected a non-empty string"),
        other => bail!("{path}.facet: expected a string, got {}", json_type(other)),
    }
}

fn object_label(path: &str) -> String {
    if path.is_empty() {
        "root".to_string()
    } else {
        format!("'{path}'")
    }
}

pub(crate) fn field_path(path: &str, field: &str) -> String {
    if path.is_empty() {
        field.to_string()
    } else {
        format!("{path}.{field}")
    }
}

pub(crate) fn index_path(path: &str, field: &str, index: usize) -> String {
    if path.is_empty() {
        format!("{field}[{index}]")
    } else {
        format!("{path}.{field}[{index}]")
    }
}

pub(crate) fn json_type(value: &Value) -> &'static str {
    match value {
        Value::Null => "null",
        Value::Bool(_) => "boolean",
        Value::Number(_) => "number",
        Value::String(_) => "string",
        Value::Array(_) => "array",
        Value::Object(_) => "object",
    }
}
