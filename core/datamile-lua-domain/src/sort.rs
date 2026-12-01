//! Shared sort keys for every Lua sort hook (`d.order`, `d.shelf`, and
//! `d.media.node`).
//!
//! The module owns representation and validation only. Tie-breaking policy
//! belongs to each caller, because a logic sort breaks ties by entity id while
//! a node sort breaks them by location.

use std::cmp::Ordering;

use anyhow::{Result, bail};
use mlua::{Table, Value as LuaValue};
use serde::Serialize;
use serde_json::Value as JsonValue;

/// The two logic sections that carry sort keys.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SortSection {
    Orders,
    ShelfSorts,
}

impl SortSection {
    /// Key inside one entity's evaluated logic JSON.
    #[must_use]
    pub const fn field(self) -> &'static str {
        match self {
            Self::Orders => "orders",
            Self::ShelfSorts => "shelf_sorts",
        }
    }

    /// Name used in error messages.
    #[must_use]
    pub const fn unit(self) -> &'static str {
        match self {
            Self::Orders => "order",
            Self::ShelfSorts => "shelf",
        }
    }
}

/// `Forward` keeps the ascending order; `Reverse` flips the finished list.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SortOrder {
    Forward,
    Reverse,
}

/// One validated sort value.
///
/// `Tuple` is a flat list of scalars. Leading and middle `nil` slots in a Lua
/// list become `Null`; trailing `nil`s are dropped by Lua before inspection.
#[derive(Clone, Debug, Serialize)]
#[serde(untagged)]
pub enum SortKey {
    Null,
    Bool(bool),
    Number(i64),
    Float(f64),
    String(String),
    Tuple(Vec<Self>),
}

impl PartialEq for SortKey {
    fn eq(&self, other: &Self) -> bool {
        self.cmp(other) == Ordering::Equal
    }
}

impl Eq for SortKey {}

impl PartialOrd for SortKey {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for SortKey {
    fn cmp(&self, other: &Self) -> Ordering {
        match (self, other) {
            (Self::Number(_) | Self::Float(_), Self::Number(_) | Self::Float(_)) => {
                compare_numeric(self, other)
            }
            (Self::Bool(a), Self::Bool(b)) => a.cmp(b),
            (Self::String(a), Self::String(b)) => alphanumeric_sort::compare_str(a, b),
            (Self::Tuple(a), Self::Tuple(b)) => compare_tuples(a, b),
            _ => kind_rank(self).cmp(&kind_rank(other)),
        }
    }
}

/// Kind precedence for values of different kinds: bool < number < string <
/// tuple < null. `Null` last is the `NULLS LAST` rule.
const fn kind_rank(key: &SortKey) -> u8 {
    match key {
        SortKey::Bool(_) => 0,
        SortKey::Number(_) | SortKey::Float(_) => 1,
        SortKey::String(_) => 2,
        SortKey::Tuple(_) => 3,
        SortKey::Null => 4,
    }
}

fn compare_numeric(a: &SortKey, b: &SortKey) -> Ordering {
    match (a, b) {
        (SortKey::Number(a), SortKey::Number(b)) => a.cmp(b),
        _ => numeric_value(a)
            .partial_cmp(&numeric_value(b))
            .unwrap_or(Ordering::Equal),
    }
}

/// Only called with `Number` or `Float`, which are the numeric variants. The
/// other arm never runs; it keeps the helper total without a panic.
#[allow(
    clippy::cast_precision_loss,
    reason = "mixed integer/float keys compare as floats; metadata keys stay well below 2^53"
)]
const fn numeric_value(key: &SortKey) -> f64 {
    match key {
        SortKey::Number(value) => *value as f64,
        SortKey::Float(value) => *value,
        SortKey::Null | SortKey::Bool(_) | SortKey::String(_) | SortKey::Tuple(_) => 0.0,
    }
}

fn compare_tuples(a: &[SortKey], b: &[SortKey]) -> Ordering {
    for (left, right) in a.iter().zip(b.iter()) {
        let ordering = left.cmp(right);
        if ordering != Ordering::Equal {
            return ordering;
        }
    }

    // A shorter prefix sorts before its extension: `{1}` < `{1, 1}`.
    a.len().cmp(&b.len())
}

/// Converts one Lua value returned by a sort hook.
///
/// `owner` names the declaration that produced the value, for example
/// `order 'alpha'`, so a bad key points at the config line to fix.
pub fn lua_to_sort_key(value: &LuaValue, owner: &str) -> Result<SortKey> {
    match value {
        LuaValue::Nil => Ok(SortKey::Null),
        LuaValue::Boolean(flag) => Ok(SortKey::Bool(*flag)),
        LuaValue::Integer(number) => Ok(SortKey::Number(*number)),
        LuaValue::Number(number) => finite_float(*number, owner),
        LuaValue::String(text) => lua_string(text, owner),
        LuaValue::Table(table) => lua_list_to_sort_key(table, owner),
        other => bail!("{owner}: {} is not a sortable value", other.type_name()),
    }
}

fn finite_float(number: f64, owner: &str) -> Result<SortKey> {
    if !number.is_finite() {
        bail!("{owner}: sort key {number} is not finite");
    }

    Ok(SortKey::Float(number))
}

fn lua_string(text: &mlua::LuaString, owner: &str) -> Result<SortKey> {
    let text = text
        .to_str()
        .map_err(|_| anyhow::anyhow!("{owner}: sort string is not valid UTF-8"))?;

    Ok(SortKey::String(text.to_string()))
}

/// A sort list is a flat 1-based Lua sequence. `nil` holes survive as `Null`
/// slots up to the largest index, and `{}` means `Null`.
fn lua_list_to_sort_key(table: &Table, owner: &str) -> Result<SortKey> {
    let mut entries: Vec<(usize, LuaValue)> = Vec::new();
    let mut length = 0;

    for pair in table.pairs::<LuaValue, LuaValue>() {
        let (key, value) = pair.map_err(|err| anyhow::anyhow!("{owner}: {err}"))?;
        let Some(index) = list_index(&key) else {
            bail!(
                "{owner}: sort list key '{}' is not an integer >= 1",
                describe(&key)
            );
        };

        length = length.max(index);
        entries.push((index, value));
    }

    if length == 0 {
        return Ok(SortKey::Null);
    }

    let mut items = vec![SortKey::Null; length];
    for (index, value) in entries {
        items[index - 1] = lua_scalar_to_sort_key(&value, owner)?;
    }

    Ok(SortKey::Tuple(items))
}

fn list_index(key: &LuaValue) -> Option<usize> {
    match key {
        LuaValue::Integer(index) => {
            usize::try_from(*index).ok().filter(|index| *index >= 1)
        }
        _ => None,
    }
}

/// A list holds scalars only, so a table inside a list is a config bug.
fn lua_scalar_to_sort_key(value: &LuaValue, owner: &str) -> Result<SortKey> {
    if matches!(value, LuaValue::Table(_)) {
        bail!("{owner}: nested table is not a sortable value");
    }

    lua_to_sort_key(value, owner)
}

fn describe(value: &LuaValue) -> String {
    match value {
        LuaValue::Integer(number) => number.to_string(),
        LuaValue::Number(number) => number.to_string(),
        LuaValue::String(text) => text.to_string_lossy(),
        other => other.type_name().to_string(),
    }
}

/// Converts a sort key that already crossed the Lua boundary as JSON.
///
/// `evaluate_logic` validated the shape, so this only restores the typed form.
pub fn value_to_sort_key(value: &JsonValue) -> SortKey {
    match value {
        // An object never reaches here: the Lua boundary rejects it.
        JsonValue::Null | JsonValue::Object(_) => SortKey::Null,
        JsonValue::Bool(flag) => SortKey::Bool(*flag),
        JsonValue::Number(number) => number.as_i64().map_or_else(
            || SortKey::Float(number.as_f64().unwrap_or_default()),
            SortKey::Number,
        ),
        JsonValue::String(text) => SortKey::String(text.clone()),
        JsonValue::Array(items) => {
            SortKey::Tuple(items.iter().map(value_to_sort_key).collect())
        }
    }
}
