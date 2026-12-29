//! One Lua <-> JSON/TOML value tree.
//!
//! `d.json`, `d.toml` and the `d.fs` readers all go through this module, so a
//! Lua table means the same thing everywhere: a contiguous 1-based sequence is
//! an array, any other table is a map, and `d.tbl.empty_dict()` is an empty
//! map.
//!
//! The tree is format-neutral on purpose. It holds a non-finite float, which
//! TOML allows and JSON does not, so a TOML `inf` survives a decode instead of
//! turning into a missing key. Only the JSON writer refuses one.

#[cfg(test)]
mod tests;

use std::collections::{BTreeMap, BTreeSet};

use anyhow::Result as AnyResult;
use mlua::{Function, Lua, LuaSerdeExt, Table, Value as LuaValue};
use serde::{Deserialize, Serialize};

/// The marker key `helpers.lua` puts on the `empty_dict` metatable.
const EMPTY_DICT_MARKER: &str = "__is_empty_dict";

/// Reads a document from text.
pub(crate) type Parser = fn(&str) -> AnyResult<Value>;

/// Writes a document as text.
pub(crate) type Writer = fn(&Value) -> AnyResult<String>;

/// A value tree every supported format can be read into and written from.
///
/// Object keys live in a `BTreeMap`, so every encoder writes them in the same
/// sorted order without a second sorting pass.
#[derive(Debug, Deserialize, PartialEq, Serialize)]
#[serde(untagged)]
pub(crate) enum Value {
    Null,
    Bool(bool),
    Integer(i64),
    Float(f64),
    String(String),
    Array(Vec<Value>),
    Object(BTreeMap<String, Value>),
}

impl Value {
    fn is_object(&self) -> bool {
        matches!(self, Self::Object(_))
    }

    fn is_null(&self) -> bool {
        matches!(self, Self::Null)
    }
}

/// Builds a `d.*.decode` function from a parser.
pub(crate) fn decoder(
    lua: &Lua,
    empty_dict_mt: &Table,
    parse: Parser,
) -> mlua::Result<Function> {
    let empty_dict_mt = empty_dict_mt.clone();

    lua.create_function(move |lua: &Lua, text: String| {
        let tree = parse(&text)?;

        to_lua(lua, &tree, &empty_dict_mt)
    })
}

/// Builds a `d.*.encode` function from a writer.
pub(crate) fn encoder(lua: &Lua, write: Writer) -> mlua::Result<Function> {
    lua.create_function(move |_lua: &Lua, value: LuaValue| {
        let tree = from_lua(value)?;

        Ok(write(&tree)?)
    })
}

/// Converts a Lua value into the tree.
///
/// `nil` becomes `Null`. A table becomes an array when its keys are exactly
/// `1..=#tbl`, and a map otherwise; an `empty_dict` is always a map. Any other
/// value type is an error.
pub(crate) fn from_lua(value: LuaValue) -> mlua::Result<Value> {
    let mut visiting = BTreeSet::new();

    from_lua_inner(value, &mut visiting)
}

fn from_lua_inner(
    value: LuaValue,
    visiting: &mut BTreeSet<*const std::ffi::c_void>,
) -> mlua::Result<Value> {
    match value {
        LuaValue::Nil => Ok(Value::Null),
        LuaValue::Boolean(flag) => Ok(Value::Bool(flag)),
        LuaValue::Integer(number) => Ok(Value::Integer(number)),
        LuaValue::Number(number) => Ok(Value::Float(number)),
        LuaValue::String(text) => Ok(Value::String(text.to_str()?.to_string())),
        LuaValue::Table(tbl) => {
            let pointer = tbl.to_pointer();
            if !visiting.insert(pointer) {
                return Err(mlua::Error::runtime("cannot encode a recursive table"));
            }
            let result = from_lua_table(&tbl, visiting);
            visiting.remove(&pointer);
            result
        }
        other => Err(mlua::Error::runtime(format!(
            "cannot encode a {} value",
            other.type_name()
        ))),
    }
}

/// Converts a Lua table into an array or a map.
fn from_lua_table(
    tbl: &Table,
    visiting: &mut BTreeSet<*const std::ffi::c_void>,
) -> mlua::Result<Value> {
    if is_empty_dict(tbl)? {
        return Ok(Value::Object(BTreeMap::new()));
    }

    let raw_len = tbl.raw_len();
    let mut pair_count = 0;
    let mut is_sequence = true;

    for pair in tbl.pairs::<LuaValue, LuaValue>() {
        let (key, _) = pair?;
        pair_count += 1;

        let index = match key {
            LuaValue::Integer(number) => usize::try_from(number).ok(),
            _ => None,
        };

        if !index.is_some_and(|index| (1..=raw_len).contains(&index)) {
            is_sequence = false;
        }
    }

    if pair_count == 0 {
        return Ok(Value::Array(Vec::new()));
    }

    if is_sequence && pair_count == raw_len {
        return sequence_from_lua(tbl, raw_len, visiting);
    }

    let mut map = BTreeMap::new();

    for pair in tbl.pairs::<LuaValue, LuaValue>() {
        let (key, value) = pair?;
        map.insert(object_key(&key)?, from_lua_inner(value, visiting)?);
    }

    Ok(Value::Object(map))
}

/// Reads the array part of a table that is a contiguous 1-based sequence.
fn sequence_from_lua(
    tbl: &Table,
    length: usize,
    visiting: &mut BTreeSet<*const std::ffi::c_void>,
) -> mlua::Result<Value> {
    let mut items = Vec::with_capacity(length);

    for index in 1..=length {
        items.push(from_lua_inner(tbl.raw_get(index)?, visiting)?);
    }

    Ok(Value::Array(items))
}

/// True when `tbl` carries the `d.tbl.empty_dict()` marker.
fn is_empty_dict(tbl: &Table) -> mlua::Result<bool> {
    let Some(metatable) = tbl.metatable() else {
        return Ok(false);
    };

    let marker: Option<bool> = metatable.raw_get(EMPTY_DICT_MARKER)?;

    Ok(marker == Some(true))
}

/// Turns a table key into the object key every format shares.
///
/// Only string and integer keys have a natural text form. A boolean or table
/// key is an error, because a guessed name would be silently wrong.
fn object_key(key: &LuaValue) -> mlua::Result<String> {
    match key {
        LuaValue::String(text) => Ok(text.to_str()?.to_string()),
        LuaValue::Integer(number) => Ok(number.to_string()),
        other => Err(mlua::Error::runtime(format!(
            "cannot encode a {} table key",
            other.type_name()
        ))),
    }
}

/// Converts the tree back into Lua values.
///
/// An empty object becomes a table carrying `empty_dict_mt`, so
/// `decode -> encode` keeps `{}` a map and `[]` an array.
pub(crate) fn to_lua(
    lua: &Lua,
    value: &Value,
    empty_dict_mt: &Table,
) -> mlua::Result<LuaValue> {
    match value {
        Value::Null => Ok(LuaValue::Nil),
        Value::Bool(flag) => Ok(LuaValue::Boolean(*flag)),
        Value::Integer(number) => Ok(LuaValue::Integer(*number)),
        Value::Float(number) => Ok(LuaValue::Number(*number)),
        Value::String(text) => Ok(LuaValue::String(lua.create_string(text)?)),
        Value::Array(items) => array_to_lua(lua, items, empty_dict_mt),
        Value::Object(map) => object_to_lua(lua, map, empty_dict_mt),
    }
}

/// Converts an array node into a 1-based Lua table.
fn array_to_lua(
    lua: &Lua,
    items: &[Value],
    empty_dict_mt: &Table,
) -> mlua::Result<LuaValue> {
    let tbl = lua.create_table_with_capacity(items.len(), 0)?;

    for (index, item) in items.iter().enumerate() {
        tbl.raw_set(index + 1, to_lua(lua, item, empty_dict_mt)?)?;
    }
    if items.is_empty() {
        tbl.set_metatable(Some(lua.array_metatable()))?;
    }

    Ok(LuaValue::Table(tbl))
}

/// Converts an object node into a Lua table, marking an empty one as a map.
fn object_to_lua(
    lua: &Lua,
    map: &BTreeMap<String, Value>,
    empty_dict_mt: &Table,
) -> mlua::Result<LuaValue> {
    let tbl = lua.create_table_with_capacity(0, map.len())?;

    if map.is_empty() {
        tbl.set_metatable(Some(empty_dict_mt.clone()))?;
    }

    for (key, item) in map {
        tbl.raw_set(key.as_str(), to_lua(lua, item, empty_dict_mt)?)?;
    }

    Ok(LuaValue::Table(tbl))
}

/// Parses JSON text into the tree.
pub(crate) fn from_json(text: &str) -> AnyResult<Value> {
    Ok(serde_json::from_str(text)?)
}

/// Converts a parsed JSON document into the tree.
pub(crate) fn from_json_value(value: serde_json::Value) -> AnyResult<Value> {
    Ok(serde_json::from_value(value)?)
}

/// Writes the tree as JSON text.
///
/// A non-finite float is an error: JSON has no syntax for one.
pub(crate) fn to_json(value: &Value) -> AnyResult<String> {
    if has_non_finite(value) {
        anyhow::bail!("cannot encode a non-finite number as JSON");
    }

    Ok(serde_json::to_string(value)?)
}

fn has_non_finite(value: &Value) -> bool {
    match value {
        Value::Float(number) => !number.is_finite(),
        Value::Array(items) => items.iter().any(has_non_finite),
        Value::Object(map) => map.values().any(has_non_finite),
        Value::Null | Value::Bool(_) | Value::Integer(_) | Value::String(_) => false,
    }
}

/// Parses TOML text into the tree.
pub(crate) fn from_toml(text: &str) -> AnyResult<Value> {
    let document: toml::Value = toml::from_str(text)?;

    Ok(toml_to_value(document))
}

/// Converts a parsed TOML document into the tree.
///
/// A TOML datetime becomes a string, because Lua has no datetime type.
fn toml_to_value(value: toml::Value) -> Value {
    match value {
        toml::Value::String(text) => Value::String(text),
        toml::Value::Integer(number) => Value::Integer(number),
        toml::Value::Float(number) => Value::Float(number),
        toml::Value::Boolean(flag) => Value::Bool(flag),
        toml::Value::Datetime(datetime) => Value::String(datetime.to_string()),
        toml::Value::Array(items) => {
            Value::Array(items.into_iter().map(toml_to_value).collect())
        }
        toml::Value::Table(table) => {
            let mut out = BTreeMap::new();

            for (key, item) in table {
                out.insert(key, toml_to_value(item));
            }

            Value::Object(out)
        }
    }
}

/// Writes the tree as TOML text.
///
/// The root must be a map: TOML has no root array. A `null` field is omitted,
/// never written as an empty string. A `null` inside an array is an error,
/// because TOML arrays cannot hold one.
pub(crate) fn to_toml(value: &Value) -> AnyResult<String> {
    if !value.is_object() {
        anyhow::bail!("cannot encode a list or scalar as a TOML root");
    }

    let document = toml_from_value(value)?;

    Ok(toml::to_string_pretty(&document)?)
}

/// Converts the tree into a TOML document.
fn toml_from_value(value: &Value) -> AnyResult<toml::Value> {
    match value {
        Value::Null => anyhow::bail!("cannot encode null as TOML"),
        Value::Bool(flag) => Ok(toml::Value::Boolean(*flag)),
        Value::Integer(number) => Ok(toml::Value::Integer(*number)),
        Value::Float(number) => Ok(toml::Value::Float(*number)),
        Value::String(text) => Ok(toml::Value::String(text.clone())),
        Value::Array(items) => array_to_toml(items),
        Value::Object(map) => Ok(toml::Value::Table(object_to_toml(map)?)),
    }
}

/// Converts an array node, refusing a `null` element.
fn array_to_toml(items: &[Value]) -> AnyResult<toml::Value> {
    let mut out = Vec::with_capacity(items.len());

    for item in items {
        if item.is_null() {
            anyhow::bail!("cannot encode null inside a TOML array");
        }

        out.push(toml_from_value(item)?);
    }

    Ok(toml::Value::Array(out))
}

/// Converts an object node, dropping `null` fields.
fn object_to_toml(map: &BTreeMap<String, Value>) -> AnyResult<toml::Table> {
    let mut table = toml::Table::new();

    for (key, item) in map {
        if item.is_null() {
            continue;
        }

        table.insert(key.clone(), toml_from_value(item)?);
    }

    Ok(table)
}
