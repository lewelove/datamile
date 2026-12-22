//! Converts a Lua sort value into the shared [`SortKey`].
//!
//! The key type and its ordering live in `datamile-logic`; this module only
//! owns the Lua boundary: shape checks and the error text that names the
//! declaration which produced a bad value.

use anyhow::{Context, Result, bail};
use datamile_logic::SortKey;
use mlua::{Table, Value as LuaValue};

const ORDER_EXPECTED: &str = "strings, finite numbers, or nil";

/// Converts one packed Order sort tuple into a [`SortKey`].
///
/// The Lua logic layer packs every return value as `{ n = count, ... }`, so the
/// count keeps trailing `nil` slots that a plain Lua list would drop.
pub(crate) fn lua_order_to_sort_key(value: &LuaValue, owner: &str) -> Result<SortKey> {
    let LuaValue::Table(table) = value else {
        bail!(
            "{owner}: sort returned a {}, expected {ORDER_EXPECTED}",
            value.type_name()
        );
    };

    let length: i64 = table
        .get("n")
        .with_context(|| format!("{owner}: sort tuple has no length"))?;
    let length = usize::try_from(length)
        .map_err(|_| anyhow::anyhow!("{owner}: sort tuple length {length} is invalid"))?;

    let mut items = Vec::with_capacity(length);
    for index in 1..=length {
        let slot: LuaValue = table.get(index)?;
        items.push(order_slot_to_sort_key(&slot, owner)?);
    }

    let key = SortKey::Tuple(items);
    if key.is_keyless() {
        return Ok(SortKey::Null);
    }

    Ok(key)
}

/// Converts one slot of an Order tuple.
fn order_slot_to_sort_key(value: &LuaValue, owner: &str) -> Result<SortKey> {
    match value {
        LuaValue::Nil | LuaValue::Integer(_) | LuaValue::String(_) => {
            lua_to_sort_key(value, owner)
        }
        LuaValue::Number(number) if number.is_finite() => lua_to_sort_key(value, owner),
        LuaValue::Number(_) => {
            bail!("{owner}: sort returned a non-finite number, expected {ORDER_EXPECTED}")
        }
        other => bail!(
            "{owner}: sort returned a {}, expected {ORDER_EXPECTED}",
            other.type_name()
        ),
    }
}

/// Converts one Lua value returned by a shelf or node sort hook.
///
/// `owner` names the declaration that produced the value, for example
/// `shelf 'recent'`, so a bad key points at the config line to fix.
pub(crate) fn lua_to_sort_key(value: &LuaValue, owner: &str) -> Result<SortKey> {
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
