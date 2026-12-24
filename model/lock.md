# Lock

Owns: the Lock envelope, entity and node fields, tag and object normalization, image and node entry shapes, locator re-exports, the lock write contract, and lock error identifiers.
Code homes: crates/datamile-lock

A Lock is the compiled plain-JSON record of one Entity. It is the only
artifact the index, View queries, Logic evaluation, and Actions read. The
lock owns the on-disk entity shape, tags, objects, images, and Nodes.

## File

A compiled Entity lives in a directory `dir`. Its Lock file is:

```
<dir>/<media_type>.lock.json
```

- A file is a Lock file when its name ends with `.lock.json`. The suffix
  check ignores the name before it.
- The file holds pretty-printed UTF-8 JSON, two-space indented, with a
  trailing newline.
- Field order below is the serialized order. A reader ignores unknown fields.

The envelope is one object with exactly one key, the Media type:

```json
{
  "album": {
    "id": "SAW 85-92",
    "location": { "kind": "dir", "path": "/library/SAW 85-92" },
    "tags": { "album": "Selected Ambient Works 85-92" },
    "objects": { "rating": 5 },
    "images": {
      "cover": [
        {
          "address": "3fJk9mQ1xYzAbCdE",
          "width": 500,
          "height": 500,
          "source": {
            "file": {
              "path": "cover.png",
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
          "tags": { "title": "Xtal", "number": 1 }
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

Field order is `id`, `location`, `tags`, `objects`, `images`, `nodes`.
Every field after `location` is omitted when empty.

| Field | Type | Rule |
| --- | --- | --- |
| `id` | string | Non-empty. The Entity id inside its Media type. |
| `location` | Entity location | Always present. The Entity root directory. |
| `tags` | object | Tag names to tag values. |
| `objects` | object | Object names to arbitrary JSON values. |
| `images` | object | Image namespace to a list of image entries. |
| `nodes` | object | Node list name to an ordered list of node entries. |

An Entity location is `{ "kind": "dir", "path": "<absolute path>" }`. The
`kind` is always `"dir"`. A non-absolute `path` fails with `Entity
location path must be absolute: <path>`. A `kind` other than `"dir"` fails
with `entity location kind must be 'dir', got '<kind>'`.

The lock parser checks only that a path is absolute. Canonicalization runs
at index ingest and at compile, as described in `model/locations.md`.

A node location is `{ "kind": "file" | "dir", "path": "<absolute path>" }`,
with `byte_size` and `mtime` (whole seconds since the Unix epoch) present
for `kind: "file"` and absent for `kind: "dir"`. A relative node location
path fails the parse with `Lock '<media_type>' entity '<id>' has relative
node path '<path>'; recompile the lock`.

## Tags

Tags is a JSON object of tag name to tag value. Names serialize in byte
string order.

- A tag value is one scalar: string, integer, finite float, or boolean, in
  one of two forms. Either a scalar, or a non-empty list of scalars of one
  kind. A list mixes integer and float freely; a list of strings and a
  number fails with `tag lists must be homogeneous`.
- An empty string, `null`, an empty list, and an empty object are dropped.
  The tag is then absent. They are not errors.
- A nested object fails with `nested tables are not tag values`.
- Numbers must be finite and, when written as an integer, fit in signed 64
  bits. Errors: `tag numbers must be finite`, `integer tag exceeds the i64
  range`.

Two readers fetch the common shapes:

| Call | Result |
| --- | --- |
| `text(name)` | Scalar string, string list, int, and float text. Absent on a boolean or list of ints. |
| `number(name)` | Non-negative integer, or string of digits. Absent on a float, boolean, or list. |

Examples:

```json
{ "album": "Selected Ambient Works", "number": 1, "genres": ["Ambient", "IDM"] }
```

`id` is assigned the Entity id by the compiler and is not stored in
`tags`.

## Objects

Objects is a JSON object of object name to any JSON value. Keys sort
recursively in byte string order. This normalization runs on write and on
read:

- Empty strings, `null`, empty objects, and empty arrays are removed from
  objects and arrays.
- An object entry that becomes empty is dropped.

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
`source.file.path` is relative to the Entity root when the source file is
inside it, and absolute otherwise. `mtime` is whole seconds.

## Nodes

Nodes is a JSON object of node list name to an ordered list of node
entries. Lists serialize in byte string order; entries keep the order the
compile produced.

A node entry has this field order:

`location` (optional), `tags`, `objects`, `images`, `nodes`.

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
`Json`, `MediaTypeMismatch`, `InvalidTargetPath`, `ReadOnly`, and `Write`.
A message names the path, the Media type, the Entity id, and the bad value
where each applies. The JSON parse error from `Json` carries the parser
message for a malformed file.

## Boundaries

- `model/locator.md` owns the step and locator syntax and the
  lock-rooted split.
- `model/locations.md` owns absolute Location paths, canonicalization, and
  path owner uniqueness.
- `library/compile.md` owns how a compile produces the Lock and its
  source files.
- `library/images.md` owns image addresses and master rendering.
- `library/storage.md` owns atomic writes, self-writes, and the object
  cache layout.
- `engine/logic.md` owns Logic hooks that read the Entity value; the Lock
  is the value they read.
