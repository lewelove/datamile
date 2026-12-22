# `datamile-logic`

The query index: one uid space across every media type, the logic manifest, and
the view, shelf, and group requests the daemon answers. The crate depends on
`datamile-lock` for the lock types.

It must not depend on `mlua` or `datamile-domain`. The index holds typed data and
never runs Lua. The media engine evaluates the logic hooks and hands the typed
result in.

## The logic manifest

```rust
pub struct LogicManifest {
    pub filters: IndexMap<String, FilterDef>,
    pub groupers: IndexMap<String, GrouperDef>,
    pub orders: IndexMap<String, OrderDef>,
    pub libraries: IndexMap<String, LibraryDef>,
    pub shelves: IndexMap<String, ShelfDef>,
    pub cabinets: IndexMap<String, CabinetDef>,
    pub presets: PresetRegistry,
    /* declaration-order lists are crate-private */
}
```

The logic manifest is pure data, built once from Lua. The maps keep the order
the user wrote, and each map also keeps a private order list that `normalize`
fills.

The `*Def` types are not exported by name. Their fields are part of the wire
shape, so a caller reads them through the maps:

| Type | Public fields |
| --- | --- |
| `FilterDef` | `media: Vec<String>`, `reads: Vec<String>`, `label: Option<String>` |
| `GrouperDef` | `media`, `reads`, `label: Option<String>`, `groups: Vec<String>`, `index: Option<bool>`, `count: Option<bool>`, `reverse: bool` |
| `OrderDef` | `media`, `reads`, `label: Option<String>`, `reverse: bool` |
| `LibraryDef` | `media`, `label`, `filters: Vec<String>`, `groupers`, `orders` |
| `ShelfDef` | `media`, `label`, `reverse: bool` |
| `CabinetDef` | `media`, `label`, `shelves: Vec<String>`, `orders: Vec<String>` |

A `media` or `reads` field accepts one value or a list of values in the JSON
form. Both arrive as a `Vec<String>`, so a single value is a one-element list.
The Lua loader derives `media` from the first step of each read, and an absent
`label` serializes without a `label` key.

### Methods

```rust
pub fn normalize(&mut self);
pub fn validate_reads(&self, declared_media: &[String]) -> anyhow::Result<()>;
pub fn library_media(&self, name: &str) -> Option<&str>;
pub fn shelf_media(&self, name: &str) -> Option<&str>;
pub fn validate_targets(&self) -> anyhow::Result<()>;
pub fn validate_presets(&self, declared_media: &[String]) -> anyhow::Result<()>;
```

- `normalize` sorts every map into declaration order, fills the grouper
  defaults, and records which targets the web app can offer. Unknown target
  names are left out of that list, so the client never offers a name that does
  not exist.
- `library_media` and `shelf_media` return the one media type a unit declares.
  They return `None` for an unknown name and for a unit that spans several
  media types, so a caller never guesses the first entry.
- `validate_reads` fails when a Filter, Grouper, or Order has no read, when a
  locator does not parse or names an undeclared media type, when a locator
  repeats in one unit, or when an Order takes more than one read for one media
  type.
- `validate_targets` fails when a library or cabinet names a target that does
  not exist, or names a target that does not declare every media type of the
  unit that references it.
- `validate_presets` checks every Preset's references, duplicates, cycles, and
  set and sequence grammar at configuration load.

### Grouper defaults

`normalize` fills two grouper fields:

| Field | Default |
| --- | --- |
| `index` | `false` |
| `count` | `true` when `index` is `false`, else `false` |

So a grouper shows counts unless the user asked for an index, and a grouper
shows neither only when both are set to `false`.

### Free helpers

```rust
pub fn applies_to(media: &[String], media_type: &str) -> bool;
pub fn single_media(media: &[String]) -> Option<&str>;
```

`applies_to` is true when the declared list names `media_type`. `single_media`
returns the only entry of a one-element list.

## `LogicEngine`

```rust
pub struct LogicEngine {
    pub manifest: LogicManifest,
    pub image_lookup: HashMap<String, CachedImageLookup>,
    pub path_owners: HashMap<PathBuf, Vec<OwnerTarget>>,
    /* the entity index, caches, and config path are crate-private */
}
```

The engine holds one entity index and one uid space `U` across every media
type. Media type bitmaps, Filter bitmaps, Grouper group bitmaps, Order
sequences, Order set bitmaps, and Shelf sequences all use uids from `U`. A media
type scopes reads and query results only.

### Build and reload

```rust
pub fn new(config_path: PathBuf, manifest: LogicManifest) -> Self;
pub fn evaluation_inputs(&self) -> Vec<EvaluationInput>;
pub fn apply_evaluations(
    &mut self,
    config_path: &Path,
    manifest: LogicManifest,
    results: HashMap<u32, EvaluatedEntity>,
);
pub fn clear(&mut self);
pub fn build_cache(&mut self);
pub fn observed_groups(&self) -> HashMap<String, Vec<String>>;
pub fn set_grouper_groups(&mut self, ordered: HashMap<String, Vec<String>>) -> bool;
```

- `new` builds an empty engine with no entities.
- `evaluation_inputs` returns each entity's uid, media type, and stored lock
  text for one evaluation pass.
- `apply_evaluations` stores the typed results, swaps the config path and
  manifest, and rebuilds every cache. An entity with no result loses its old
  evaluation, and every entity keeps its uid.
- `clear` drops every entity, lookup, cache, and counter. The next entity starts
  at uid `1` again.
- `build_cache` rebuilds the media type bitmaps, the identity order and rank,
  and every cache from the stored evaluations. Call it after a batch of
  `upsert_entity` calls.
- `observed_groups` returns each declared Grouper's observed group names in
  natural order, with duplicates removed. This is the input to the `groups`
  hook.
- `set_grouper_groups` stores the ordered group list on the manifest and
  returns true when a list changed.

### Indexing

```rust
pub fn upsert_entity(
    &mut self,
    entity: EntityRecord,
    images: Vec<ImageUpsert>,
    eval_res: EvaluatedEntity,
) -> anyhow::Result<()>;

pub fn remove_entity_by_type_and_path(
    &mut self,
    media_type: &str,
    path: &Path,
) -> Option<String>;
```

`upsert_entity` inserts or replaces one entity and its lookups.

- A duplicate id in a different directory is an error, unless the old directory
  no longer exists. In that case the old record is dropped first.
- A directory that now reports a different id drops the old id.
- The same playable URI can have several owners across media types. One owner
  replacing another keeps the rest.
- An image address that already exists was rendered with the same parameters,
  so only its owner list grows.

`remove_entity_by_type_and_path` canonicalizes the path, removes the entity, and
returns the id it had. It returns `None` when no entity matches.

### Reading the entity index

```rust
pub fn media_types(&self) -> Vec<(String, usize)>;
pub fn all_entities(&self) -> impl Iterator<Item = &EntityRecord>;
pub fn entity_keys(&self) -> BTreeSet<EntityKey>;
pub fn entity_count(&self) -> usize;
pub fn entity_record(&self, media_type: &str, id: &str) -> Option<&EntityRecord>;
pub fn entity_id_by_path(&self, media_type: &str, path: &Path) -> Option<&str>;
pub fn entity_dict(&self, media_type: &str, id: &str) -> Option<&RawValue>;
pub fn entity_json(&self, media_type: &str, id: &str) -> Option<Arc<str>>;
```

- `media_types` returns each media type with its entity count, sorted by name.
- `entity_keys` returns every indexed entity as its key. A watcher compares
  changed paths against these keys instead of holding the whole index.
- `entity_dict` returns the entity surface: id, path, tags, objects, and images.
- `entity_json` returns the verbatim lock text.
- A lookup by path canonicalizes the path before it compares.

## Requests

### `ViewParams`

```rust
pub struct ViewParams<'a> {
    pub media_type: &'a str,
    pub library: &'a str,
    pub library_filter: Option<&'a str>,
    pub sort: &'a str,
    pub filter: Option<(&'a str, &'a str)>,
    pub order: SortOrder,
}
```

One library view request: which media, which library, how filtered, and how
sorted.

### `request_view`

```rust
pub fn request_view(&self, params: ViewParams<'_>) -> Vec<String>;
```

Returns the entity ids of one view, in order.

- An unknown media type returns an empty list.
- An unknown library returns an empty list, except the default name `library`
  when the media type has no library membership at all. That case means "every
  entity of the media type".
- An unknown `library_filter` is ignored.
- A filter pair is `(key, value)`. A key of `search` matches the lowercased
  value against the entity id and its search texts. Any other key is a grouper
  name. An unknown grouper value returns an empty list.
- An unknown sort name returns every entity in the entity index's own key
  order, which is not sorted.
- `SortOrder::Reverse` reverses the finished list.

### `request_shelf_view`

```rust
pub fn request_shelf_view(
    &self,
    media_type: &str,
    shelf_key: &str,
    order_key: Option<&str>,
    order: SortOrder,
) -> Vec<String>;
```

Returns the entity ids of one shelf.

- An unknown media type or shelf returns an empty list.
- No order key, or the key `original`, keeps the shelf's own order.
- An unknown order key also keeps the shelf's own order.
- The order narrows to the shelf: only entities the shelf holds appear.

### `request_group`

```rust
pub fn request_group(
    &self,
    media_type: &str,
    library: &str,
    library_filter: Option<&str>,
    grouper: &str,
) -> Vec<GrouperBucket>;
```

Returns the buckets of one grouper inside a library view.

```rust
pub struct GrouperBucket {
    pub value: String,
    pub label: String,
    pub count: u64,
    pub children: Vec<GrouperBucket>,
}
```

- An empty view returns no buckets.
- A bucket appears only when at least one entity in the view holds its value.
- Buckets follow the Grouper's stored `groups` list. A value missing from the
  list falls back to natural order. A grouper with `reverse` set reverses the
  list.
- `children` is always empty today. The field keeps the shape the web app
  reads.

### `find_ids`

```rust
pub fn find_ids(&self, media_type: &str, query_str: &str) -> Vec<String>;
```

Resolves a query string to entity ids.

- An empty query, after trim, returns every id of the media type.
- A query that names a library, a filter, or a shelf returns that unit's ids.
- Any other query is a case-insensitive substring search over the entity id and
  its search texts.

## Set and sequence primitives

```rust
pub enum SetExpr {
    True,
    False,
    Media { media: String, id: Option<String> },
    Filter(String),
    Grouper { grouper: String, group: Option<String> },
    Order(String),
    And(Vec<SetExpr>),
    Or(Vec<SetExpr>),
    Not(Box<SetExpr>),
}

pub struct Sequence {
    pub order: Option<String>,
    pub reverse: bool,
}
```

`SetExpr` and `Sequence` deserialize from the wire shapes in the Logic model
spec. Shape errors name the field and its path. Unknown Filter, Grouper, Order,
Media type, and Grouper group names fail validation.

```rust
pub fn validate_set(&self, expr: &SetExpr) -> anyhow::Result<()>;
pub fn evaluate_set(&self, expr: &SetExpr) -> anyhow::Result<RoaringBitmap>;
pub fn validate_sequence(&self, sequence: &Sequence) -> anyhow::Result<()>;
pub fn sequence(&self, sequence: &Sequence) -> anyhow::Result<Vec<u32>>;
```

- Every set leaf is one bitmap over the one universe `U`.
- Empty `and` is `U`, empty `or` is the empty bitmap, and `not` complements
  inside `U`.
- The Order set form contains keyed entities only.
- A sequence walks the full Order sequence, including the keyless tail. An
  omitted order uses the builtin identity sequence over `(media_type, id)`.
- `reverse` reverses the full sequence.

## Presets

```rust
pub struct PresetRef {
    pub role: String,
    pub name: String,
}

pub struct PresetDef {
    pub label: Option<String>,
    pub set: SetExpr,
    pub sequence: Sequence,
    pub filters: Vec<String>,
    pub orders: Vec<String>,
    pub groupers: Vec<String>,
    pub presets: Vec<PresetRef>,
}

pub struct PresetRegistry { /* nested by role and then name */ }
```

A Preset reference serializes as a two-element array `[role, name]`. A
`PresetDef` deserializes from a closed definition: an unknown field fails.
`set` defaults to `true` and `sequence` defaults to `{ "reverse": false }`. The
wire entry always carries `set` and `sequence`; an absent `label` and empty
lists are omitted.

`LogicManifest::validate_presets` checks every Preset at configuration load:

- every name in `filters`, `orders`, and `groupers` exists in its kind;
- no list repeats a name;
- every child Preset exists and no child reference repeats;
- the Preset graph is acyclic;
- `set` matches the set grammar and names declared Media types and units;
- `sequence` names a declared Order.

Every error names the Preset and the field. A Grouper with no declared `groups`
list passes any group name at configuration load, because its groups are unknown
until an evaluation pass runs.

## The View query

```rust
pub struct ViewRequest {
    pub set: SetExpr,
    pub sequence: Sequence,
    pub groupers: Option<Vec<String>>,
    pub branches: Option<Branches>,
}

pub enum Branches {
    All(Vec<Steps>),
    PerMedia(BTreeMap<String, Vec<Steps>>),
}

pub struct ViewResponse {
    pub targets: Vec<ViewRow>,
    pub groups: Option<Vec<ViewGroup>>,
}

pub struct ViewRow {
    pub media: String,
    pub id: String,
    pub tree: Option<Value>,
}

pub struct ViewGroup {
    pub group: String,
    pub indices: Vec<usize>,
    pub groups: Option<Vec<ViewGroup>>,
}

pub fn view(&self, request: &ViewRequest) -> Result<ViewResponse, ViewError>;
```

`LogicEngine::view` validates the set, the sequence, the Grouper names, and the
branches map keys before it reads any Entity. It evaluates the set to one
bitmap, walks the sequence, and keeps the uids in the set. Rows follow the
sequence order.

- `branches` is omitted, a list for every row, or a map per Media type. A
  branch is an entity-rooted `Steps` path. `branches: []` returns the full Lock
  envelope; `branches: [[]]` returns the whole entity object.
- A tree combines branches by shared prefix, and a prefix path wins. A missing
  key stays absent. An array keeps its source length with `null` gaps at
  unselected positions.
- A group carries 0-based positions into the `targets` array. Group order is
  the Grouper's `groups` list, or natural order when the list is empty. Empty
  groups are omitted. A chain nests in request order, and every level's indices
  point at the top-level rows.
- `ViewError::Invalid` is a request error. `ViewError::CorruptLock` means a
  stored Lock could not be read for a tree projection.

## Records

### `EntityRecord`

```rust
pub struct EntityRecord {
    pub media_type: String,
    pub id: String,
    pub path: PathBuf,
    pub raw_json: Arc<str>,
    pub dict_raw: Box<RawValue>,
    pub search_texts: Vec<String>,
    pub locations: Vec<LocationOwner>,
    pub image_namespaces: Vec<(String, String)>,
}
```

- `raw_json` is the verbatim lock text, stored as a string.
- `dict_raw` is the entity surface, also a string. A client read needs no
  serialization step.
- `search_texts` holds lowercased text for the search filter.
- `image_namespaces` maps a namespace to an image address, so a namespace wipe
  can remove its addresses.

### The idle memory rule

`docs/adr/0001-raw-lock-json-in-entity-record.md` fixes the memory shape of the
index. The rules are:

- The index holds no parsed `LockFile` tree. A parsed tree of 1,000 albums adds
  roughly 50 to 80 MB of idle memory on top of the stored strings.
- `raw_json` and `dict_raw` stay strings. Neither is stored as a parsed tree.
- A config reload parses `raw_json` one entity at a time. The CPU and heap cost
  is short, so idle memory stays low.
- Every auxiliary lookup stays typed and compact. `OwnerTarget` and
  `EvaluatedEntity` must not clone `NodeLock` tags or `serde_json::Value`
  trees next to those strings.

### Path owners

```rust
pub struct LocationOwner {
    pub path: PathBuf,
    pub steps: Steps,
    pub file: bool,
}

pub struct OwnerTarget {
    pub media: String,
    pub id: String,
    pub steps: Steps,
}
```

`LocationOwner` is one non-virtual Location of an entity: the canonical path,
the steps from the entity root to the owning Node (empty for the root), and
whether the Location is a file. `EntityRecord.locations` holds the root and
every node Location.

`OwnerTarget` is the target identity that owns a path. `path_owners` maps each
canonical path to its owners, sorted by media type, id and steps. One media
type owns a path at most once.

### Image lookups

```rust
pub struct ImageSpecMeta {
    pub edit: Option<ImageEditMeta>,
}

pub struct ImageEditMeta {
    pub fit: String,
    pub filter: String,
    pub width: u32,
    pub height: u32,
}

pub struct CachedImageLookup {
    pub spec: ImageSpecMeta,
    pub sources: Vec<(EntityKey, PathBuf)>,
}

pub struct ImageUpsert {
    pub address: String,
    pub spec: ImageSpecMeta,
    pub source: PathBuf,
}
```

`width` and `height` are the rendered size copied from the lock, so a rebuild
renders straight to that size instead of resolving a box again.

`CachedImageLookup` is the cold-cache recovery data for one address: how to
render it and every source that produced it.

### `EvaluatedEntity`

```rust
pub struct EvaluatedEntity {
    pub libraries: BTreeSet<String>,
    pub filters: BTreeSet<String>,
    pub shelves: BTreeSet<String>,
    pub groupers: HashMap<String, Vec<String>>,
    pub orders: HashMap<String, SortKey>,
    pub shelf_sorts: HashMap<String, SortKey>,
}
```

One entity's logic hook results, already typed. The caches are built from these
fields, so a hook result never travels as a JSON map.

- A library, filter, or shelf appears only when its hook returned `true`.
- `groupers` holds the bucket names each grouper returned, in hook order.

## Sort keys

```rust
pub enum SortKey {
    Null,
    Bool(bool),
    Number(i64),
    Float(f64),
    String(String),
    Tuple(Vec<SortKey>),
}

pub enum SortOrder {
    Forward,
    Reverse,
}

pub enum SortSection {
    Orders,
    ShelfSorts,
}
```

`SortKey` is one validated sort value. A tuple is a flat list of scalars. An
Order packs its multiple return values with a count, so trailing `nil` slots
survive. Zero values or an all-`nil` tuple become `Null`, which sorts last.

An Order uses a compact adaptive key over its finished hook tuple. It keeps
five `u32` slots inline and a spill list for longer tuples. A low-cardinality
slot uses a dense rank; a slot with more than 1024 unique values keeps a side
list and compares those values directly. The comparator compares the finished
hook tuple slot by slot, then the precomputed `(media_type, id)` identity rank.
Keyless entities form a tail in identity order. The Order sequence contains the
full universe and its set form contains keyed entities only.

The shared `SortKey` order is total, so every value has a place:

1. Two numbers compare by value. Integers and floats mix.
2. Two booleans compare `false` before `true`.
3. Two strings compare in natural order, so `2` comes before `10`.
4. Two tuples compare element by element. A shorter prefix sorts first, so
   `{1}` is less than `{1, 1}`.
5. Values of different kinds compare by rank: bool, number, string, tuple,
   null. A null therefore sorts last.

`SortOrder::Forward` keeps the ascending order. `Reverse` flips the finished
list.

`SortSection` names the two result fields that carry sort keys. `field()`
returns `"orders"` or `"shelf_sorts"`. `unit()` returns `"order"` or `"shelf"`
for error messages.

Tie-breaking belongs to each caller: an Order breaks ties by identity rank, a
Shelf breaks ties by entity media type and id, and a node sort breaks them by
location.
