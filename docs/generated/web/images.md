# Image routes

| Method | Path | Effect |
| --- | --- | --- |
| `GET` | `/api/images/{file}` | serve one image at one size |
| `POST` | `/api/images/cache` | render derivatives in the background |

An Image address names the master pixels. The address covers the source bytes
and the resize, so one source with one resize always points at one master.

## `GET /api/images/{file}`

`{file}` is `<address>.<format>`. The address is the one in a Lock image entry.

| Query | Default | Meaning |
| --- | --- | --- |
| `size` | the master edge | The longest edge of the result. `1` to `4096`. |
| `filter` | `catmullrom` | The resampling filter. |
| `quality` | `100` | JPEG quality, `1` to `100`. Other formats ignore it. |

A filter name is one of `box`, `bilinear`, `catmullrom`, `gaussian`, `hamming`,
`lanczos` or `mitchell`. A format is one of `qoi`, `bmp`, `png`, `jpg` or
`jpeg`.

### Response headers

| Header | Value |
| --- | --- |
| `Content-Type` | `image/x-qoi`, `image/bmp`, `image/png` or `image/jpeg` |
| `Cache-Control` | `public, max-age=31536000, immutable` |
| `ETag` | the derivative file name, in quotes |
| `Access-Control-Allow-Origin` | `*` |

The `ETag` is the derivative file name, so it changes with the size, the filter
and, for JPEG, the quality. At the master size there is no resize, so the file
name carries no filter and a filter change keeps the same `ETag`. A request
whose `If-None-Match` matches answers `304` with no body.

### The master on an empty cache

The first request for an address renders the master at
`<cache_root>/images/<address>/master.qoi` from a source that still exists on
disk. Every owner of one address renders the same bytes, so any surviving owner
works.

A missing `edit` in the Lock means the master is an untouched copy. A present
`edit` carries the rendered size, so a rebuild renders straight to that size
and matches the compiled bytes.

### Status codes

| Code | When |
| --- | --- |
| `200` | The image was served. |
| `304` | `If-None-Match` matches the current `ETag`. |
| `400` | A parameter is out of range or unknown. |
| `404` | No owner renders this address, or every source is gone. |
| `500` | The cache directory cannot be read, or a render task failed. |

A `400` covers one of these:

- the file name has no extension,
- the address is empty or longer than 64 characters,
- the format is unknown,
- `size` is outside `1..=4096`,
- the filter is unknown,
- the JPEG quality is outside `1..=100`.

A bad parameter fails before any render work starts.

## `POST /api/images/cache`

Renders derivatives ahead of time, so a later `GET` finds the file on disk.

```json
{
  "addresses": ["Q2xvdWR5SW1hZ2U"],
  "format": "bmp",
  "size": 200,
  "filter": "lanczos",
  "quality": 90
}
```

| Field | Meaning |
| --- | --- |
| `names` | Optional. One Image namespace, or a list of them. |
| `addresses` | Optional. One address, or a list of them. |
| `format` | Required. One of the formats above. |
| `size` | Required. `1` to `4096`. |
| `filter` | Required. One of the filters above. |
| `quality` | Optional. JPEG quality, `1` to `100`. |

- At least one of `names` and `addresses` must be a non-empty string or list.
- The two selectors combine: an address must match every selector present.
- An empty list means "no selector", not "match nothing".

The route answers `202` at once. The batch runs in the background.

| Code | When |
| --- | --- |
| `202` | The batch was accepted. |
| `400` | Neither selector is present, or any parameter is invalid. |
| `403` | The `Host` or `Origin` guard refused the request. |
| `415` | The body arrived without a JSON content type. |
| `422` | A field of the body has the wrong type. |

### The batch

- The batch renders one derivative per matched address.
- A failing address does not stop the batch. The next request for that address
  renders it again.
- The concurrency is `compiler.jobs`, or the available parallelism when that is
  unset.
- A shutdown stops new addresses from starting. A render that already runs
  finishes and writes its file.

## Examples

```sh
# One image at 200 pixels.
curl -s -o cover.bmp "http://127.0.0.1:8000/api/images/Q2xvdWR5SW1hZ2U.bmp?size=200&filter=lanczos"

# The same request, but reuse the cache when the ETag matches.
curl -s -H 'If-None-Match: "s200_lanczos.bmp"' \
  "http://127.0.0.1:8000/api/images/Q2xvdWR5SW1hZ2U.bmp?size=200&filter=lanczos"

# Warm every `main` image at 512 pixels.
curl -s -X POST http://127.0.0.1:8000/api/images/cache \
  -H 'content-type: application/json' \
  -d '{"names": "main", "format": "png", "size": 512, "filter": "lanczos"}'
```
