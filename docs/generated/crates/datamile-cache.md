# `datamile-cache`

The content-addressed object cache. It stores the parsed result of one reader,
so the same file is parsed at most once per file stamp.

The crate depends on `datamile-fs` for the file stamp and the atomic write. It
must not depend on `datamile-lock` or `walkdir`: it knows no lock and walks no
directory.

## `ObjectFormat`

```rust
pub enum ObjectFormat {
    Json,
    Toml,
}
```

The format a cached reader parses. The variant is `Copy` and `Eq`.

## The cache entry

One entry lives at `<cache_root>/objects/<hash>.json`. The hash covers:

- the reader key,
- the byte size,
- the nanosecond mtime,
- the canonical path.

So a reader, a changed file, and a distinct path each get their own entry. An
edit misses at once, and two readers never share a file's payload.

A cache file that no longer parses is dropped, and the value is computed again.

## `read_or_compute_cached`

```rust
pub fn read_or_compute_cached<T, E, F>(
    path: &Path,
    cache_root: &Path,
    key: &str,
    compute: F,
) -> Result<T, E>
where
    T: Serialize + DeserializeOwned,
    E: From<std::io::Error>,
    F: FnOnce(&Path) -> Result<T, E>;
```

Returns the cached value for `path` under `key`, or runs `compute` and stores
its result.

- The call canonicalizes `path` itself.
- `compute` receives the path as given, so a reader that needs the original
  spelling keeps it.
- The store is best effort. A failed cache write does not fail the call.
- A `compute` error is returned as is.

Use a distinct `key` for each reader that parses the same file in a different
way, such as `"read_json"`, `"read_image"`, or `"read_audio"`.

### `read_or_compute_cached_canonical`

```rust
pub fn read_or_compute_cached_canonical<T, E, F>(
    canon_path: &Path,
    cache_root: &Path,
    key: &str,
    compute: F,
) -> Result<T, E>
where
    T: Serialize + DeserializeOwned,
    E: From<std::io::Error>,
    F: FnOnce(&Path) -> Result<T, E>;
```

The same call for a path that is already canonical. The call does no second
`canonicalize`.

## The object readers

```rust
pub fn read_object_cached_canonical(
    path: &Path,
    canon_path: &Path,
    cache_root: &Path,
) -> Result<serde_json::Value, CacheError>;

pub fn read_object_cached_canonical_with_format(
    path: &Path,
    canon_path: &Path,
    cache_root: &Path,
    format: ObjectFormat,
) -> Result<serde_json::Value, CacheError>;
```

Reads a JSON or TOML document and returns the shared JSON tree.

- The first call takes the format from the extension of `path`. The match
  ignores case. Any other extension fails with
  `CacheError::InvalidFileExtension`. A symlink is parsed as the reader asked
  for, not as the target's extension.
- The second call takes the format from the caller, so a `d.fs.read_json` call
  parses a `.txt` file as JSON and keeps its cache entry under the JSON reader.
- An empty file becomes `Value::Null`.
- A TOML datetime becomes a string, through `datamile_fs::toml_to_json`.

## `CacheError`

```rust
pub enum CacheError {
    InvalidFileExtension { path: PathBuf, expected: String },
    Io(std::io::Error),
    JsonParse { path: PathBuf, source: serde_json::Error },
    TomlParse { path: PathBuf, source: toml::de::Error },
    JsonSerialize(serde_json::Error),
}
```

| Variant | When |
| --- | --- |
| `InvalidFileExtension` | the extension is neither `json` nor `toml` |
| `Io` | the read or the stat failed |
| `JsonParse` | the text is not valid JSON |
| `TomlParse` | the text is not valid TOML |
| `JsonSerialize` | reserved for a computed value that cannot serialize; the current write path ignores a failed serialization and returns the computed value |

`Io`, `JsonParse`, and `TomlParse` convert with `?`, so a caller can use `?` on
them.
