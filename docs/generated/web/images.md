# Image routes

| Method | Path | Effect |
| --- | --- | --- |
| `GET` | `/api/images/{file}` | serve one derivative, and save it on disk when the request asks for that |
| `HEAD` | `/api/images/{file}` | warm a derivative on disk, or probe it, with no image bytes |

An Image address names the master pixels. The address covers the source bytes
and the resize, so one source with one resize always points at one master.

A derivative is one rendered copy of a master for one request size, filter, and
format. The daemon keeps it in memory, or on disk when the request asks for it.

## `GET` and `HEAD` `/api/images/{file}`

`{file}` is `<address>.<format>`. The address is the one in a Lock image entry.

| Query | Default | Meaning |
| --- | --- | --- |
| `size` | the master edge | The longest edge of the result. `1` to `4096`. |
| `filter` | `catmullrom` | The resampling filter. |
| `quality` | `100` | JPEG quality, `1` to `100`. A present value must be in range for every format; other formats ignore it. |
| `cache` | `false` | `true` saves a rendered derivative on disk. |

A filter name is one of `box`, `bilinear`, `catmullrom`, `gaussian`, `hamming`,
`lanczos`, or `mitchell`. A format is one of `qoi`, `bmp`, `png`, `jpg`, or
`jpeg`. A `cache` value that is not `true` or `false` answers `400`. A
`quality` value outside `1..=100` answers `400` for every format.

### What each method does

The daemon first makes sure that the master exists, then it builds the file name
of the derivative.

| Method | `cache` | Derivative on disk | Effect |
| --- | --- | --- | --- |
| `GET` | any | present | Read the file and send it. |
| `GET` | `false` | missing | Render in memory and send it. Write no file. |
| `GET` | `true` | missing | Render, write the file, send the bytes. |
| `HEAD` | any | present | Send the headers only. Do not read the file. |
| `HEAD` | `false` | missing | Send the headers only. Do not render. |
| `HEAD` | `true` | missing | Render, write the file, send the headers only. |

A `cache=true` request renders one file at a time. Two such requests for the
same derivative share one render: the first one writes the file, and the other
ones wait for that write and then read the file. Two `cache=false` requests for
the same derivative each render in memory, because neither one writes a file.

The daemon runs at most `compiler.jobs` renders at the same time, or the
available parallelism when that value is not set. The daemon reads this value
when it starts, so a later change to `compiler.jobs` does not change the render
budget. A value of `0` fails the configuration load.

A client sends `HEAD ?cache=true` to warm a derivative on disk without a
transfer. A client sends `HEAD` without `cache` to make sure that an address
exists and to read its `ETag`.

### Response headers

| Header | Value |
| --- | --- |
| `Content-Type` | `image/x-qoi`, `image/bmp`, `image/png`, or `image/jpeg` |
| `Cache-Control` | `public, max-age=31536000, immutable` |
| `ETag` | the derivative file name, in quotes |
| `Access-Control-Allow-Origin` | `*` |

The `ETag` is the derivative file name, so it changes with the size, the filter
and, for JPEG, the quality. At the master size there is no resize, so the file
name carries no filter and a filter change keeps the same `ETag`. A request
whose `If-None-Match` matches answers `304` with no body.

### The derivative file on disk

A `cache=true` request writes the file at
`<cache_root>/images/<address>/<derivative file name>`. The name is
`s{size}[_{filter}][_q{quality}].{format}`. The write is atomic, so a reader
never sees half a file.

A `cache=false` request never writes a file. It still reads a file that an
earlier `cache=true` request wrote, so a viewport size that no other client
asks for again leaves nothing behind.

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
| `200` | The derivative was served, or its headers were served. |
| `304` | `If-None-Match` matches the current `ETag`. |
| `400` | A parameter is out of range or unknown. |
| `404` | No owner renders this address, or every source is gone. |
| `405` | The method is not `GET` or `HEAD`. |
| `500` | The cache directory cannot be read or written, or a render task failed. |

A `400` covers one of these:

- the file name has no extension,
- the address is empty or longer than 64 characters,
- the format is unknown,
- `size` is outside `1..=4096`,
- the filter is unknown,
- the JPEG quality is outside `1..=100`,
- `cache` is not `true` or `false`.

A bad parameter fails before any render work starts.

## Examples

```sh
# One image at 200 pixels. The daemon keeps the result in memory only.
curl -s -o cover.bmp "http://127.0.0.1:8000/api/images/Q2xvdWR5SW1hZ2U.bmp?size=200&filter=lanczos"

# The same request, but reuse the answer when the ETag matches.
curl -s -H 'If-None-Match: "s200_lanczos.bmp"' \
  "http://127.0.0.1:8000/api/images/Q2xvdWR5SW1hZ2U.bmp?size=200&filter=lanczos"

# One image at 200 pixels, and save it on disk for the next request.
curl -s -o cover.bmp "http://127.0.0.1:8000/api/images/Q2xvdWR5SW1hZ2U.bmp?size=200&filter=lanczos&cache=true"

# Warm the same derivative on disk without a transfer.
curl -sI "http://127.0.0.1:8000/api/images/Q2xvdWR5SW1hZ2U.bmp?size=200&filter=lanczos&cache=true"
```
