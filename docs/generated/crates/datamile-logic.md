# `datamile-logic`

The query index: one uid space across every media type, the logic manifest, the
predicate and sequence primitives, the View query, and the Preset registry. The
crate depends on `datamile-lock` for the lock types.

It must not depend on `mlua` or `datamile-domain`. The index holds typed data
and never runs Lua. The media engine evaluates the logic hooks and hands the
typed result in.

## The logic manifest

```rust
pub struct LogicManifest {
    pub filters: IndexMap<String, FilterDef>,
    pub facets: IndexMap<String, FacetDef>,
    pub orders: IndexMap<String, OrderDef>,
    pub presets: PresetRegistry,
    /* declaration-order lists are crate-private */
}
```

The logic manifest is pure data, built once from Lua. The maps keep the order
the user wrote, and each map also keeps a private order list that `normalize`
fills.

| Type | Public fields |
| --- | --- |
| `FilterDef` | `reads: Vec<String>` |
| `FacetDef` | `reads: Vec<String>`, `values: Vec<String>` |
| `OrderDef` | `reads: Vec<String>` |

A `reads` field accepts one string or a list of strings in the JSON form. Both
arrive as a `Vec<String>`, so a single value is a one-element list. `FacetDef`
`values` holds the resolved facet value order after an evaluation pass.

### Methods

```rust
pub fn normalize(&mut self);
pub fn read_locators(&self) -> anyhow::Result<BTreeMap<String, BTreeMap<String, Steps>>>;
pub fn read_locators_for(&self, media_type: &str) -> anyhow::Result<BTreeMap<String, Steps>>;
pub fn validate_reads(&self, declared_media: &[String]) -> anyhow::Result<()>;
pub fn validate_presets(
    &self,
    declared_media: &[String],
    declared_actions: &[String],
) -> anyhow::Result<()>;
```

- `normalize` sorts every map into declaration order.
- `read_locators` collects every distinct read locator from every unit's reads,
  grouped by the Media type its first step names.
- `read_locators_for` returns the read locator map for one Media type.
- `validate_reads` fails when a Filter, Facet, or Order has no read, when a
  locator does not parse or names an undeclared Media type, when a locator
  repeats in one unit, or when an Order takes more than one read for one Media
  type.
- `validate_presets` checks every Preset's identity, fields, Action reference,
  predicate, sequence, split, child references, duplicates, and cycles.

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
type. Media type bitmaps, Filter bitmaps, Facet value bitmaps, Order sequences,
and Order set bitmaps all use uids from `U`. A media type scopes reads and query
results only.

### Build and reload

```rust
pub fn new(config_path: PathBuf, manifest: LogicManifest) -> Self;
pub fn evaluation_inputs(&self) -> Vec<EvaluationInput>;
pub fn read_chunk_gaps(
    &self,
    manifest: &LogicManifest,
) -> anyhow::Result<Vec<ReadChunkJob>>;
pub fn sync_read_chunks(
    &mut self,
    manifest: &LogicManifest,
    built: &HashMap<u32, BTreeMap<String, BytecodeChunk>>,
) -> anyhow::Result<()>;
pub fn apply_evaluations(
    &mut self,
    config_path: &Path,
    manifest: LogicManifest,
    results: HashMap<u32, EvaluatedEntity>,
);
pub fn clear(&mut self);
pub fn build_cache(&mut self);
pub fn observed_facet_values(&self) -> HashMap<String, Vec<String>>;
pub fn set_facet_values(&mut self, ordered: HashMap<String, Vec<String>>) -> bool;
```

- `new` builds an empty engine with no entities.
- `evaluation_inputs` returns each Entity's uid, Media type, and read chunk
  handles for one evaluation pass.
- `read_chunk_gaps` lists each Entity's missing read chunks for a new manifest.
- `sync_read_chunks` keeps unchanged chunks, installs the built new chunks, and
  drops removed reads. A missing required chunk is an error.
- `apply_evaluations` stores the typed results, swaps the config path and
  manifest, and rebuilds every cache. An Entity with no result loses its old
  evaluation, and every Entity keeps its uid.
- `observed_facet_values` returns each declared Facet's observed values in
  natural order with duplicates removed.
- `set_facet_values` stores each Facet's ordered value list on the manifest and
  reports whether any list changed.

A Filter, Facet, or Order contributes to caches only for Media types covered by
the first segment of its reads.

### Evaluated results

```rust
pub struct EvaluatedEntity {
    pub filters: BTreeSet<String>,
    pub facets: HashMap<String, Vec<String>>,
    pub orders: HashMap<String, SortKey>,
}
```

One Entity's typed hook results. A Filter name appears when its hook returned
`true`. Each Facet carries the values its hook returned in hook order. Each
Order carries its validated sort key.

## Predicate, sequence, and split

```rust
pub enum PredicateExpr {
    True,
    False,
    Media { media: String, id: Option<String> },
    Filter(String),
    Facet { facet: String, value: Option<String> },
    Order(String),
    And(Vec<PredicateExpr>),
    Or(Vec<PredicateExpr>),
    Not(Box<PredicateExpr>),
}

pub struct Sequence {
    pub order: Option<String>,
    pub reverse: Option<bool>,
}

pub struct FacetLeaf { pub facet: String }
pub struct Split(/* non-empty list of unique facet leaves */);
```

`evaluate_predicate` validates and evaluates a predicate bitmap over `U`.
`sequence` validates and walks an Order sequence or the builtin identity
sequence. `Sequence::reverse_enabled` returns whether the sequence reverses.
`Split` deserializes as a non-empty array of `{ "facet": name }` leaves and
rejects duplicates.

Shape errors name the field path. Unknown Filter, Facet, Order, Media type, and
facet value names fail validation. A known Media type with an absent Entity id
selects nothing.

## The View query

```rust
pub struct ViewRequest {
    pub predicate: PredicateExpr,
    pub sequence: Sequence,
    pub split: Option<Split>,
    pub branches: Option<Branches>,
}

pub struct ViewResponse {
    pub targets: Vec<ViewTarget>,
    pub trees: Option<BTreeMap<String, BTreeMap<String, Value>>>,
    pub buckets: Option<Vec<ViewBucket>>,
}

pub struct ViewTarget { pub media: String, pub id: String }

pub struct ViewBucket {
    pub facet: String,
    pub value: String,
    pub targets: Vec<ViewTarget>,
    pub buckets: Option<Vec<ViewBucket>>,
}
```

`LogicEngine::view` validates the predicate, sequence, split, and branches
before reading any Entity.

- `targets` lists the selected targets in sequence order.
- `trees` is present when `branches` is requested and maps Media type then
  Entity id to the projected tree. A Media type entry of `[]` returns the
  full Lock envelope. A Media type entry of `[[]]` returns the whole Entity
  object.
- `buckets` is present when `split` is requested. Bucket order follows the
  Facet value order. Member targets use canonical target identity order. A
  multi-valued Facet places a target in each matching bucket. A non-final
  bucket carries `buckets`, including `[]`.
- `ViewError::Invalid` is a request error. `ViewError::CorruptLock` means a
  stored Lock cannot be read for a tree projection.

## Presets

```rust
pub struct PresetDef {
    pub label: Option<String>,
    pub description: Option<String>,
    pub action: Option<String>,
    pub predicate: Option<PredicateExpr>,
    pub sequence: Option<Sequence>,
    pub split: Option<Split>,
    pub presets: Option<Vec<PresetRef>>,
}

pub struct PresetRef { pub role: String, pub name: String }

pub struct PresetRegistry { /* role -> name -> PresetDef */ }
```

Every Preset field serializes only when declared. `PresetRegistry` provides
`insert`, `contains`, `preset`, `iter`, `roles`, and `is_empty`. A Preset
identity serializes as `[role, name]`.

## Order sort keys

`SortKey` is the validated hook return value. `sort_order` builds one Order's
sequence and keyed Entity bitmap. Slots compare missing, number, string, nil;
numbers compare numerically, strings compare in natural order, a shorter prefix
sorts first, equal tuples break by Entity identity, and keyless Entities form
the tail in identity order.
