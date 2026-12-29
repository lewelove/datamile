# Images

Owns: the image hook result shape and validation, the Image address rule, master rendering and storage, derivative naming and encoding, and the `/api/images/{file}` route.
Code homes: crates/datamile-images, crates/datamile-server, crates/datamile-domain

An Image is a named artwork namespace on a Media root or Node. Its hook
returns source files and an optional edit. Compile renders each source
into a content-addressed Image master. The server serves derivative
copies of a master per request.

## Declaration

A Media root or Node declares an Image with the `image(name, fn)` method
on the definition object returned by `d.media` or `d.node`:

```lua
local album = d.media("album", {
  init = "~/library",
  select = function(dir) return d.fs.roots(dir, "album.toml") end,
  id = function(ctx) return ctx.tags.album end,
})

album.image("main", function(ctx)
  return {
    sources = d.fs.abspath("cover.png"),
    edit = { fit = { "crop", 500, 500 } },
  }
end)
```

The namespace name is a non-empty string. The hook must be a function. A
bad name or hook fails and names the owner (`d.media '<name>'` or
`d.node '<name>'`), the `image` method, and the name. A name may repeat
across methods. A second call for the same namespace replaces the earlier
hook. The hook is called with `ctx` during compile. A `nil` result omits the
namespace. A result is one spec table or a list of spec tables for that
namespace. A namespace with no entries is dropped.

## Image spec

A spec table has two fields:

| Field | Type | Rule |
| --- | --- | --- |
| `sources` | string or list of strings | Source file paths. Empty strings are skipped. |
| `edit` | table | Optional. Absent means an untouched copy. |

`edit` accepts exactly `fit` and `filter`:

- `filter` is optional and defaults to `catmullrom`.
- `fit` is required and is the three-element list `{ mode, width, height }`.
  `mode` is `crop` or `inside`. `width` and `height` are integers in
  `1..=4096`, where 4096 is the largest image dimension.
- A filter name is one of `box`, `bilinear`, `catmullrom`, `gaussian`,
  `hamming`, `lanczos`, `mitchell`. Mode, filter, and format names compare
  case-insensitively.
- Unknown keys fail. A top-level `fit` or `filter` key fails with a hint
  that it belongs inside `edit`. An empty `edit` table fails.

Example spec with a filter:

```lua
{ sources = { "/music/Album/cover.png", "/music/Album/back.png" }, edit = { fit = { "inside", 800, 800 }, filter = "lanczos" } }
```

## Source resolution

Image hooks run in the Entity compile working directory, so a relative
`d.fs` path inside the hook resolves from the Entity root. A source path is
an output path: a non-empty source is absolute after expanding a leading
`~` or `~/...`. A relative source fails the compile and names the owner,
the image namespace, and the source path. Empty strings are skipped. The
absolute path canonicalizes; `~user` is not expanded.

- A source that is missing or not a regular file is skipped; it produces
  no image entry. A source that fails decode or read is also skipped.
- A non-skip failure of the master render fails the compile and names the
  namespace and the source path.
- A source outside the Entity root records an external dependency; see
  `library/compile.md`.
- The Lock stores the source path as its canonical absolute path; see
  `model/lock.md`.

## Master address and storage

A master is the QOI file at:

```
<cache_root>/images/<address>/master.qoi
```

The render first probes the source: dimensions from the header, the
lowercased format name or `unknown`, the byte size, whole-second mtime,
and the blake3 hash of the source bytes. A probe result is cached per
source stamp; see `library/storage.md`.

An edit whose rendered dimensions equal the source dimensions becomes the
identity edit. The address is the first 16 characters of the unpadded
base64url blake3 digest of:

- identity: `none`, a `0x00` byte, then the raw source hash bytes.
- edit: the fit mode string, `0x00`, the target width as four
  little-endian bytes, the target height as four little-endian bytes, the
  filter name, `0x00`, then the raw source hash bytes.

The address covers the source bytes and the requested render, so one
source with one edit always maps to one master path.

Master rendering:

- A master that already exists is not decoded or rewritten. The render
  still probes the source to compute the address.
- An identity master encodes the decoded source as QOI with RGBA when the
  source has alpha, otherwise RGB.
- An edited master converts the source to RGB, resizes it, and encodes it
  as QOI. `crop` fills the target box and crops the overflow. `inside`
  scales to fit the box, rounds, clamps each edge to `1..=4096`, and
  resamples.
- All master writes go through atomic write; see `library/storage.md`.

One Image address can be shared by several namespaces and Media types,
because the master depends only on the source bytes and the edit.

## Derivatives

A derivative is a copy of a master for one request size, filter, quality,
and wire format. It lives beside the master in the same directory:

```
<cache_root>/images/<address>/<derivative filename>
```

The derivative file name is:

```
s<size>[_<filter>][_q<quality>].<ext>
```

- `<size>` is the requested max edge in pixels, clamped to `1..=4096`.
- `_<filter>` appears only when the requested size differs from the
  master's larger edge.
- `_q<quality>` appears only for `jpg`.
- Extensions: `qoi`, `bmp`, `png`, `jpg`. `jpeg` is accepted on input and
  aliases `jpg`.

| Format | MIME type | Encoder |
| --- | --- | --- |
| `qoi` | `image/x-qoi` | QOI, RGB |
| `bmp` | `image/bmp` | 24-bit top-down BMP |
| `png` | `image/png` | PNG, RGB |
| `jpg` | `image/jpeg` | JPEG, RGB at the requested quality |

A derivative always converts the master to RGB first. It resizes with the
max-edge rule only when the requested size differs from the master's
larger edge.

## Image probe helper

`d.fs.read_image(path)` returns `{ width, height, format }` for an image
file, or `nil` for an absent path, a non-file, or an undecodable source.
A canonicalization failure on an existing path propagates. The result uses
the same per-VM cache slot as other object reads; see `config/stdlib.md`.

## The `/api/images/{file}` route

`GET /api/images/{file}` serves a derivative. `HEAD` returns the headers
for a derivative without a body. Other methods answer 405.

`{file}` is `<address>.<ext>`. The handler splits on the last dot:

- No dot fails 400 `Missing format extension`.
- An empty address, or one longer than 64 characters, fails 400 `Invalid
  address`.
- An extension other than `qoi`, `bmp`, `png`, `jpg`, or `jpeg` fails 400
  `Unsupported image format`.

Query parameters:

| Parameter | Type | Default | Rule |
| --- | --- | --- | --- |
| `size` | integer | master max edge | `1..=4096`. Out of range fails 400. |
| `filter` | string | `catmullrom` | A known filter name. Unknown fails 400. |
| `quality` | integer | `100` | Used only for `jpg`. Then `1..=100`; out of range fails 400. For other formats the value is ignored. |
| `cache` | boolean | `false` | `true` writes the derivative to disk. `false` renders in memory. |

A malformed `quality` above the integer range (not a `u8`), a malformed
`size`, `filter`, or `cache` value fails the request with 400 during
query parsing.

### Request flow

1. Validate the path and query.
2. Read the current `cache_root` and ensure the master exists.
3. Read the master's larger edge.
4. Compute the derivative file name. It is also the entity tag:
   `ETag: "<derivative filename>"`.
5. When `If-None-Match` equals that tag exactly, answer 304.
6. Serve or render the derivative.

### Ensuring the master

If the master file exists, the route uses it. Otherwise it takes a
single-writer claim on the master path so concurrent requests render the
master once. The claim owner marks success after it writes the master. A
request that does not hold the claim waits for the owner.

- A failed wait logs the image address and answers 500 `Image render task
  failed`.
- After a successful wait, a missing master answers 404.

The claim owner looks up the Image address in the current Entity index
and takes the first source whose file still exists:

- No lookup entry, no surviving source, or a missing master or source
  answers 404.
- The stored `edit`, when present, rebuilds the master at the entry's
  stored width and height with the stored fit and filter. An unknown fit
  or filter value answers 500 `Corrupt image edit`.
- Without `edit`, the source renders at the identity edit.

### Serving a derivative

- With `cache=true` and no file: the claim owner renders the derivative
  and writes it atomically, and marks success after the write. A waiter waits
  for the owner. A failed wait logs the image address and answers 500 `Image
  render task failed`. After a successful wait, a missing file answers 500
  `The image render did not write the derivative`.
- With `cache=false` and no file: a `GET` renders in memory and writes
  nothing; a `HEAD` answers headers only and renders nothing.
- With an existing file: a `GET` reads and returns it; a `HEAD` returns
  the headers without reading it.
- Every in-memory or persisted render holds one permit from the render
  budget. The budget equals `available_parallelism`, sized from
  `compiler.jobs` when configured.

Response headers on a served derivative:

```
Content-Type: <MIME type>
Cache-Control: public, max-age=31536000, immutable
ETag: "<derivative filename>"
Access-Control-Allow-Origin: *
```

Error responses generated by the handler use the JSON body `{"error":
"<message>"}`. A malformed query parameter fails with 400 before the handler
runs. A method other than `GET` or `HEAD` answers 405.

| Status | Condition |
| --- | --- |
| 200 | The derivative or its headers. |
| 304 | Matching `If-None-Match`. |
| 400 | Bad path, bad extension, bad parameter value. |
| 404 | No lookup entry, no surviving source, missing master. |
| 405 | Method other than `GET` or `HEAD`. |
| 500 | Cache unreadable or unwritable, source unreadable or undecodable, corrupt stored edit, render task failure, failed in-flight wait. |

## Boundaries

- `model/lock.md` owns the stored `images` entries in an Entity Lock.
- `library/compile.md` owns the hook call and the dependency record for
  sources outside the Entity root.
- `library/storage.md` owns atomic writes, `FileStamp`, and the probe
  cache layout.
- `wire/http.md` owns the read-route list that includes this route.
- `clients/web-app/ui.md` owns image URL construction in the web app.
- `config/stdlib.md` owns `d.fs.read_image` as a `d.fs` function.
