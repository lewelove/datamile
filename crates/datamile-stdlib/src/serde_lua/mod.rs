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
    let lua_value = lua.to_value_with(value, crate::serialize_options())?;
    mark_empty_objects(value, &lua_value, empty_dict_mt)?;

    Ok(lua_value)
}

fn mark_empty_objects(
    value: &Value,
    lua_value: &LuaValue,
    empty_dict_mt: &Table,
) -> mlua::Result<()> {
    match value {
        Value::Object(map) => {
            let LuaValue::Table(table) = lua_value else {
                return Ok(());
            };
            if map.is_empty() {
                table.set_metatable(Some(empty_dict_mt.clone()))?;
                return Ok(());
            }
            for (key, item) in map {
                let child: LuaValue = table.raw_get(key.as_str())?;
                mark_empty_objects(item, &child, empty_dict_mt)?;
            }
        }
        Value::Array(items) => {
            let LuaValue::Table(table) = lua_value else {
                return Ok(());
            };
            for (index, item) in items.iter().enumerate() {
                let child: LuaValue = table.raw_get(index + 1)?;
                mark_empty_objects(item, &child, empty_dict_mt)?;
            }
        }
        Value::Null
        | Value::Bool(_)
        | Value::Integer(_)
        | Value::Float(_)
        | Value::String(_) => {}
    }

    Ok(())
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

    Ok(Value::deserialize(document)?)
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

    Ok(toml::to_string_pretty(&TomlValue(value))?)
}

struct TomlValue<'a>(&'a Value);

impl serde::Serialize for TomlValue<'_> {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        use serde::ser::{SerializeMap, SerializeSeq};

        match self.0 {
            Value::Null => Err(serde::ser::Error::custom("cannot encode null as TOML")),
            Value::Bool(flag) => serializer.serialize_bool(*flag),
            Value::Integer(number) => serializer.serialize_i64(*number),
            Value::Float(number) => serializer.serialize_f64(*number),
            Value::String(text) => serializer.serialize_str(text),
            Value::Array(items) => {
                let mut seq = serializer.serialize_seq(Some(items.len()))?;
                for item in items {
                    if item.is_null() {
                        return Err(serde::ser::Error::custom(
                            "cannot encode null inside a TOML array",
                        ));
                    }
                    seq.serialize_element(&TomlValue(item))?;
                }
                seq.end()
            }
            Value::Object(map) => {
                let mut entries = serializer.serialize_map(Some(map.len()))?;
                for (key, item) in map {
                    if item.is_null() {
                        continue;
                    }
                    entries.serialize_entry(key, &TomlValue(item))?;
                }
                entries.end()
            }
        }
    }
}
