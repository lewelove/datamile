//! Set and sequence primitives over the one entity universe `U`.
//!
//! A set expression is `true`, `false`, or one object form. Every leaf
//! evaluates to one bitmap over `U`; `and`, `or`, and `not` combine bitmaps.
//! A sequence walks an Order sequence or the builtin identity sequence.

use std::collections::HashMap;

use anyhow::{Result, bail};
use roaring::RoaringBitmap;
use serde::de::Error as _;
use serde::{Deserialize, Deserializer};
use serde_json::{Map, Value};

use crate::engine::LogicEngine;

/// One validated set expression.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SetExpr {
    True,
    False,
    Media {
        media: String,
        id: Option<String>,
    },
    Filter(String),
    Grouper {
        grouper: String,
        group: Option<String>,
    },
    Order(String),
    And(Vec<Self>),
    Or(Vec<Self>),
    Not(Box<Self>),
}

/// One sequence request. An omitted `order` uses the builtin identity
/// sequence over `(media type, id)` natural order.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Sequence {
    pub order: Option<String>,
    pub reverse: bool,
}

impl<'de> Deserialize<'de> for SetExpr {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        let value = Value::deserialize(deserializer)?;
        parse_set(&value, "").map_err(D::Error::custom)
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

impl LogicEngine {
    fn validate_set(&self, expr: &SetExpr) -> Result<()> {
        self.validate_set_at(expr, "")
    }

    /// Validates and evaluates one set expression over `U`.
    pub fn evaluate_set(&self, expr: &SetExpr) -> Result<RoaringBitmap> {
        self.validate_set(expr)?;
        Ok(self.eval_set(expr))
    }

    fn validate_sequence(&self, sequence: &Sequence) -> Result<()> {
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
            Some(order) => match self.orders_cache.get(order) {
                Some(uids) => uids.clone(),
                None => Vec::new(),
            },
            None => self.identity_order.clone(),
        };
        if sequence.reverse {
            uids.reverse();
        }

        Ok(uids)
    }

    fn validate_set_at(&self, expr: &SetExpr, path: &str) -> Result<()> {
        match expr {
            SetExpr::True | SetExpr::False => Ok(()),
            SetExpr::Media { media, .. } => {
                if self.media_type_is_declared(media) {
                    Ok(())
                } else {
                    bail!(
                        "set expression at {}: unknown media type '{media}'",
                        object_label(path)
                    );
                }
            }
            SetExpr::Filter(name) => {
                if self.manifest.filters.contains_key(name) {
                    Ok(())
                } else {
                    bail!(
                        "set expression at {}: unknown filter '{name}'",
                        object_label(path)
                    );
                }
            }
            SetExpr::Grouper { grouper, group } => {
                if !self.manifest.groupers.contains_key(grouper) {
                    bail!(
                        "set expression at {}: unknown grouper '{grouper}'",
                        object_label(path)
                    );
                }
                if let Some(group) = group
                    && !self.grouper_group_is_known(grouper, group)
                {
                    bail!(
                        "set expression at {}: unknown grouper group '{group}' for '{grouper}'",
                        object_label(path)
                    );
                }
                Ok(())
            }
            SetExpr::Order(name) => {
                if self.manifest.orders.contains_key(name) {
                    Ok(())
                } else {
                    bail!(
                        "set expression at {}: unknown order '{name}'",
                        object_label(path)
                    );
                }
            }
            SetExpr::And(children) => self.validate_children(children, "and", path),
            SetExpr::Or(children) => self.validate_children(children, "or", path),
            SetExpr::Not(child) => self.validate_set_at(child, &field_path(path, "not")),
        }
    }

    fn eval_set(&self, expr: &SetExpr) -> RoaringBitmap {
        match expr {
            SetExpr::True => self.universe_bitmap(),
            SetExpr::False => RoaringBitmap::new(),
            SetExpr::Media { media, id } => match id {
                Some(id) => {
                    let mut bitmap = RoaringBitmap::new();
                    if let Some(&uid) = self.id_to_uid.get(&(media.clone(), id.clone())) {
                        bitmap.insert(uid);
                    }
                    bitmap
                }
                None => bitmap_or_empty(&self.media_bitmaps, media),
            },
            SetExpr::Filter(name) => bitmap_or_empty(&self.filters_cache, name),
            SetExpr::Grouper { grouper, group } => {
                if let Some(group) = group {
                    match self
                        .groupers_cache
                        .get(grouper)
                        .and_then(|groups| groups.get(group))
                    {
                        Some(bitmap) => bitmap.clone(),
                        None => RoaringBitmap::new(),
                    }
                } else {
                    let mut bitmap = RoaringBitmap::new();
                    if let Some(groups) = self.groupers_cache.get(grouper) {
                        for group_bitmap in groups.values() {
                            bitmap |= group_bitmap;
                        }
                    }
                    bitmap
                }
            }
            SetExpr::Order(name) => bitmap_or_empty(&self.order_sets_cache, name),
            SetExpr::And(children) => {
                let mut bitmap = self.universe_bitmap();
                for child in children {
                    bitmap &= self.eval_set(child);
                }
                bitmap
            }
            SetExpr::Or(children) => {
                let mut bitmap = RoaringBitmap::new();
                for child in children {
                    bitmap |= self.eval_set(child);
                }
                bitmap
            }
            SetExpr::Not(child) => {
                let mut bitmap = self.universe_bitmap();
                bitmap -= self.eval_set(child);
                bitmap
            }
        }
    }

    fn validate_children(
        &self,
        children: &[SetExpr],
        field: &str,
        path: &str,
    ) -> Result<()> {
        for (index, child) in children.iter().enumerate() {
            self.validate_set_at(child, &index_path(path, field, index))?;
        }
        Ok(())
    }

    fn universe_bitmap(&self) -> RoaringBitmap {
        self.entities.keys().copied().collect()
    }

    fn grouper_group_is_known(&self, grouper: &str, group: &str) -> bool {
        let listed = self
            .manifest
            .groupers
            .get(grouper)
            .is_some_and(|def| def.groups.iter().any(|name| name == group));
        let cached = self
            .groupers_cache
            .get(grouper)
            .is_some_and(|groups| groups.contains_key(group));

        listed || cached
    }
}

fn bitmap_or_empty(cache: &HashMap<String, RoaringBitmap>, key: &str) -> RoaringBitmap {
    match cache.get(key) {
        Some(bitmap) => bitmap.clone(),
        None => RoaringBitmap::new(),
    }
}

fn parse_set(value: &Value, path: &str) -> Result<SetExpr> {
    match value {
        Value::Bool(true) => Ok(SetExpr::True),
        Value::Bool(false) => Ok(SetExpr::False),
        Value::Object(map) => parse_set_object(map, path),
        other => bail!(
            "set expression at {}: expected a boolean or an object, got {}",
            object_label(path),
            json_type(other)
        ),
    }
}

fn parse_set_object(map: &Map<String, Value>, path: &str) -> Result<SetExpr> {
    let label = object_label(path);
    if map.is_empty() {
        bail!("set expression at {label}: an object must carry one form");
    }
    for key in map.keys() {
        if !matches!(
            key.as_str(),
            "media"
                | "id"
                | "filter"
                | "grouper"
                | "group"
                | "order"
                | "and"
                | "or"
                | "not"
        ) {
            bail!("set expression at {label}: unknown field '{key}'");
        }
    }

    if map.contains_key("media") {
        ensure_only(map, &["media", "id"], "media", path)?;
        let media = string_field(map, "media", path)?;
        let id = optional_string_field(map, "id", path)?;
        return Ok(SetExpr::Media { media, id });
    }
    if map.contains_key("filter") {
        ensure_only(map, &["filter"], "filter", path)?;
        return Ok(SetExpr::Filter(string_field(map, "filter", path)?));
    }
    if map.contains_key("grouper") {
        ensure_only(map, &["grouper", "group"], "grouper", path)?;
        let grouper = string_field(map, "grouper", path)?;
        let group = optional_string_field(map, "group", path)?;
        return Ok(SetExpr::Grouper { grouper, group });
    }
    if map.contains_key("order") {
        ensure_only(map, &["order"], "order", path)?;
        return Ok(SetExpr::Order(string_field(map, "order", path)?));
    }
    if map.contains_key("and") {
        ensure_only(map, &["and"], "and", path)?;
        return Ok(SetExpr::And(list_field(map, "and", path)?));
    }
    if map.contains_key("or") {
        ensure_only(map, &["or"], "or", path)?;
        return Ok(SetExpr::Or(list_field(map, "or", path)?));
    }
    if map.contains_key("not") {
        ensure_only(map, &["not"], "not", path)?;
        let child = map.get("not").expect("not key is present");
        return Ok(SetExpr::Not(Box::new(parse_set(
            child,
            &field_path(path, "not"),
        )?)));
    }
    if map.contains_key("id") {
        bail!("set expression at {label}: field 'id' requires 'media'");
    }
    if map.contains_key("group") {
        bail!("set expression at {label}: field 'group' requires 'grouper'");
    }

    bail!("set expression at {label}: an object must carry one form")
}

fn ensure_only(
    map: &Map<String, Value>,
    allowed: &[&str],
    form: &str,
    path: &str,
) -> Result<()> {
    for key in map.keys() {
        if !allowed.contains(&key.as_str()) {
            bail!(
                "set expression at {}: field '{key}' is not allowed with '{form}'",
                object_label(path)
            );
        }
    }
    Ok(())
}

fn string_field(map: &Map<String, Value>, field: &str, path: &str) -> Result<String> {
    let value = map.get(field).expect("field is present");
    let path = field_path(path, field);
    match value {
        Value::String(text) => Ok(text.clone()),
        other => bail!(
            "set expression at '{path}': expected a string, got {}",
            json_type(other)
        ),
    }
}

fn optional_string_field(
    map: &Map<String, Value>,
    field: &str,
    path: &str,
) -> Result<Option<String>> {
    if !map.contains_key(field) {
        return Ok(None);
    }

    string_field(map, field, path).map(Some)
}

fn list_field(map: &Map<String, Value>, field: &str, path: &str) -> Result<Vec<SetExpr>> {
    let value = map.get(field).expect("field is present");
    let Value::Array(items) = value else {
        bail!(
            "set expression at '{}': expected an array, got {}",
            field_path(path, field),
            json_type(value)
        );
    };

    let mut expressions = Vec::with_capacity(items.len());
    for (index, item) in items.iter().enumerate() {
        expressions.push(parse_set(item, &index_path(path, field, index))?);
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
        None => false,
        Some(Value::Bool(flag)) => *flag,
        Some(other) => bail!(
            "sequence at 'reverse': expected a boolean, got {}",
            json_type(other)
        ),
    };

    Ok(Sequence { order, reverse })
}

fn object_label(path: &str) -> String {
    if path.is_empty() {
        "root".to_string()
    } else {
        format!("'{path}'")
    }
}

fn field_path(path: &str, field: &str) -> String {
    if path.is_empty() {
        field.to_string()
    } else {
        format!("{path}.{field}")
    }
}

fn index_path(path: &str, field: &str, index: usize) -> String {
    if path.is_empty() {
        format!("{field}[{index}]")
    } else {
        format!("{path}.{field}[{index}]")
    }
}

fn json_type(value: &Value) -> &'static str {
    match value {
        Value::Null => "null",
        Value::Bool(_) => "boolean",
        Value::Number(_) => "number",
        Value::String(_) => "string",
        Value::Array(_) => "array",
        Value::Object(_) => "object",
    }
}
