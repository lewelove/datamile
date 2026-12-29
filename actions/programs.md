# Shipped action programs

Owns: the shipped action program set, each program's CLI, behavior, and on-disk formats, the shared libactions crate, and the build layout.
Code homes: actions/rust, actions/python, actions/rust/libactions

The repository ships eight action programs and one shared library. A
configuration reaches a program through `d.system` or a shell, not
through a Rust API. Each program is its own process with its own CLI.

## Build layout

- Rust action programs are workspace members. `cargo build --release`
  places each binary at `target/release/<name>`.
- Python action programs are wrapped as Nix-built scripts in the dev and
  deploy environment, and `devenv.nix` symlinks `actions/lyrics`,
  `actions/rename`, and `actions/search_cover` to those wrappers.
- Python action programs share one helper module
  `actions/python/action_support.py` for Lock field readers and filename
  sanitizing with the same replacement rule as the `fs` row below. Each
  Nix-built wrapper puts this module on the Python import path.
- `actions/rust/libactions` is a workspace library that the Rust programs
  depend on. It depends on `datamile-lock`, never on the engine or server.
- Rust programs use `expand_path` from `datamile-fs` for `~` expansion. The
  path contract is in `library/storage.md`.
- No action program links a Datamile server crate. Any HTTP call goes to an
  external service, not to the locally running daemon.

## Updating one album after a program changes files

`lyrics` and `rename` write files under the album directory and make no
server call. The daemon watcher sees the changed files, selects the album
root, and runs one incremental update pass. When the daemon is stopped, the
next daemon startup pass finds the same dirty album. A program needs no
server address.

## Programs

| Name | Language | Purpose |
| --- | --- | --- |
| `lyrics` | Python | Fetch album lyrics from Genius into `Lyrics/*.txt`. |
| `rename` | Python | Rename track files from lock metadata. |
| `search_cover` | Python | Open a cover search page in the browser. |
| `calculate_cover_metrics` | Rust | Measure the cover and write `Info/cover_metrics.json`. |
| `collect` | Rust | Scrape album metadata from Discogs or MusicBrainz into TOML manifests. |
| `embed` | Rust | Write tags and embedded covers into audio files. |
| `musicbrainz_fetch` | Rust | Fetch raw MusicBrainz JSON. |
| `theme` | Rust | Derive a colour palette and write `theme.toml`. |

### `lyrics`

```
lyrics --path <album dir> [--token <t>] [--playing-file <file>]
```

- Reads `<path>/album.lock.json`. Requires `album.tags.albumartist` and
  `album.nodes.track`. `album.info.total_discs` selects disc prefixes. An
  absent `total_discs` means one disc. A present value uses the
  `Info.number` rule in `model/lock.md`; a value outside it fails naming
  `album.info.total_discs`.
- A token comes from `--token`, `GENIUS_ACCESS_TOKEN`, or
  `GENIUS_API_KEY`.
- Filenames are `NN - title.txt`, or `D.NN - title.txt` when the album has
  more than one disc. The title uses the `fs` filename replacement rule. An
  existing file is skipped.
- Searches Genius with the track title and album artist. Cleans section
  headers and trailing numbers. Writes UTF-8 text.
- With `--playing-file`, the matching track is fetched first.

### `rename`

```
rename --path <album dir> [-y|--auto]
```

- Reads `<path>/album.lock.json` and builds new names from each track's
  `info.tracknumber`, `info.discnumber`, `tags.title`, and `location.path`.
  An absent `tracknumber` is 0, an absent `discnumber` is 1, and an absent
  `title` is empty. A present number uses the `Info.number` rule in
  `model/lock.md`; a value outside it fails naming the track info field. A
  present `title` is a scalar string; a list fails naming `tags.title`.
- The new name applies the `fs` filename replacement rule to `tags.title`.
- Track and disc numbers are zero-padded to the album maximum. A disc
  prefix appears when `album.info.total_discs >= 2`. An absent `total_discs`
  means one disc.
- Before any move it refuses existing destinations, symlink destinations,
  duplicate destinations, and temp-name collisions. The temp name is
  `<old name>.tmp_rename_<index>`.
- Prints the plan and asks for confirmation on `/dev/tty` unless `-y`.
- Applies a two-phase rename: every file to its temp name, then every
  temp name to the final name. A failed move restores completed steps.
- On success, the watcher picks up the changed paths. Nothing to rename or
  a declined confirmation ends successfully.

### `search_cover`

```
search_cover [--artist <a>] [--album <b>] [--path <album dir>]
```

- With `--path` and a missing artist or album, reads `albumartist` or
  `artist`, and `album` from the Lock tags.
- Fails when both artist and album are empty.
- Opens `https://covers.musichoarders.xyz/...` with the artist and album
  URL-encoded, using `open` on macOS and `xdg-open` elsewhere. The process
  is detached.

### `calculate_cover_metrics`

```
calculate_cover_metrics --path <album dir> [--cover <file>] [--output <file>] [-f|--force]
```

- The cover is `--cover`, else the album image from `libactions` cover
  resolution. The output defaults to `<album>/Info/cover_metrics.json`.
- Without `--force`, an existing valid document whose recorded
  `cover.path` still matches the file's mtime seconds and byte size
  returns success without recomputing.
- Writes pretty JSON with `cover.{path, mtime, byte_size, hash}`, `chroma`,
  and `entropy`:
  - `hash` is `blake3-<standard base64>` of the cover bytes.
  - `chroma` combines mean and spread of the RG and YB differences.
  - `entropy` is the byte length of the grayscale image encoded as PNG.
- `cover.path` is relative to the `Info` directory when possible.

### `collect`

```
collect --url <page url> --root <dir> [--format-album <template>]
```

- Routes MusicBrainz URLs to MusicBrainz and Discogs URLs to Discogs; any
  other URL fails. Discogs uses `DISCOGS_TOKEN` when set and reads a
  master when the release names one.
- MusicBrainz requests use the shared `musicbrainz` module with retry
  budget 0. `collect` chooses a release with tracks and status `Official`
  first.
- Requires a non-empty album artist and album. `--root` expands `~`.
- Creates `<root>/<sanitized name>` where name comes from
  `--format-album`, default `{albumartist} - {album}`.
- Writes missing-only files:
  - `album.toml` with album fields and `[[tracks]]`; `discnumber` appears
    only when `total_discs > 1`;
  - `history.toml` adding `date_added_datamile` as a millisecond UTC
    timestamp;
  - `virtual.toml` with `virtual = true`.

### `embed`

```
embed [--track <file> ...] [-c|--cover <file>] [--delete-other-tags]
      [--delete-other-covers] [-y|--yes]
```

- `--track <file>` starts a task; following tag options attach to the
  newest task. At least one track is required.
- Tag flags map to tag items; aliases canonicalize (`UnsyncLyrics` to
  `Lyrics`, `IntegerBpm` to `Bpm`, `Label` to `Publisher`, `Year` to
  `RecordingDate`).
- Cover candidates use the `xxh64` hash of the cover bytes, seeded 0,
  big-endian, URL-safe base64 without padding. A cover updates when a
  track's cover hash differs or a front cover is missing.
- Prints a per-track diff with canonical text tags joined by `; `; binary
  tags are skipped. Shared diffs print once. The header is
  `albumartist/artist - album`, else `album`, else the parent directory
  name.
- Without `-y`, asks on `/dev/tty`. Writes tags, replaces or deletes cover
  pictures, keeps `EncoderSoftware` and `EncodedBy` under delete mode, and
  saves with default write options. Prints `✔ Done.` after writing.

### `musicbrainz_fetch`

```
musicbrainz_fetch (--url <u> | --release-id <uuid> | --release-group-id <uuid>)
                  [-t|--target release|release-group|all-releases]
                  [-o|--output <file>] [-f|--force] [--retry <count>]
```

- A release id allows target `release`; a release-group id allows
  `release-group` or `all-releases`. A UUID is 36 characters with hyphens at
  the fixed positions.
- An existing `-o` file without `--force` returns success without
  fetching.
- Fetches release, release-group, or paginated releases through the shared
  `musicbrainz` module.
- `--retry` sets the retry budget for a network error, 5xx, or 429. An
  absent flag is 0.
- Writes pretty JSON with a trailing newline to stdout, or atomically to
  `-o`.

### `theme`

```
theme [--cover <file>] [--path <album dir>] [--output <file>]
      [--algo kmeans|kmeansn|kmeansnv|kmeansnh|kmeansnd|msc]
      [--sort gradient|L|C|H|LC] [--args <k=v,...>]
      [--threshold <f>] [--open-with <program>] [-f|--force]
```

- The cover is `--cover`, else the album image from `libactions` cover
  resolution. At least one of `--cover` or `--path` is required.
- The output is `--output`, else `<path>/theme.toml`, else `theme.toml`
  beside the cover. An existing output without `--force` returns success.
- `--args` carries comma-separated `key=value` options. `dim` resizes the
  image to a `dim × dim` square with nearest-neighbour sampling; the
  default is 512, and `0` keeps the original size.
- Algorithms: the default is `kmeansnv`; `kmeans`, `kmeansn`, `kmeansnh`,
  and `kmeansnd` select the other k-means variants; `msc` selects
  mean-shift in Oklab.
- Writes `<album>.colors` with `background = ["#RRGGBB", ...]`, prints
  `Created theme.toml at: <absolute path>`, and with `--open-with` runs
  `sh -c "<program> \"<path>\""` detached with null stdio.

## Shared library `libactions`

Modules:

| Module | Contract |
| --- | --- |
| `lock` | Resolves the album cover. An Image entry in `<dir>/<media_type>.lock.json` under `images.main[0].source.file.path` wins; the path is absolute. Without an Image entry, candidate names are tried in order: `cover.png`, `cover.jpg`, `cover.jpeg`, `folder.png`, `folder.jpg`, `folder.jpeg`, `front.jpg`, `front.png`. |
| `fs` | `sanitize_filename` replaces `/ < > : " \ | ? *` with `_`; TOML string escaping; TOML array formatting; content write with parent creation. |
| `discogs` | Parses master and release URLs, builds the API client with optional `DISCOGS_TOKEN`, fetches master, release, and cover bytes, formats artist credits without the discogs ` (N)` suffix, and parses Discogs positions `D-T`, numeric, or counter. |
| `musicbrainz` | Parses release and release-group URLs, builds the API client, and fetches a release, a release-group, or all releases in a release-group as JSON. Paginated releases use 100 per page with a 1050 ms pause between page calls. A retry budget of 0 makes one request with no retry. A larger budget retries a network error, 5xx, or 429 up to that count with a 1500 ms delay. |
| `color` | Oklab distance and hue distance; assigns pixels to nearest candidate centres and computes palette ratios quantized to 1/65535 with threshold filtering; sorts a palette by `L`, `C`, `H`, `LC`, or `gradient` order. |

## Program conventions

- Errors go to stderr or stdout as noted and return a non-zero exit.
- A program never reads stdin for input or confirmation. Prompts use
  `/dev/tty`.
- A program that writes files writes them in the current directory
  layout; no program writes a Lock.

## Boundaries

- `model/lock.md` owns the Lock file and the image entries the programs
  read.
- `model/locator.md` owns locator syntax.
- `library/images.md` owns the Image address and master pipeline; programs
  read the stored Lock image path, not the master.
- `wire/system.md` owns the watcher and the update pass that picks up
  changed files.
- `config/actions.md` owns configuration Actions; a program started through
  `d.system` uses that connection.
- `config/stdlib.md` owns `d.system`, which launches a program.
