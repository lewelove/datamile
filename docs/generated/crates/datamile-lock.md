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

## Locators and target paths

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

pub struct TargetKey {
    pub id: String,
    pub path: Steps,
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

`TargetKey` is the pair `[id, path]`. A parse rejects an empty id, an empty path,
a first step that is not a non-empty Media type key, an empty key, index `0`,
and an index above `2^53 - 1`.

### `LockFile::validate_path`

```rust
pub fn validate_path(&self, path: &[Step]) -> Result<(), LockError>;
```

Walks `path` from the lock root. The first step must name this lock's Media type.
Every later key reads an object field and every later index reads an array item.
A missing key or an out-of-bounds index returns `LockError::InvalidTargetPath`.

## `LockFile`

```rust
pub struct LockFile {
    pub media_type: String,
    pub entity: EntityLock,
}
```

On disk a lock is one key: `{ "<media_type>": <EntityLock> }`. A file that holds
zero or several keys fails to parse, so a lock always names exactly one media
type.

### Methods

```rust
pub fn read(dir: &Path, media_type: &str) -> Result<Self, LockError>;
pub fn from_json_str(media_type: &str, raw: &str) -> Result<Self, LockError>;
pub fn to_json_pretty(&self) -> Result<String, LockError>;
pub fn write_if_changed(
    &self,
    dir: &Path,
    active_writes: Option<&datamile_fs::SelfWrites>,
) -> Result<WriteOutcome, LockError>;
pub fn truncate(&mut self, depth: usize);
pub fn truncated(&self, depth: usize) -> Self;
pub fn validate_path(&self, path: &[Step]) -> Result<(), LockError>;
```

- `read` reads `<dir>/<media_type>.lock.json` and checks that the envelope names
  the requested media type.
- `from_json_str` parses text and checks the same rule. A mismatch returns
  `LockError::MediaTypeMismatch`. A relative Node Location path returns
  `LockError::RelativeNodeLocation`.
- `to_json_pretty` writes pretty JSON in the entity's field order, so the bytes
  are stable between runs.
- `write_if_changed` writes only when the bytes differ from the file on disk. It
  returns `WriteOutcome { modified: false }` when the file already matches. When
  `active_writes` is `Some`, the temp path and the target are recorded for the
  watcher.
- `truncate` drops child nodes below `depth` levels. `0` drops the root's nodes,
  `1` keeps the children and drops theirs.
- `truncated` does the same on a copy, for a response body that must not change
  the stored lock.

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
    pub objects: Objects,
    pub images: Images,
    pub nodes: Nodes,
}
```

The field order is the serialized key order: a reader meets `id`, then the
directory, then everything a compile hook produced.

- `id` must not be empty. A parse of `""` fails with `entity id must not be
  empty`.
- An empty `tags`, `objects`, `images`, or `nodes` section is left out of the
  JSON.

## `NodeLock`

One child node of an entity or of another node.

```rust
pub struct NodeLock {
    pub location: Option<Location>,
    pub tags: Tags,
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

- The path must be absolute. A relative path fails with
  `LockError::RelativeLocation`.
- The field stays private, so a caller cannot build a relative location later.

`Location` is where one node lives. It carries a `kind` tag: `dir` or `file`.
A `dir` carries no stats, because writing the lock bumps its mtime and any
recorded value changes on every compile. A node location path must be absolute
too: a relative path fails with `LockError::RelativeNodeLocation` and tells the
user to recompile.

## `Tags`

Every tag of one entity or node, keyed by name. A tag value is one scalar or a
list of scalars.

```rust
impl Tags {
    pub fn text(&self, name: &str) -> Option<String>;
    pub fn text_values(&self) -> Vec<String>;
    pub fn number(&self, name: &str) -> Option<u64>;
}
```

- `text` returns the tag as text only when it is a string or a number. A list
  and a boolean have no single text, so the call returns `None` instead of a
  guess. `7` becomes `"7"` and `2.5` stays `"2.5"`.
- `text_values` returns every tag as display text, in tag-name order. A list
  joins with `", "`, so `{"Jazz", "Modal"}` becomes `"Jazz, Modal"`.
- `number` returns the tag as a whole number. A numeric string counts, so a
  hand-written lock still reads. A float, a boolean, and a list do not, because
  rounding one changes the track number a client sees.

### Parse rules

A tag parse fails loudly in these cases:

| Input | Result |
| --- | --- |
| `nil`, `""`, `{}` | the tag is dropped |
| `{ 1, 2.5 }` | kept: integers and floats share one kind |
| `{ "a", 1 }` | error: tag lists must be homogeneous |
| `{ nested = 1 }` | error: nested tables are not tag values |
| a number above the `i64` range | error |
| `NaN` or an infinity | error: tag numbers must be finite |

The error names the tag, for example `tag 'genre': tag lists must be
homogeneous`.

## `Objects`

Free-form objects a compile hook produced, normalized for byte stability.

```rust
impl Objects {
    pub fn get(&self, name: &str) -> Option<&serde_json::Value>;
}
```

Normalization runs on build and on parse:

- An empty string, `null`, an empty object, and an empty array are dropped.
- Object keys are sorted.
- The same rules apply at every depth.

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

`Nodes` and `NodeLock` implement `PartialEq` but not `Eq`, because a tag float
is not `Eq`.

## `LockError`

Every way a lock read, parse, or write can fail.

| Variant | When |
| --- | --- |
| `Read { path, source }` | the read failed |
| `RelativeLocation(PathBuf)` | an entity location path is not absolute |
| `RelativeNodeLocation { media_type, id, path }` | a node location path is not absolute |
| `Json(serde_json::Error)` | the text is not a valid lock |
| `MediaTypeMismatch { expected, found }` | the envelope names another media type |
| `InvalidTargetPath(String)` | a target path has bad syntax or does not land in the lock |
| `ReadOnly { path }` | the write hit a permission error or a read-only filesystem |
| `Write { path, source }` | any other write error |

`ReadOnly` is a per-entity failure, not a bug. A caller isolates it and keeps
the previous state entry, so one read-only directory does not fail the pass.

