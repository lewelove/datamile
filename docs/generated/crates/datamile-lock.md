# `datamile-lock`

The compiled lock: its shape, its one canonical path, and its atomic write. Every
consumer reads a lock through this crate, so no consumer writes its own JSON
pointer.

The crate depends on `datamile-fs` for the atomic write. It has no other
workspace dependency.

## Lock paths

```rust
pub const LOCK_SUFFIX: &str = ".lock.json";

pub fn is_lock_file(path: &Path) -> bool;
pub fn lock_path(dir: &Path, media_type: &str) -> PathBuf;
```

`lock_path` builds `<dir>/<media_type>.lock.json`. It is the one place a lock
path is built.

`is_lock_file` is true for any file name that ends with `.lock.json`. A lock is
always an output. A discovery walk skips these files, and a compile cannot read
one, so a lock never feeds the next lock.

## Locators and steps

```rust
pub enum Step {
    Key(String),
    Index(usize),
}

pub type Steps = Vec<Step>;

pub enum Locator {
    Text(String),
    Steps(Steps),
}

pub struct ExpandedLocator {
    pub media: String,
    pub steps: Steps,
}

pub fn parse_locator(locator: Locator) -> Result<Steps, LockError>;
pub fn expand_locator(locator: Locator) -> Result<ExpandedLocator, LockError>;
```

`Step` is one object key or one 1-based array index. JSON writes a key as a
string and an index as a number, so `["album", "nodes", "track", 1]` round-trips
as written.

`parse_locator` validates a dotted string or a step list. A segment of digits
becomes a 1-based index and any other segment stays a key. A hyphen stays part
of the key. These fail: `""`, `.a`, `a.`, `a..b`, `0`, `01`, an index above
`2^53 - 1`, and an empty key.

`expand_locator` splits a lock-rooted locator into its media type and the steps
inside the entity. It knows no declared media types.

## `LockFile`

```rust
pub struct LockFile {
    pub media_type: String,
    pub entity: EntityLock,
}
```

On disk a lock is one key: `{ "<media_type>": <EntityLock> }`. A file that holds
zero or several keys fails with `LockError::MediaTypeMismatch`, so a lock
always names exactly one media type.

### Methods

```rust
pub fn read(dir: &Path, media_type: &str) -> Result<Self, LockError>;
pub fn parse(raw: &str) -> Result<Self, LockError>;
pub fn from_json_str(media_type: &str, raw: &str) -> Result<Self, LockError>;
pub fn to_json_pretty(&self) -> Result<String, LockError>;
pub fn write_if_changed(
    &self,
    dir: &Path,
    active_writes: Option<&datamile_fs::SelfWrites>,
) -> Result<WriteOutcome, LockError>;
```

- `read` reads `<dir>/<media_type>.lock.json` and checks that the envelope names
  the requested media type.
- `parse` reads a stored lock and takes its Media type from the envelope.
  Invalid JSON text returns `LockError::Parse` with the parser line and column.
  Valid JSON that breaks a lock field or value rule returns `LockError::Shape`
  and names the map or field and the bad value. An envelope with zero keys or
  more than one key returns `LockError::MediaTypeMismatch`. A relative Entity
  location path returns `LockError::RelativeLocation`, and a relative Node
  location path returns `LockError::RelativeNodeLocation`.
- `from_json_str` calls `parse` and checks that the envelope names the
  requested media type. Another media type returns
  `LockError::MediaTypeMismatch`.
- `to_json_pretty` writes pretty JSON in the entity's field order, so the bytes
  are stable between runs.
- `write_if_changed` writes only when the bytes differ from the file on disk. It
  returns `WriteOutcome { modified: false }` when the file already matches. When
  `active_writes` is `Some`, the temp path and the target are recorded for the
  watcher.

### `WriteOutcome`

```rust
pub struct WriteOutcome {
    pub modified: bool,
}
```

A permission error or a read-only filesystem becomes
`LockError::ReadOnly`. Every other write error becomes `LockError::Write`.

## `EntityKey`

```rust
pub struct EntityKey {
    pub media_type: String,
    pub dir: PathBuf,
}
```

The identity of one compiled entity. One directory can hold a lock for several
media types, so the directory alone never identifies an entity.

The type derives `Ord`, `Hash`, `Clone`, `PartialEq`, and `Eq`, so it works as a
map key and in a sorted set.

The caller canonicalizes `dir` before it stores or compares a key. The type does
not do it.

## `EntityLock`

The root entity of one lock.

```rust
pub struct EntityLock {
    pub id: String,
    pub location: EntityLocation,
    pub tags: Tags,
    pub info: Info,
    pub objects: Objects,
    pub images: Images,
    pub nodes: Nodes,
}
```

The field order is the serialized key order: a reader meets `id`, then the
directory, then `tags`, `info`, `objects`, `images`, and `nodes`.

- `id` must not be empty. A parse of `""` fails with `entity id must not be
  empty, got ""`.
- An empty `tags`, `info`, `objects`, `images`, or `nodes` section is left out
  of the JSON.

## `NodeLock`

One child node of an entity or of another node.

```rust
pub struct NodeLock {
    pub location: Option<Location>,
    pub tags: Tags,
    pub info: Info,
    pub objects: Objects,
    pub images: Images,
    pub nodes: Nodes,
}
```

A node with no location is virtual: it exists only in the lock.

The type derives `Default`. An empty node, meaning no location and no data, is
pruned when a `Nodes` map is built or parsed.

## Locations

```rust
pub struct EntityLocation { /* path is private */ }

impl EntityLocation {
    pub fn path(&self) -> &Path;
}

pub enum Location {
    Dir { path: PathBuf },
    File { path: PathBuf, byte_size: u64, mtime: u64 },
}
```

`EntityLocation` is the directory a lock was compiled from. Its wire form is
`{ "kind": "dir", "path": "..." }`.

- The path must be absolute. Lock JSON parsing reports a relative path with
  `LockError::RelativeLocation`.
- The field stays private, and `path` returns the stored path.

`Location` is where one node lives. It carries a `kind` tag: `dir` or `file`.
A `dir` carries no stats, because writing the lock bumps its mtime and any
recorded value changes on every compile. A node location path must be absolute
too: a relative path fails with `LockError::RelativeNodeLocation` and tells the
user to recompile.

## `Tags`

Every tag of one entity or node, keyed by name. A tag value is one non-empty
string or one non-empty list of non-empty strings. A one-item list stays a
list.

```rust
impl Tags {
    pub fn text(&self, name: &str) -> Option<String>;
}
```

- `text` returns the scalar string. A list has no single text, so the call
  returns `None` instead of a guess.

### Parse rules

A tag parse fails as `Shape` in these cases:

| Input | Result |
| --- | --- |
| `""`, `[]`, `{}`, `null` | error: tag values must not be empty |
| a number, a boolean, or a non-empty object | error: tag values must be strings or string lists |
| a list with a non-string item | error: tag values must be strings or string lists |
| a list containing an empty string or value | error: tag values must not be empty |

The empty rule fires before the type rule. The error names the map, field, and
bad value, for example `tags.genre: tag values must be strings or string lists,
got [1,"a"]`.

## `Info`

Every info field of one entity or node, keyed by name. An info name matches
`[a-z0-9_]+` and is not all digits. A value is a scalar or a homogeneous list
of one scalar kind; scalars are strings, integers, finite floats, or booleans.

```rust
impl Info {
    pub fn text(&self, name: &str) -> Option<String>;
    pub fn number(&self, name: &str) -> Option<u64>;
}
```

- `text` returns a string unchanged, an integer in decimal text, or a float in
  JSON number form. A boolean and a list are absent.
- `number` returns a non-negative integer from an integer or an ASCII digit
  string within signed 64 bits. Other kinds are absent.
- Empty strings, empty arrays, empty objects, null, nested tables, mixed lists,
  non-finite numbers, and integers outside signed 64 bits fail as `Shape`.

## `Objects`

Free-form objects a compile hook produced, kept verbatim and sorted for byte
stability.

```rust
impl Objects {
    pub fn get(&self, name: &str) -> Option<&serde_json::Value>;
}
```

- Empty strings, empty arrays, empty objects, and `null` values stay in the
  stored Lock JSON.
- Object keys sort recursively in byte-string order on build and on parse.
- A stored object `null` reads as an absent Lua key, and Lua encoding writes
  only present keys.

The result is that two hooks that build the same value write the same bytes.

## `Images`

Image namespaces of one entity or node, keyed by namespace name.

```rust
impl Images {
    pub fn from_map(images: BTreeMap<String, Vec<ImageEntry>>) -> Self;
    pub fn get(&self, namespace: &str) -> Option<&Vec<ImageEntry>>;
    pub fn iter(&self) -> impl Iterator<Item = (&String, &Vec<ImageEntry>)>;
}
```

`from_map` drops a namespace whose list is empty. An empty namespace
serializes as `[]`, and every reader then has to skip it.

### Image types

```rust
pub struct ImageEntry {
    pub address: String,
    pub width: u32,
    pub height: u32,
    pub edit: Option<ImageEdit>,
    pub source: ImageSource,
}

pub struct ImageEdit {
    pub fit: String,
    pub filter: String,
}

pub struct ImageSource {
    pub file: ImageSourceFile,
}

pub struct ImageSourceFile {
    pub path: String,
    pub byte_size: u64,
    pub mtime: u64,
}
```

- `ImageSourceFile.path` is the canonical absolute source path. A stored
  relative or `~` source path fails as `Shape` and names the Entity, image
  namespace, and path.
- `address` is the content address of the rendered master.
- `edit` is absent when the master is an untouched copy of the source.
- `fit` and `filter` are plain strings, so this crate never depends on the image
  crate.

## `Nodes`

Child node lists keyed by node name.

```rust
impl Nodes {
    pub fn from_map(nodes: BTreeMap<String, Vec<NodeLock>>) -> Self;
    pub fn iter(&self) -> impl Iterator<Item = (&String, &Vec<NodeLock>)>;
}
```

`from_map` prunes an empty node and drops a namespace it emptied. The order
inside each list is kept: it is the order that `select` or `sort` decided.

`Nodes` and `NodeLock` implement `PartialEq`, so a stored node can compare with
its parsed form.

## `LockError`

Every way a lock read, parse, or write can fail.

| Variant | When |
| --- | --- |
| `Read { path, source }` | the read failed |
| `RelativeLocation(PathBuf)` | an entity location path is not absolute |
| `RelativeNodeLocation { media_type, id, path }` | a node location path is not absolute |
| `Parse(serde_json::Error)` | the text is not valid JSON; the message carries the parser line and column |
| `Shape(String)` | valid JSON breaks a lock field or value rule; the message names the map or field and the bad value |
| `MediaTypeMismatch(String)` | the envelope does not hold exactly one key or names another media type |
| `InvalidTargetPath(String)` | a target path has bad syntax |
| `ReadOnly { path }` | the write hit a permission error or a read-only filesystem |
| `Write { path, source }` | any other write error |

`ReadOnly` is a per-entity failure, not a bug. A caller isolates it and keeps
the previous state entry, so one read-only directory does not fail the pass.

