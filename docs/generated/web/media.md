# Media routes

The Entity data read path is `POST /api/view`; see [view.md](view.md). These
media routes remain available beside it.

| Method | Path | Returns |
| --- | --- | --- |
| `GET` | `/api/media` | the Entity count of every Media type |
| `GET` | `/api/media/{media_type}` | the Entity ids of one Media type |
| `GET` | `/api/media/{media_type}/{id}` | one Entity's Lock |
| `POST` | `/api/media/{media_type}/update/{id}` | starts one forced Compile |

The `{id}` segment is a catch-all: it is the rest of the path, so an Entity id
can contain `/`.

## `GET /api/media`

```json
{ "types": { "album": 120, "book": 40 } }
```

One entry per declared Media type. A Media type with no indexed Entity has
count `0`.

## `GET /api/media/{media_type}`

| Query | Meaning |
| --- | --- |
| `q` | Optional. A search string. |

The response is a list, in Entity index order:

```json
[
  { "type": "album", "id": "Aphex Twin - SAW 85-92", "path": "/music/SAW 85-92" }
]
```

The `q` rules, in order:

1. An empty or absent `q` returns every id of the Media type.
2. A `q` that names a Filter returns that Filter's ids.
3. Any other `q` is a case-insensitive substring search over the Entity id and
   its tag text.

An unknown Media type returns `[]`. A search with no match also returns `[]`.

## `GET /api/media/{media_type}/{id}`

Returns the Lock envelope for one Entity: one key, the Media type, whose value
is the Entity.

| Query | Meaning |
| --- | --- |
| `depth` | Optional. Keep this many levels of child Nodes. |

- Without `depth`, the body is the stored Lock text. The Daemon parses nothing.
- `depth=0` drops the root's `nodes`.
- `depth=1` keeps the children and drops theirs.
- A larger `depth` keeps more levels.

| Code | When |
| --- | --- |
| `200` | The Entity is indexed. |
| `404` | The Entity is not in the Entity index. |
| `400` | `depth` is not a whole number. |
| `500` | The stored Lock text does not parse, which means the Lock on disk is damaged. |

A depth change never writes a Lock. The Daemon truncates a copy.

## `POST /api/media/{media_type}/update/{id}`

Starts one forced Compile for this Entity. The route answers at once and the
pass runs in the background.

```json
{ "status": "ok" }
```

| Code | When |
| --- | --- |
| `200` | The Entity is indexed and the pass started. |
| `404` | The Entity is not in the Entity index. |
| `403` | The `Host` or `Origin` guard refused the request. |

The route forces this one Entity. A sibling Media type in the same directory is
not recompiled.

## Examples

```sh
# Count every type.
curl -s http://127.0.0.1:8000/api/media

# Search albums by title.
curl -s "http://127.0.0.1:8000/api/media/album?q=aphex"

# One Entity, with the track Nodes only.
curl -s "http://127.0.0.1:8000/api/media/album/SAW%2085-92?depth=1"

# Recompile one Entity.
curl -s -X POST http://127.0.0.1:8000/api/media/album/update/SAW%2085-92
```
