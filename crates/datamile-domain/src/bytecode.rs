//! Builds Lua bytecode chunks from a stored Lock text.
//!
//! The JSON parser writes Lua source directly, so no `serde_json::Value` tree
//! or typed Lock stands between the stored text and the chunk. The same pass
//! captures the source of every requested read path, so one parse produces the
//! full-lock source and all read-chunk sources.
//!
//! A JSON `null` becomes Lua `nil`. Object keys with `null` are omitted and
//! array items with `null` are dropped, so later array items move up. This is
//! the same shape the direct Lock decoder produces.

use std::collections::BTreeMap;
use std::fmt::{self, Write as _};

use anyhow::{Context, Result};
use datamile_lock::{Step, Steps};
use datamile_logic::{BytecodeChunk, EntityChunks};
use mlua::Lua;
use serde::de::{
    self, DeserializeSeed, Deserializer, IgnoredAny, MapAccess, SeqAccess, Visitor,
};

use crate::lua_vm::MediaVm;

impl MediaVm {
    /// Builds one Entity's full-lock chunk and read chunks from its Lock text.
    pub(crate) fn build_entity_chunks(
        &self,
        media_type: &str,
        raw_json: &str,
    ) -> Result<EntityChunks> {
        let manifest = self
            .manifest
            .as_ref()
            .context("the Lua VM has no loaded configuration")?;
        let reads = manifest.read_locators_for(media_type)?;
        let sources = emit_sources(media_type, raw_json, &reads)?;
        let full_lock = compile_source(&self.lua, &sources.full)?;
        let read_chunks = compile_read_chunks(&self.lua, &reads, &sources.reads)?;

        Ok(EntityChunks::new(full_lock, read_chunks))
    }

    /// Builds only the read chunks for one Entity.
    ///
    /// A reload uses this to add chunks for new reads without recompiling the
    /// full-lock chunk it already holds.
    pub fn build_read_chunks(
        &self,
        media_type: &str,
        raw_json: &str,
        read_locators: &BTreeMap<String, Steps>,
    ) -> Result<BTreeMap<String, BytecodeChunk>> {
        self.manifest
            .as_ref()
            .context("the Lua VM has no loaded configuration")?;
        let sources = emit_sources(media_type, raw_json, read_locators)?;

        compile_read_chunks(&self.lua, read_locators, &sources.reads)
    }
}

/// Lua sources for one Entity: the full envelope and every read that landed.
struct EmittedSources {
    full: String,
    reads: BTreeMap<String, String>,
}

fn emit_sources(
    media_type: &str,
    raw_json: &str,
    read_locators: &BTreeMap<String, Steps>,
) -> Result<EmittedSources> {
    let mut read_paths: BTreeMap<Steps, Vec<String>> = BTreeMap::new();
    for (read, steps) in read_locators {
        read_paths
            .entry(steps.clone())
            .or_default()
            .push(read.clone());
    }

    let mut emitter = Emitter::new(&read_paths);
    let mut deserializer = serde_json::Deserializer::from_str(raw_json);
    {
        let envelope = Envelope {
            emitter: &mut emitter,
            media_type,
        };
        envelope
            .deserialize(&mut deserializer)
            .map_err(anyhow::Error::from)
            .context("Failed to parse the stored lock for bytecode chunks")?;
    }
    deserializer
        .end()
        .map_err(anyhow::Error::from)
        .context("Failed to parse the stored lock for bytecode chunks")?;

    Ok(EmittedSources {
        full: emitter.full,
        reads: emitter.results,
    })
}

fn compile_read_chunks(
    lua: &Lua,
    read_locators: &BTreeMap<String, Steps>,
    fragments: &BTreeMap<String, String>,
) -> Result<BTreeMap<String, BytecodeChunk>> {
    let mut chunks = BTreeMap::new();
    for read in read_locators.keys() {
        let source = match fragments.get(read) {
            Some(fragment) => format!("return {fragment}"),
            None => "return nil".to_string(),
        };
        chunks.insert(read.clone(), compile_source(lua, &source)?);
    }

    Ok(chunks)
}

fn compile_source(lua: &Lua, source: &str) -> Result<BytecodeChunk> {
    let function = lua
        .load(source)
        .set_name("lock_chunk")
        .into_function()
        .context("Failed to compile a lock bytecode chunk")?;

    Ok(BytecodeChunk::from_bytes(function.dump(true)))
}

/// One emitted value and whether it was an object.
struct Emitted {
    wrote: bool,
    object: bool,
}

impl Emitted {
    fn value() -> Self {
        Self {
            wrote: true,
            object: false,
        }
    }

    fn object() -> Self {
        Self {
            wrote: true,
            object: true,
        }
    }

    fn null() -> Self {
        Self {
            wrote: false,
            object: false,
        }
    }
}

/// Output lengths before one JSON item, so a `null` can undo the item.
struct Mark {
    full_len: usize,
    active_lens: Vec<usize>,
}

/// One active read capture while its subtree is being emitted.
struct ActiveCapture {
    reads: Vec<String>,
    source: String,
}

/// Writes one Lua source string into the full source and every active capture.
struct Emitter<'a> {
    full: String,
    read_paths: &'a BTreeMap<Steps, Vec<String>>,
    results: BTreeMap<String, String>,
    active: Vec<ActiveCapture>,
    path: Steps,
}

impl<'a> Emitter<'a> {
    fn new(read_paths: &'a BTreeMap<Steps, Vec<String>>) -> Self {
        Self {
            full: String::new(),
            read_paths,
            results: BTreeMap::new(),
            active: Vec::new(),
            path: Vec::new(),
        }
    }

    fn write(&mut self, text: &str) {
        self.full.push_str(text);
        for capture in &mut self.active {
            capture.source.push_str(text);
        }
    }

    fn start_capture(&mut self) -> usize {
        let before = self.active.len();
        let Some(reads) = self.read_paths.get(&self.path) else {
            return before;
        };
        self.active.push(ActiveCapture {
            reads: reads.clone(),
            source: String::new(),
        });
        before
    }

    fn finish_capture(&mut self, before: usize) {
        if self.active.len() <= before {
            return;
        }
        let Some(capture) = self.active.pop() else {
            return;
        };
        if capture.source.is_empty() {
            return;
        }
        for read in capture.reads {
            self.results.insert(read, capture.source.clone());
        }
    }

    fn mark(&self) -> Mark {
        Mark {
            full_len: self.full.len(),
            active_lens: self
                .active
                .iter()
                .map(|capture| capture.source.len())
                .collect(),
        }
    }

    fn restore(&mut self, mark: Mark) {
        self.full.truncate(mark.full_len);
        for (capture, len) in self.active.iter_mut().zip(mark.active_lens) {
            capture.source.truncate(len);
        }
    }
}

/// The outer single-key envelope: `{ "<media_type>": <entity> }`.
struct Envelope<'a, 'b> {
    emitter: &'a mut Emitter<'b>,
    media_type: &'a str,
}

impl<'de> DeserializeSeed<'de> for Envelope<'_, '_> {
    type Value = ();

    fn deserialize<D>(self, deserializer: D) -> Result<Self::Value, D::Error>
    where
        D: Deserializer<'de>,
    {
        deserializer.deserialize_map(self)
    }
}

impl<'de> Visitor<'de> for Envelope<'_, '_> {
    type Value = ();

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

        self.emitter.full.push_str("return { [");
        self.emitter
            .full
            .push_str(&lua_string_literal(self.media_type));
        self.emitter.full.push_str("] = ");

        let before = self.emitter.start_capture();
        let emitted = map.next_value_seed(EmitValue {
            emitter: &mut *self.emitter,
        })?;
        self.emitter.finish_capture(before);

        if !emitted.object {
            return Err(de::Error::custom(format!(
                "the '{}' lock value must be a JSON object",
                self.media_type
            )));
        }

        if map.next_key::<IgnoredAny>()?.is_some() {
            return Err(de::Error::custom(format!(
                "the lock envelope must hold only the '{}' key",
                self.media_type
            )));
        }

        self.emitter.full.push_str(" }");
        Ok(())
    }
}

/// Emits one JSON value into the active Lua source buffers.
struct EmitValue<'a, 'b> {
    emitter: &'a mut Emitter<'b>,
}

impl<'de> DeserializeSeed<'de> for EmitValue<'_, '_> {
    type Value = Emitted;

    fn deserialize<D>(self, deserializer: D) -> Result<Self::Value, D::Error>
    where
        D: Deserializer<'de>,
    {
        deserializer.deserialize_any(self)
    }
}

impl<'de> Visitor<'de> for EmitValue<'_, '_> {
    type Value = Emitted;

    fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("a JSON value")
    }

    fn visit_bool<E>(self, value: bool) -> Result<Self::Value, E>
    where
        E: de::Error,
    {
        self.emitter.write(if value { "true" } else { "false" });
        Ok(Emitted::value())
    }

    fn visit_i64<E>(self, value: i64) -> Result<Self::Value, E>
    where
        E: de::Error,
    {
        self.emitter.write(&value.to_string());
        Ok(Emitted::value())
    }

    fn visit_u64<E>(self, value: u64) -> Result<Self::Value, E>
    where
        E: de::Error,
    {
        if let Ok(integer) = i64::try_from(value) {
            self.emitter.write(&integer.to_string());
        } else {
            let number = value as f64;
            self.emitter.write(&format!("{number:?}"));
        }
        Ok(Emitted::value())
    }

    fn visit_f64<E>(self, value: f64) -> Result<Self::Value, E>
    where
        E: de::Error,
    {
        self.emitter.write(&format!("{value:?}"));
        Ok(Emitted::value())
    }

    fn visit_str<E>(self, value: &str) -> Result<Self::Value, E>
    where
        E: de::Error,
    {
        let literal = lua_string_literal(value);
        self.emitter.write(&literal);
        Ok(Emitted::value())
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
        Ok(Emitted::null())
    }

    fn visit_unit<E>(self) -> Result<Self::Value, E>
    where
        E: de::Error,
    {
        Ok(Emitted::null())
    }

    fn visit_some<D>(self, deserializer: D) -> Result<Self::Value, D::Error>
    where
        D: Deserializer<'de>,
    {
        EmitValue {
            emitter: self.emitter,
        }
        .deserialize(deserializer)
    }

    fn visit_seq<A>(self, mut seq: A) -> Result<Self::Value, A::Error>
    where
        A: SeqAccess<'de>,
    {
        self.emitter.write("{");
        let mut index = 0usize;
        let mut first = true;

        loop {
            let candidate = index + 1;
            let mark = self.emitter.mark();
            if !first {
                self.emitter.write(",");
            }
            self.emitter.path.push(Step::Index(candidate));
            let before = self.emitter.start_capture();
            let next = seq.next_element_seed(EmitValue {
                emitter: &mut *self.emitter,
            })?;
            self.emitter.finish_capture(before);
            self.emitter.path.pop();

            let Some(emitted) = next else {
                self.emitter.restore(mark);
                break;
            };
            if emitted.wrote {
                index = candidate;
                first = false;
            } else {
                self.emitter.restore(mark);
            }
        }

        self.emitter.write("}");
        Ok(Emitted::value())
    }

    fn visit_map<A>(self, mut map: A) -> Result<Self::Value, A::Error>
    where
        A: MapAccess<'de>,
    {
        self.emitter.write("{");
        let mut first = true;

        loop {
            let mark = self.emitter.mark();
            let Some(key) = map.next_key::<String>()? else {
                break;
            };

            if !first {
                self.emitter.write(",");
            }
            self.emitter.write("[");
            self.emitter.write(&lua_string_literal(&key));
            self.emitter.write("]=");
            self.emitter.path.push(Step::Key(key));
            let before = self.emitter.start_capture();
            let emitted = map.next_value_seed(EmitValue {
                emitter: &mut *self.emitter,
            })?;
            self.emitter.finish_capture(before);
            self.emitter.path.pop();

            if emitted.wrote {
                first = false;
            } else {
                self.emitter.restore(mark);
            }
        }

        self.emitter.write("}");
        Ok(Emitted::object())
    }
}

/// One string as a Lua literal with the same bytes the JSON text held.
fn lua_string_literal(text: &str) -> String {
    let mut out = String::with_capacity(text.len() + 2);
    out.push('"');
    for ch in text.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            ch if (ch as u32) < 0x20 || ch == '\u{7f}' => {
                write!(&mut out, "\\{:03}", ch as u32)
                    .expect("writing to a String cannot fail");
            }
            ch => out.push(ch),
        }
    }
    out.push('"');

    out
}
