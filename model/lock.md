# Lock

Owns: the Lock envelope, entity and node fields, tag, info, and object value rules, image and node entry shapes, locator re-exports, the lock write contract, and lock error identifiers.
Code homes: crates/datamile-lock

A Lock is the compiled plain-JSON record of one Entity. It is the only
artifact the index, View queries, Logic evaluation, and Actions read. The
lock owns the on-disk entity shape, tags, info, objects, images, and Nodes.

## File

A compiled Entity lives in a directory `dir`. Its Lock file is:

```
<dir>/<media_type>.lock.json
```

- A file is a Lock file when its name ends with `.lock.json`. The suffix
  check ignores the name before it.
- The file holds pretty-printed UTF-8 JSON, two-space indented. Field
  order below is the serialized order. A reader ignores unknown fields.

The envelope is one object with exactly one key, the Media type:

```json
{
  "album": {
    "id": "SAW 85-92",
    "location": { "kind": "dir", "path": "/library/SAW 85-92" },
    "tags": { "album": "Selected Ambient Works 85-92", "genre": ["Ambient", "IDM"] },
    "info": { "total_discs": 1 },
    "objects": { "rating": 5 },
    "images": {
      "cover": [
        {
          "address": "3fJk9mQ1xYzAbCdE",
          "width": 500,
          "height": 500,
          "source": {
            "file": {
              "path": "/library/SAW 85-92/cover.png",
              "byte_size": 18322,
              "mtime": 1730000000
            }
          }
        }
      ]
    },
    "nodes": {
      "track": [
        {
          "location": {
            "kind": "file",
            "path": "/library/SAW 85-92/01.flac",
            "byte_size": 42000000,
            "mtime": 1730000000
          },
          "tags": { "title": "Xtal" },
          "info": { "tracknumber": 1 }
        }
      ]
    }
  }
}
```

Reading an envelope with zero keys, two or more keys, or a key other than
the requested Media type fails with `a lock holds exactly one media type,
found N` or `Lock names media type '<found>' but '<expected>' was
requested`.

## Entity fields

Field order is `id`, `location`, `tags`, `info`, `objects`, `images`, `nodes`.
Every field after `location` is omitted when empty.

| Field | Type | Rule |
| --- | --- | --- |
| `id` | string | Non-empty. The Entity id inside its Media type. |
| `location` | Entity location | Always present. The Entity root directory. |
| `tags` | object | Tag names to text tag values. |
| `info` | object | Info names to typed scalar or scalar list values. |
| `objects` | object | Object names to arbitrary JSON values. |
| `images` | object | Image namespace to a list of image entries. |
| `nodes` | object | Node list name to an ordered list of node entries. |

The compiler assigns the Entity id and does not write it into `tags` or
`info`. A declared field named `id` is ordinary data.

An Entity location is `{ "kind": "dir", "path": "<absolute path>" }`. The
`kind` is always `"dir"`. A non-absolute `path`, including a `~` path,
fails with `Entity location path must be absolute: <path>`. A `kind` other
than `"dir"` fails with `entity location kind must be 'dir', got '<kind>'`.

The lock parser checks only that a path is absolute. Canonicalization runs
at index ingest and at compile, as described in `model/locations.md`.

A node location is `{ "kind": "file" | "dir", "path": "<absolute path>" }`,
with `byte_size` and `mtime` (whole seconds since the Unix epoch) present
for `kind: "file"` and absent for `kind: "dir"`. A relative node location
path, including a `~` path, fails the parse with `Lock '<media_type>' entity
'<id>' has relative node path '<path>'; recompile the lock`.

## Tags

Tags is a JSON object of tag name to tag value. Names serialize in byte
string order.

- A tag value is a non-empty string, or a non-empty list of non-empty
  strings. A one-item list stays a list.
- An empty string, an empty list, an empty object, and `null` fail with
  `tag values must not be empty` wherever they occur in the value.
- A number, a boolean, a non-empty object, or a list item that is not a
  string fails with `tag values must be strings or string lists`.
- The empty-value rule fires before the type rule.

The `Tags` value has one reader:

| Call | Result |
| --- | --- |
| `text(name)` | The scalar string. Absent on a list. |

Example:

```json
{ "album": "Selected Ambient Works", "genre": ["Ambient", "IDM"] }
```

## Info

Info is a JSON object of info name to info value. Names serialize in byte
string order. An info name is a non-empty string matching `[a-z0-9_]+` that
is not all digits.

- An info value is a scalar or a non-empty list of scalars of one kind.
  A scalar is a string, an integer, a finite float, or a boolean. Integer
  and float share one number kind, so a list mixes them freely. A list that
  mixes kinds fails with `info lists must be homogeneous`.
- An empty string, an empty list, an empty object, and `null` fail with
  `info values must not be empty` wherever they occur in the value.
- A non-empty object, or a list item that is not a scalar, fails with
  `nested tables are not info values`.
- Numbers must be finite and, when written as an integer, fit in signed 64
  bits. Errors: `info numbers must be finite`, `integer info exceeds the
  i64 range`.
- The empty-value rule fires first, then the scalar rules for type,
  finiteness, and integer range, then the homogeneous-kind rule.

The `Info` value has two readers:

| Call | Result |
| --- | --- |
| `text(name)` | A string unchanged, an integer as decimal text, or a float in JSON number form (`1.0` stays `1.0`). Absent on a boolean or list. |
| `number(name)` | A non-negative integer from an integer or a string of ASCII digits (`"007"` reads as 7). A digit string above `2^63 - 1` is absent. Absent on a negative integer, float, boolean, list, or other string. |

A boolean or a list is read directly from the Lock.

Example:

```json
{ "total_discs": 1, "duration_ms": 294000, "labels": ["Warp", "Sire"] }
```

## Objects

Objects is a JSON object of object name to any JSON value. Object keys
serialize in recursive byte string order.

- An object hook result converts to its JSON tree through the value
  conversion in `config/stdlib.md`. The cached value and the Lock value are
  that JSON tree.
- In stored Lock JSON, empty strings, `null`, empty arrays, and empty
  objects are values and stay in place.
- A stored object `null` exists only in Lock JSON, View trees, and clients.
  Lua reads an object `null` as an absent key and never writes it back.
- A `nil` object hook result leaves that object name absent.
- A non-finite number in an object hook result fails with `object numbers
  must be finite` and names the field.

## Images

Images is a JSON object of Image namespace to a list of image entries.
Namespaces serialize in byte string order; entries keep compile order. A
namespace with no entries is dropped.

An entry has this field order:

| Field | Type | Rule |
| --- | --- | --- |
| `address` | string | The Image address of the master. See `library/images.md`. |
| `width` | number | Rendered width in pixels. |
| `height` | number | Rendered height in pixels. |
| `edit` | object | Optional. Present when the source was resized. |
| `source` | object | `{ "file": { "path", "byte_size", "mtime" } }`. |

`edit` carries `fit` (`"crop"` or `"inside"`) and `filter` (a filter name).
`source.file.path` is an absolute canonical path. A relative or `~` source
file path fails the parse with `Shape` and names the Entity, image
namespace, and path. `mtime` is whole seconds.

## Nodes

Nodes is a JSON object of node list name to an ordered list of node
entries. Lists serialize in byte string order; entries keep the order the
compile produced.

A node entry has this field order:

`location` (optional), `tags`, `info`, `objects`, `images`, `nodes`.

The field rules equal the Entity field rules. A node entry with no
location and no data is pruned, and an empty node list is dropped. A child
list nests in `nodes`.

## Locator types

The lock crate owns `Step`, `Steps`, `Locator`, and `expand_locator`.
Their contract is in `model/locator.md`. This document owns the file
layout those types describe.

## Write contract

Writing a Lock compares the serialized bytes with the current file text:

- When the text equals the new bytes, the write is a no-op and reports
  `modified: false`. It writes no file and declares no self-write.
- Otherwise the new bytes go through `write_atomic` into a temp file in the
  same directory and rename over the lock path. This write path may declare
  the temp and target paths as self-writes; see `library/storage.md`.
- A permission or read-only-filesystem error reports `ReadOnly`: `<path>
  could not be updated; datamile cannot recompile on a read-only path`.
  Every other IO failure reports `Write`: `Failed to write lock <path>`.
- A read failure reports `Read`: `Failed to read lock <path>`.

A Lock is never an input. While compiling an Entity, a hook read of any
file ending `.lock.json` fails with `compile cannot read lock file '<path>';
a lock is never an input`, and directory walks through the `d.fs`
traversal functions hide lock files. Dirty tracking skips them the same
way for every Entity.

## Error identifiers

The lock error set is `Read`, `RelativeLocation`, `RelativeNodeLocation`,
`Parse`, `Shape`, `MediaTypeMismatch`, `InvalidTargetPath`, `ReadOnly`, and
`Write`. A message names the path, the Media type, the Entity id, and the
bad value where each applies.

- `Read` is a lock file read failure. `Write` is a write failure and
  `ReadOnly` is a read-only write target.
- `Parse` is invalid JSON text. Its message carries the parser error with
  line and column.
- `Shape` is valid JSON that breaks a field or value rule in this document,
  including a relative or `~` image source path. Its message names the map
  or field and the bad value.
- `RelativeLocation` is a non-absolute Entity location path.
- `RelativeNodeLocation` is a non-absolute Node location path.
- `MediaTypeMismatch` is an envelope without exactly one key or with a key
  other than the requested Media type.
- `InvalidTargetPath` is a locator or Steps path that breaks
  `model/locator.md`.

The Tags and Info rules run on a hook result, on a compiled Lock, and on a
stored Lock read. A stored Lock that breaks one fails with `Shape`.

## Boundaries

- `model/locator.md` owns the step and locator syntax and the
  lock-rooted split.
- `model/locations.md` owns path admission, absolute Location paths,
  canonicalization, and path owner uniqueness.
- `library/compile.md` owns how a compile produces the Lock and its
  source files.
- `library/images.md` owns image addresses and master rendering.
- `library/storage.md` owns atomic writes, self-writes, and the object
  cache layout.
- `engine/logic.md` owns Logic hooks that read the Entity value; the Lock
  is the value they read.
