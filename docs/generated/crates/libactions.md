# `libactions`

Shared helpers for the action binaries under `actions/`. The crate depends on
`datamile-lock` and on no engine or server crate, so an action never starts a
daemon or a Lua VM.

The crate has five public modules: `color`, `discogs`, `fs`, `lock`, and `paths`.
An action binary calls the helpers it needs and keeps its own `main`.

## `color`

Palette work in Oklab and Oklch. A caller passes decoded pixels and gets the
share of each candidate colour.

```rust
pub fn oklab_distance(c1: &Oklab, c2: &Oklab) -> f32;
pub fn hue_distance(h1: f32, h2: f32) -> f32;
```

- `oklab_distance` is the Euclidean distance between two Oklab colours.
- `hue_distance` is the shorter way around the colour circle, so the result is
  never more than `180`.

```rust
pub fn calculate_palette_ratios(
    img_to_process: &DynamicImage,
    candidate_colors: Vec<Srgb>,
    threshold_val: f32,
) -> Vec<(Srgb, f32)>;
```

Assigns every pixel to its nearest candidate colour in Oklab, then returns the
share of each colour.

- A pixel goes to the nearest centre. A tie keeps the earlier candidate.
- A share is quantized to 1/65535 steps, so the result is stable between runs.
- A colour with a zero share is dropped.
- A colour whose share is below `threshold_val` is dropped.
- The kept shares are scaled to sum to `1.0`.

An empty image returns an empty palette. Pass at least one candidate colour:
the function reads the first centre, so an empty list panics.

```rust
pub fn sort_palette(palette: &mut Vec<(Srgb, f32)>, sort_type: &str);
pub fn sort_palette_gradient(palette: &mut Vec<(Srgb, f32)>);
```

`sort_palette` reorders the palette by one named rule:

| `sort_type` | Order |
| --- | --- |
| `"L"` | lightness, high to low |
| `"C"` | chroma, high to low |
| `"H"` | hue, low to high |
| `"LC"` | lightness times chroma, high to low |
| `"gradient"` | see `sort_palette_gradient` |
| any other value | share, high to low |

`sort_palette_gradient` walks the palette as a path. It starts at the lightest
colour, repeatedly takes the nearest colour in Oklab, and ends at the darkest
colour. An empty palette stays empty.

## `discogs`

Discogs lookups and cover downloads. The token comes from `DISCOGS_TOKEN`.
Without a token the client still works, at the lower rate limit.

```rust
pub enum TargetUrl {
    DiscogsMaster(u64),
    DiscogsRelease(u64),
}

pub fn parse_discogs_url(opts: &str) -> Option<TargetUrl>;
```

Reads a Discogs URL and returns its kind and id. The text is trimmed first. The
id ends at the first `/`, `?`, or `-`. Anything that is not a master or release
URL returns `None`.

```rust
pub fn build_client() -> anyhow::Result<DiscogsClient>;

pub async fn fetch_discogs_master(id: u64) -> anyhow::Result<Master>;
pub async fn fetch_discogs_release(id: u64) -> anyhow::Result<Release>;
```

`build_client` uses the default user agent and adds the token when one is set.
The two fetches build a client, request one document, and return its data.

```rust
pub async fn download_discogs_cover(url: &str, dest: &Path) -> anyhow::Result<()>;
```

Downloads one image and writes it to `dest`. It sends the token as a Discogs
authorization header when one is set. A non-success status is an error that
names the status.

```rust
pub fn format_artist_credits(artists: &[ArtistCredit]) -> String;
pub fn parse_discogs_position(
    pos: &str,
    disc_counter: &mut u32,
    track_counter: &mut u32,
) -> (u32, u32);
```

- `format_artist_credits` joins the credits. Each name loses a Discogs duplicate
  suffix such as ` (2)`. The credit's own join text is used, or `", "` when it
  has none. A trailing `", "` is trimmed.
- `parse_discogs_position` reads a track position and updates the two counters.
  `"2-3"` sets disc 2 and track 3. `"5"` sets track 5 and keeps the disc. Any
  other text increments the track counter and keeps the disc.

## `fs`

```rust
pub fn sanitize_filename(name: &str) -> String;
pub fn escape_toml_string(s: &str) -> String;
pub fn toml_array(arr: &[String]) -> String;
pub fn write_file_content(path: &Path, content: &str) -> anyhow::Result<()>;
```

- `sanitize_filename` replaces each of `/ < > : " \ | ? *` with `_`.
- `escape_toml_string` escapes a backslash and a double quote.
- `toml_array` renders a list as `["a", "b"]`, with each item escaped.
- `write_file_content` creates the parent directory when it is missing, then
  writes the text. It does not write atomically: an action writes a file the
  user asked for, not a compiled artifact.

## `paths`

```rust
pub fn expand_path(path_str: &str) -> PathBuf;
```

Expands a leading `~` to the home directory. The rule matches
`datamile_fs::expand_path`, and the crate keeps its own copy so an action binary
does not depend on `datamile-fs`.

## `lock`

```rust
pub fn resolve_image(dir: &Path, media_type: &str) -> Option<PathBuf>;
pub fn resolve_album_image(album_dir: &Path) -> Option<PathBuf>;
```

`resolve_image` reads `<dir>/<media_type>.lock.json` and returns the first
`main` image source. It is the one place that knows where a lock keeps artwork,
so a lock schema change touches only this function.

- The stored source path is a canonical absolute path. A relative stored path
  returns `None`.
- The result is returned only when the file exists.

`resolve_album_image` tries the lock first, then a list of well-known file names
in the album directory: `cover.png`, `cover.jpg`, `cover.jpeg`, `folder.png`,
`folder.jpg`, `folder.jpeg`, `front.jpg`, `front.png`.

Both calls return `None` when nothing exists. They never fail, because a cover
is optional.
