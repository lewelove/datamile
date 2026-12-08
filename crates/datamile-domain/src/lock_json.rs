//! Decodes one stored lock JSON envelope into Lua values.
//!
//! The index keeps every compiled lock as the exact JSON text written to disk.
//! Logic evaluation needs only the inner `<media_type>` entity, so this module
//! reads that text once and builds the Lua tables while the JSON parser walks
//! it. No typed lock tree and no `serde_json::Value` tree stand in between.

use std::fmt;

use anyhow::Result;
use mlua::{Lua, Table, Value};
use serde::de::{
    self, DeserializeSeed, Deserializer, Error as _, IgnoredAny, MapAccess, SeqAccess,
    Visitor,
};

/// Decodes `raw_json` into the entity table stored under the `media_type` key.
///
/// The envelope must be a JSON object with exactly one key, and that key must
/// equal `media_type`. For example, `album` accepts
/// `{"album": {"id": "A", "tags": {"title": "Abbey Road"}}}` and rejects
/// `{"book": {}}`, `{}`, `{"album": {}, "book": {}}` and broken JSON. A lock
/// that fails this check is reported, because a hook would otherwise read the
/// wrong entity or none.
pub(crate) fn decode_lock(lua: &Lua, media_type: &str, raw_json: &str) -> Result<Table> {
    let mut deserializer = serde_json::Deserializer::from_str(raw_json);
    let envelope = Envelope { lua, media_type };
    let entity = envelope
        .deserialize(&mut deserializer)
        .map_err(anyhow::Error::from)?;
    deserializer.end().map_err(anyhow::Error::from)?;

    Ok(entity)
}

/// The outer single-key envelope: `{ "<media_type>": <entity> }`.
struct Envelope<'a, 'b> {
    lua: &'a Lua,
    media_type: &'b str,
}

impl<'de> DeserializeSeed<'de> for Envelope<'_, '_> {
    type Value = Table;

    fn deserialize<D>(self, deserializer: D) -> Result<Self::Value, D::Error>
    where
        D: Deserializer<'de>,
    {
        deserializer.deserialize_map(self)
    }
}

impl<'de> Visitor<'de> for Envelope<'_, '_> {
    type Value = Table;

    fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            formatter,
            "a lock envelope with one '{}' key",
            self.media_type
        )
    }

    fn visit_map<M>(self, mut map: M) -> Result<Self::Value, M::Error>
    where
        M: MapAccess<'de>,
    {
        let Some(key) = map.next_key::<String>()? else {
            return Err(de::Error::custom(format!(
                "the lock envelope is empty, expected one '{}' key",
                self.media_type
            )));
        };

        if key != self.media_type {
            return Err(de::Error::custom(format!(
                "the lock envelope names '{key}', expected '{}'",
                self.media_type
            )));
        }

        let value = map.next_value_seed(LuaValue { lua: self.lua })?;

        if map.next_key::<IgnoredAny>()?.is_some() {
            return Err(de::Error::custom(format!(
                "the lock envelope must hold only the '{}' key",
                self.media_type
            )));
        }

        let Value::Table(entity) = value else {
            return Err(de::Error::custom(format!(
                "the '{}' lock value must be a JSON object",
                self.media_type
            )));
        };

        Ok(entity)
    }
}

/// Builds one Lua value from the JSON value the parser is reading.
///
/// JSON objects become Lua tables keyed by text, and JSON arrays become Lua
/// tables keyed from 1. A JSON `null` becomes Lua `nil`, so an object key is
/// absent, the same as an omitted field. A `null` inside an array is dropped
/// and the later items move up, so the list has no holes for `#` or `ipairs`.
struct LuaValue<'a> {
    lua: &'a Lua,
}

impl<'de> DeserializeSeed<'de> for LuaValue<'_> {
    type Value = Value;

    fn deserialize<D>(self, deserializer: D) -> Result<Self::Value, D::Error>
    where
        D: Deserializer<'de>,
    {
        deserializer.deserialize_any(self)
    }
}

impl<'de> Visitor<'de> for LuaValue<'_> {
    type Value = Value;

    fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("a JSON value")
    }

    fn visit_bool<E>(self, value: bool) -> Result<Self::Value, E>
    where
        E: de::Error,
    {
        Ok(Value::Boolean(value))
    }

    fn visit_i64<E>(self, value: i64) -> Result<Self::Value, E>
    where
        E: de::Error,
    {
        Ok(Value::Integer(value))
    }

    fn visit_u64<E>(self, value: u64) -> Result<Self::Value, E>
    where
        E: de::Error,
    {
        // Lua integers are signed. A value above `i64::MAX` is rare in a lock,
        // so it keeps its magnitude as a float instead of failing the reload.
        // This matches how `mlua` converts a `u64` that is too large.
        match i64::try_from(value) {
            Ok(integer) => Ok(Value::Integer(integer)),
            Err(_) => Ok(Value::Number(value as f64)),
        }
    }

    fn visit_f64<E>(self, value: f64) -> Result<Self::Value, E>
    where
        E: de::Error,
    {
        Ok(Value::Number(value))
    }

    fn visit_str<E>(self, value: &str) -> Result<Self::Value, E>
    where
        E: de::Error,
    {
        let text = self.lua.create_string(value).map_err(E::custom)?;

        Ok(Value::String(text))
    }

    fn visit_string<E>(self, value: String) -> Result<Self::Value, E>
    where
        E: de::Error,
    {
        self.visit_str(&value)
    }

    fn visit_none<E>(self) -> Result<Self::Value, E>
    where
        E: de::Error,
    {
        Ok(Value::Nil)
    }

    fn visit_unit<E>(self) -> Result<Self::Value, E>
    where
        E: de::Error,
    {
        Ok(Value::Nil)
    }

    fn visit_some<D>(self, deserializer: D) -> Result<Self::Value, D::Error>
    where
        D: Deserializer<'de>,
    {
        LuaValue { lua: self.lua }.deserialize(deserializer)
    }

    fn visit_seq<A>(self, mut seq: A) -> Result<Self::Value, A::Error>
    where
        A: SeqAccess<'de>,
    {
        let table = self.lua.create_table().map_err(A::Error::custom)?;
        let mut index = 0;

        while let Some(value) = seq.next_element_seed(LuaValue { lua: self.lua })? {
            if value.is_nil() {
                continue;
            }

            index += 1;
            table.set(index, value).map_err(A::Error::custom)?;
        }

        Ok(Value::Table(table))
    }

    fn visit_map<A>(self, mut map: A) -> Result<Self::Value, A::Error>
    where
        A: MapAccess<'de>,
    {
        let table = self.lua.create_table().map_err(A::Error::custom)?;

        while let Some(key) = map.next_key::<String>()? {
            let value = map.next_value_seed(LuaValue { lua: self.lua })?;
            if !value.is_nil() {
                table.set(key, value).map_err(A::Error::custom)?;
            }
        }

        Ok(Value::Table(table))
    }
}
