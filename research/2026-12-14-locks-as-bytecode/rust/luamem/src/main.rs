// Research harness: how much RAM a decoded lock costs, and how fast each way of
// getting the lock into Lua is.
//
// It copies the production decoder from `datamile-domain/src/lock_json.rs` so it
// measures the real path, then compares that path with the same lock stored as
// a Lua chunk (source text and LuaJIT bytecode). Memory is read from mlua's own
// counter, so it counts Lua-side bytes only.
//
// Reads real `<media>.lock.json` files read-only. Nothing is written back.
//
//   cargo run --release --offline -- <library root>

use std::fmt;
use std::path::{Path, PathBuf};

use mlua::{Lua, Table, Value};
use serde::de::{
    self, DeserializeSeed, Deserializer, Error as _, MapAccess, SeqAccess, Visitor,
};

/// Whether string values are built as Lua strings or as `true`.
///
/// `true` measures the table structure alone, so the string cost is the
/// difference between the two modes.
#[derive(Clone, Copy, PartialEq)]
enum Mode {
    Real,
    StructureOnly,
}

struct Envelope<'a, 'b> {
    lua: &'a Lua,
    media_type: &'b str,
    mode: Mode,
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
        formatter.write_str("a lock envelope")
    }

    fn visit_map<M>(self, mut map: M) -> Result<Self::Value, M::Error>
    where
        M: MapAccess<'de>,
    {
        let key = map.next_key::<String>()?.expect("empty envelope");
        assert_eq!(key, self.media_type, "envelope names another media type");
        let value = map.next_value_seed(LuaValue {
            lua: self.lua,
            mode: self.mode,
        })?;
        let Value::Table(entity) = value else {
            panic!("the envelope value is not an object");
        };
        Ok(entity)
    }
}

struct LuaValue<'a> {
    lua: &'a Lua,
    mode: Mode,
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

    fn visit_bool<E: de::Error>(self, value: bool) -> Result<Self::Value, E> {
        Ok(Value::Boolean(value))
    }

    fn visit_i64<E: de::Error>(self, value: i64) -> Result<Self::Value, E> {
        Ok(Value::Integer(value))
    }

    fn visit_u64<E: de::Error>(self, value: u64) -> Result<Self::Value, E> {
        match i64::try_from(value) {
            Ok(integer) => Ok(Value::Integer(integer)),
            Err(_) => Ok(Value::Number(value as f64)),
        }
    }

    fn visit_f64<E: de::Error>(self, value: f64) -> Result<Self::Value, E> {
        Ok(Value::Number(value))
    }

    fn visit_str<E: de::Error>(self, value: &str) -> Result<Self::Value, E> {
        if self.mode == Mode::StructureOnly {
            return Ok(Value::Boolean(true));
        }
        Ok(Value::String(self.lua.create_string(value).map_err(E::custom)?))
    }

    fn visit_string<E: de::Error>(self, value: String) -> Result<Self::Value, E> {
        self.visit_str(&value)
    }

    fn visit_none<E: de::Error>(self) -> Result<Self::Value, E> {
        Ok(Value::Nil)
    }

    fn visit_unit<E: de::Error>(self) -> Result<Self::Value, E> {
        Ok(Value::Nil)
    }

    fn visit_some<D: Deserializer<'de>>(self, deserializer: D) -> Result<Self::Value, D::Error> {
        LuaValue {
            lua: self.lua,
            mode: self.mode,
        }
        .deserialize(deserializer)
    }

    fn visit_seq<A>(self, mut seq: A) -> Result<Self::Value, A::Error>
    where
        A: SeqAccess<'de>,
    {
        let table = self.lua.create_table().map_err(A::Error::custom)?;
        let mut index = 0;
        while let Some(value) = seq.next_element_seed(LuaValue {
            lua: self.lua,
            mode: self.mode,
        })? {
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
            let value = map.next_value_seed(LuaValue {
                lua: self.lua,
                mode: self.mode,
            })?;
            if !value.is_nil() {
                table.set(key, value).map_err(A::Error::custom)?;
            }
        }
        Ok(Value::Table(table))
    }
}

fn decode(lua: &Lua, media_type: &str, raw: &str, mode: Mode) -> Table {
    let mut de = serde_json::Deserializer::from_str(raw);
    Envelope {
        lua,
        media_type,
        mode,
    }
    .deserialize(&mut de)
    .unwrap()
}

// ---------- JSON value to a Lua chunk ----------

fn push_lua_string(out: &mut String, text: &str) {
    out.push('"');
    for byte in text.bytes() {
        match byte {
            b'"' => out.push_str("\\\""),
            b'\\' => out.push_str("\\\\"),
            b'\n' => out.push_str("\\n"),
            b'\r' => out.push_str("\\r"),
            b'\t' => out.push_str("\\t"),
            0..=31 | 127 => out.push_str(&format!("\\{byte}")),
            other => out.push(other as char),
        }
    }
    out.push('"');
}

fn push_lua_value(out: &mut String, value: &serde_json::Value) {
    match value {
        serde_json::Value::Null => out.push_str("nil"),
        serde_json::Value::Bool(true) => out.push_str("true"),
        serde_json::Value::Bool(false) => out.push_str("false"),
        serde_json::Value::Number(number) => out.push_str(&number.to_string()),
        serde_json::Value::String(text) => push_lua_string(out, text),
        serde_json::Value::Array(items) => {
            out.push('{');
            let mut first = true;
            for item in items {
                if item.is_null() {
                    continue;
                }
                if !first {
                    out.push(',');
                }
                first = false;
                push_lua_value(out, item);
            }
            out.push('}');
        }
        serde_json::Value::Object(map) => {
            out.push('{');
            let mut first = true;
            for (key, item) in map {
                if item.is_null() {
                    continue;
                }
                if !first {
                    out.push(',');
                }
                first = false;
                out.push('[');
                push_lua_string(out, key);
                out.push_str("]=");
                push_lua_value(out, item);
            }
            out.push('}');
        }
    }
}

/// The entity table as a Lua chunk that returns it, with the envelope dropped
/// the same way the streaming decoder drops it.
fn lua_chunk(raw: &str, media_type: &str) -> String {
    let value: serde_json::Value = serde_json::from_str(raw).unwrap();
    let entity = &value[media_type];
    let mut out = String::with_capacity(raw.len() + raw.len() / 2);
    out.push_str("return ");
    push_lua_value(&mut out, entity);
    out
}

fn lock_files(root: &Path, out: &mut Vec<PathBuf>) {
    let Ok(entries) = std::fs::read_dir(root) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            lock_files(&path, out);
        } else if path
            .file_name()
            .is_some_and(|name| name == "album.lock.json")
        {
            out.push(path);
        }
    }
}

fn median(values: &mut [f64]) -> f64 {
    values.sort_by(|a, b| a.partial_cmp(b).unwrap());
    values[values.len() / 2]
}

fn main() {
    let root = std::env::args().nth(1).expect("usage: luamem <library root>");
    let mut paths = Vec::new();
    lock_files(Path::new(&root), &mut paths);
    paths.sort();
    println!("found {} album.lock.json files\n", paths.len());

    let raws: Vec<(PathBuf, String)> = paths
        .into_iter()
        .filter_map(|path| {
            let raw = std::fs::read_to_string(&path).ok()?;
            Some((path, raw))
        })
        .collect();

    let total_json: usize = raws.iter().map(|(_, raw)| raw.len()).sum();
    println!(
        "total stored JSON: {:.2} MB over {} locks (mean {:.1} KB)\n",
        total_json as f64 / 1e6,
        raws.len(),
        total_json as f64 / raws.len() as f64 / 1024.0
    );

    // ---- per-entity memory, each in its own fresh Lua state ----
    let mut real_bytes = 0usize;
    let mut struct_bytes = 0usize;
    let mut ratios = Vec::new();
    let mut overheads = Vec::new();
    let mut decode_nanos = 0u128;
    let mut biggest = (0usize, 0usize, String::new());

    for (path, raw) in &raws {
        let lua = Lua::new();
        lua.gc_collect().unwrap();
        let base = lua.used_memory();
        let started = std::time::Instant::now();
        let table = decode(&lua, "album", raw, Mode::Real);
        decode_nanos += started.elapsed().as_nanos();
        let keep = lua.create_registry_value(table).unwrap();
        lua.gc_collect().unwrap();
        let after = lua.used_memory();
        drop(keep);
        let bytes = after - base;
        real_bytes += bytes;
        ratios.push(bytes as f64 / raw.len() as f64);
        overheads.push(bytes as i64 - raw.len() as i64);
        if bytes > biggest.0 {
            biggest = (bytes, raw.len(), path.display().to_string());
        }
    }

    // Structure alone, same files, same fresh-state shape.
    for (_, raw) in &raws {
        let lua = Lua::new();
        lua.gc_collect().unwrap();
        let base = lua.used_memory();
        let table = decode(&lua, "album", raw, Mode::StructureOnly);
        let keep = lua.create_registry_value(table).unwrap();
        lua.gc_collect().unwrap();
        struct_bytes += lua.used_memory() - base;
        drop(keep);
    }

    let mean_ratio: f64 = ratios.iter().sum::<f64>() / ratios.len() as f64;
    let mean_overhead: f64 =
        overheads.iter().map(|&v| v as f64).sum::<f64>() / overheads.len() as f64;

    println!("== per entity, each in its own fresh Lua state ==");
    println!(
        "JSON strings:        {:>9.2} MB  ({:.1} KB each)",
        total_json as f64 / 1e6,
        total_json as f64 / raws.len() as f64 / 1024.0
    );
    println!(
        "Lua tables:          {:>9.2} MB  ({:.1} KB each)",
        real_bytes as f64 / 1e6,
        real_bytes as f64 / raws.len() as f64 / 1024.0
    );
    println!(
        "  of which structure:{:>9.2} MB  ({:.1} KB each)",
        struct_bytes as f64 / 1e6,
        struct_bytes as f64 / raws.len() as f64 / 1024.0
    );
    println!(
        "  of which strings:  {:>9.2} MB  ({:.1} KB each)",
        (real_bytes - struct_bytes) as f64 / 1e6,
        (real_bytes - struct_bytes) as f64 / raws.len() as f64 / 1024.0
    );
    println!(
        "mean table/JSON ratio: {mean_ratio:.2}x   median {:.2}x",
        median(&mut ratios)
    );
    println!(
        "mean extra bytes:     {mean_overhead:.0} B per lock ({:.1} KB)\n",
        mean_overhead / 1024.0
    );
    println!(
        "largest lock: {} B JSON -> {} B tables ({:.2}x)  {}",
        biggest.1,
        biggest.0,
        biggest.0 as f64 / biggest.1 as f64,
        biggest.2
    );
    println!(
        "decode time: {:.1} ms total, {:.1} us per lock\n",
        decode_nanos as f64 / 1e6,
        decode_nanos as f64 / raws.len() as f64 / 1000.0
    );

    // ---- timing, best of three, one reused state ----
    let mut lex_only = f64::MAX;
    let mut with_lua = f64::MAX;
    for _ in 0..3 {
        // Lexing and validation only: no value is built, so this is the pure
        // cost of walking the stored text.
        let started = std::time::Instant::now();
        for (_, raw) in &raws {
            let mut de = serde_json::Deserializer::from_str(raw);
            let ignored = <serde::de::IgnoredAny as serde::Deserialize>::deserialize(&mut de)
                .unwrap();
            std::hint::black_box(ignored);
        }
        lex_only = lex_only.min(started.elapsed().as_secs_f64());

        let lua = Lua::new();
        let started = std::time::Instant::now();
        for (_, raw) in &raws {
            let table = decode(&lua, "album", raw, Mode::Real);
            drop(table);
        }
        with_lua = with_lua.min(started.elapsed().as_secs_f64());
    }
    println!(
        "best of 3: JSON lexing only {:.1} ms ({:.1} us/lock), \
         parse+Lua build {:.1} ms ({:.1} us/lock)",
        lex_only * 1000.0,
        lex_only * 1e6 / raws.len() as f64,
        with_lua * 1000.0,
        with_lua * 1e6 / raws.len() as f64
    );

    // ---- how much of the decode is the track nodes ----
    let mut no_track_tags = Vec::with_capacity(raws.len());
    let mut no_nodes = Vec::with_capacity(raws.len());
    for (_, raw) in &raws {
        let mut value: serde_json::Value = serde_json::from_str(raw).unwrap();
        if let Some(tracks) = value["album"]["nodes"]["track"].as_array_mut() {
            for track in tracks {
                if let Some(map) = track.as_object_mut() {
                    map.remove("tags");
                }
            }
        }
        no_track_tags.push(serde_json::to_string(&value).unwrap());

        if let Some(map) = value["album"].as_object_mut() {
            map.remove("nodes");
        }
        no_nodes.push(serde_json::to_string(&value).unwrap());
    }

    let mut no_tags_bytes = 0usize;
    let mut no_tags_json = 0usize;
    let mut no_nodes_bytes = 0usize;
    let mut no_nodes_json = 0usize;
    let mut best_no_tags = f64::MAX;
    let mut best_no_nodes = f64::MAX;
    for _ in 0..3 {
        let lua = Lua::new();
        let started = std::time::Instant::now();
        for raw in &no_track_tags {
            let table = decode(&lua, "album", raw, Mode::Real);
            drop(table);
        }
        best_no_tags = best_no_tags.min(started.elapsed().as_secs_f64());

        let lua = Lua::new();
        let started = std::time::Instant::now();
        for raw in &no_nodes {
            let table = decode(&lua, "album", raw, Mode::Real);
            drop(table);
        }
        best_no_nodes = best_no_nodes.min(started.elapsed().as_secs_f64());
    }
    for raw in &no_track_tags {
        let lua = Lua::new();
        lua.gc_collect().unwrap();
        let base = lua.used_memory();
        let table = decode(&lua, "album", raw, Mode::Real);
        let keep = lua.create_registry_value(table).unwrap();
        lua.gc_collect().unwrap();
        no_tags_bytes += lua.used_memory() - base;
        no_tags_json += raw.len();
        drop(keep);
    }
    for raw in &no_nodes {
        let lua = Lua::new();
        lua.gc_collect().unwrap();
        let base = lua.used_memory();
        let table = decode(&lua, "album", raw, Mode::Real);
        let keep = lua.create_registry_value(table).unwrap();
        lua.gc_collect().unwrap();
        no_nodes_bytes += lua.used_memory() - base;
        no_nodes_json += raw.len();
        drop(keep);
    }
    // A leaf projection: only the album tags, which is what most units read.
    let mut tags_only = Vec::with_capacity(raws.len());
    for (_, raw) in &raws {
        let value: serde_json::Value = serde_json::from_str(raw).unwrap();
        let tags = value["album"]["tags"].clone();
        tags_only.push(serde_json::to_string(&serde_json::json!({ "album": { "tags": tags } })).unwrap());
    }
    let mut tags_bytes = 0usize;
    let mut tags_json = 0usize;
    let mut tags_codes = Vec::with_capacity(tags_only.len());
    let mut tags_code_bytes = 0usize;
    let lua = Lua::new();
    for raw in &tags_only {
        let source = lua_chunk(raw, "album");
        let function = lua.load(source.as_str()).into_function().unwrap();
        let code = function.dump(true);
        tags_code_bytes += code.len();
        tags_codes.push(code);
    }
    let mut best_tags = f64::MAX;
    let mut best_tags_code = f64::MAX;
    for _ in 0..3 {
        let lua = Lua::new();
        let started = std::time::Instant::now();
        for raw in &tags_only {
            let table = decode(&lua, "album", raw, Mode::Real);
            drop(table);
        }
        best_tags = best_tags.min(started.elapsed().as_secs_f64());

        let lua = Lua::new();
        let started = std::time::Instant::now();
        for code in &tags_codes {
            let table: Table = lua.load(code.as_slice()).eval().unwrap();
            drop(table);
        }
        best_tags_code = best_tags_code.min(started.elapsed().as_secs_f64());
    }
    for raw in &tags_only {
        let lua = Lua::new();
        lua.gc_collect().unwrap();
        let base = lua.used_memory();
        let table = decode(&lua, "album", raw, Mode::Real);
        let keep = lua.create_registry_value(table).unwrap();
        lua.gc_collect().unwrap();
        tags_bytes += lua.used_memory() - base;
        tags_json += raw.len();
        drop(keep);
    }
    println!(
        "tags only (a leaf projection): {:.2} MB tables from {:.2} MB json, \
         json decode {:.1} ms, bytecode {:.2} MB, bytecode load+run {:.1} ms",
        tags_bytes as f64 / 1e6,
        tags_json as f64 / 1e6,
        best_tags * 1000.0,
        tags_code_bytes as f64 / 1e6,
        best_tags_code * 1000.0
    );

    println!("\n== where the decode cost sits (compact JSON, so bytes differ) ==");
    println!(
        "full entity:            {:.1} ms, tables {:.2} MB",
        with_lua * 1000.0,
        real_bytes as f64 / 1e6
    );
    println!(
        "track tags removed:     {:.1} ms, tables {:.2} MB (json {:.2} MB)",
        best_no_tags * 1000.0,
        no_tags_bytes as f64 / 1e6,
        no_tags_json as f64 / 1e6
    );
    println!(
        "track nodes removed:    {:.1} ms, tables {:.2} MB (json {:.2} MB)",
        best_no_nodes * 1000.0,
        no_nodes_bytes as f64 / 1e6,
        no_nodes_json as f64 / 1e6
    );

    // ---- pre-built Lua chunks: source and bytecode ----
    let mut sources = Vec::with_capacity(raws.len());
    let mut source_bytes = 0usize;
    for (_, raw) in &raws {
        let source = lua_chunk(raw, "album");
        source_bytes += source.len();
        sources.push(source);
    }

    let lua = Lua::new();
    let mut bytecodes = Vec::with_capacity(sources.len());
    let mut bytecode_bytes = 0usize;
    for source in &sources {
        let function = lua.load(source.as_str()).into_function().unwrap();
        let code = function.dump(false);
        bytecode_bytes += code.len();
        bytecodes.push(code);
    }

    let mut best_source = f64::MAX;
    let mut best_bytecode = f64::MAX;
    for _ in 0..3 {
        let lua = Lua::new();
        let started = std::time::Instant::now();
        for source in &sources {
            let table: Table = lua.load(source.as_str()).eval().unwrap();
            drop(table);
        }
        best_source = best_source.min(started.elapsed().as_secs_f64());

        let lua = Lua::new();
        let started = std::time::Instant::now();
        for code in &bytecodes {
            let table: Table = lua.load(code.as_slice()).eval().unwrap();
            drop(table);
        }
        best_bytecode = best_bytecode.min(started.elapsed().as_secs_f64());
    }

    println!("\n== pre-built Lua chunks, one shared copy in RAM ==");
    println!(
        "source text: {:.2} MB ({:.2}x the JSON), build+run {:.1} ms ({:.1} us/lock)",
        source_bytes as f64 / 1e6,
        source_bytes as f64 / total_json as f64,
        best_source * 1000.0,
        best_source * 1e6 / raws.len() as f64
    );
    println!(
        "bytecode:    {:.2} MB ({:.2}x the JSON), load+run  {:.1} ms ({:.1} us/lock)",
        bytecode_bytes as f64 / 1e6,
        bytecode_bytes as f64 / total_json as f64,
        best_bytecode * 1000.0,
        best_bytecode * 1e6 / raws.len() as f64
    );

    // ---- how much of the bytecode path is loading the chunk ----
    let lua = Lua::new();
    let mut functions = Vec::with_capacity(bytecodes.len());
    let started = std::time::Instant::now();
    for code in &bytecodes {
        functions.push(lua.load(code.as_slice()).into_function().unwrap());
    }
    let load_best = started.elapsed().as_secs_f64();
    let mut call_best = f64::MAX;
    for _ in 0..3 {
        let started = std::time::Instant::now();
        for function in &functions {
            let table: Table = function.call(()).unwrap();
            drop(table);
        }
        call_best = call_best.min(started.elapsed().as_secs_f64());
    }
    println!(
        "  chunk load (parse bytecode) {:.1} ms, calling a kept function {:.1} ms",
        load_best * 1000.0,
        call_best * 1000.0
    );

    // ---- pre-compiling: the one-time cost at index time ----
    let started = std::time::Instant::now();
    let lua = Lua::new();
    let mut total_code = 0usize;
    for source in &sources {
        let function = lua.load(source.as_str()).into_function().unwrap();
        total_code += function.dump(false).len();
    }
    println!(
        "  pre-compile (source to bytecode, 953 locks): {:.1} ms, {:.2} MB of bytecode",
        started.elapsed().as_secs_f64() * 1000.0,
        total_code as f64 / 1e6
    );

    // Stripped bytecode: no debug names or line numbers.
    let mut stripped = Vec::with_capacity(sources.len());
    let mut stripped_bytes = 0usize;
    let lua = Lua::new();
    for source in &sources {
        let function = lua.load(source.as_str()).into_function().unwrap();
        let code = function.dump(true);
        stripped_bytes += code.len();
        stripped.push(code);
    }
    let mut best_stripped = f64::MAX;
    for _ in 0..3 {
        let lua = Lua::new();
        let started = std::time::Instant::now();
        for code in &stripped {
            let table: Table = lua.load(code.as_slice()).eval().unwrap();
            drop(table);
        }
        best_stripped = best_stripped.min(started.elapsed().as_secs_f64());
    }
    println!(
        "  stripped bytecode: {:.2} MB, load+run {:.1} ms",
        stripped_bytes as f64 / 1e6,
        best_stripped * 1000.0
    );

    // What 953 kept chunk functions cost in one VM.
    let lua = Lua::new();
    lua.gc_collect().unwrap();
    let base = lua.used_memory();
    let mut kept_functions = Vec::with_capacity(stripped.len());
    for code in &stripped {
        kept_functions.push(lua.load(code.as_slice()).into_function().unwrap());
    }
    lua.gc_collect().unwrap();
    println!(
        "  953 kept chunk functions: {:.2} MB in one VM",
        (lua.used_memory() - base) as f64 / 1e6
    );
    drop(kept_functions);

    // ---- the projection shape: album level only, as bytecode ----
    let mut projection_codes = Vec::with_capacity(no_nodes.len());
    let mut projection_code_bytes = 0usize;
    let mut projection_source_bytes = 0usize;
    let lua = Lua::new();
    for raw in &no_nodes {
        let source = lua_chunk(raw, "album");
        projection_source_bytes += source.len();
        let function = lua.load(source.as_str()).into_function().unwrap();
        let code = function.dump(false);
        projection_code_bytes += code.len();
        projection_codes.push(code);
    }
    let mut best_projection = f64::MAX;
    for _ in 0..3 {
        let lua = Lua::new();
        let started = std::time::Instant::now();
        for code in &projection_codes {
            let table: Table = lua.load(code.as_slice()).eval().unwrap();
            drop(table);
        }
        best_projection = best_projection.min(started.elapsed().as_secs_f64());
    }
    println!(
        "  album-level projection as bytecode: {:.2} MB, load+run {:.1} ms",
        projection_code_bytes as f64 / 1e6,
        best_projection * 1000.0
    );
    println!(
        "  (that projection's source text is {:.2} MB)",
        projection_source_bytes as f64 / 1e6
    );

    // ---- all entities in one Lua state, which is the cache shape ----
    let lua = Lua::new();
    lua.gc_collect().unwrap();
    let base = lua.used_memory();
    let mut kept = Vec::with_capacity(raws.len());
    let started = std::time::Instant::now();
    for (_, raw) in &raws {
        let table = decode(&lua, "album", raw, Mode::Real);
        kept.push(lua.create_registry_value(table).unwrap());
    }
    let all_decode = started.elapsed();
    lua.gc_collect().unwrap();
    let all_bytes = lua.used_memory() - base;
    println!("== whole library in one Lua state (the cache shape) ==");
    println!(
        "Lua tables: {:.2} MB  ({:.2}x the stored JSON)",
        all_bytes as f64 / 1e6,
        all_bytes as f64 / total_json as f64
    );
    println!("decode time: {:.1} ms", all_decode.as_secs_f64() * 1000.0);
    drop(kept);

    // ---- what the same text costs as a Lua string ----
    let lua = Lua::new();
    lua.gc_collect().unwrap();
    let base = lua.used_memory();
    let mut kept = Vec::with_capacity(raws.len());
    for (_, raw) in &raws {
        kept.push(lua.create_string(raw.as_str()).unwrap());
    }
    lua.gc_collect().unwrap();
    let string_bytes = lua.used_memory() - base;
    drop(kept);
    println!(
        "\n== same text kept as Lua strings ==\n{:.2} MB ({:.2}x the text bytes)",
        string_bytes as f64 / 1e6,
        string_bytes as f64 / total_json as f64
    );
}
