# Design

This folder holds the target model of the whole codebase. Documents are
grouped by area, for example `web-app/view.md`. Each document owns one part
and describes the target state. The model covers the crates, `interfaces/`,
and `actions/`.

## Documents

| Document | Owns |
| --- | --- |
| `locator.md` | Locator and Steps syntax, empty paths, and lock-rooted locator split. |
| `locations.md` | Absolute Location paths, owner uniqueness, and derived owner lookup. |
| `logic-model.md` | Filter, Order, and Facet primitives, predicate and sequence grammar, facet value order, and snapshot sections. |
| `logic-runtime.md` | Bytecode chunks, worker pool, measured gate, `d.get` path memo, and configuration swap. |
| `update.md` | Update pass scope, changed-only Logic evaluation, facet value hook pass, and atomic publish. |
| `view.md` | View request and response contract shared by HTTP and the live socket. |
| `presets.md` | Preset identity, fields, action Presets, references, View composition from Preset values, and wire emission. |
| `actions.md` | Action declaration, targets, context, resolution, `/api/x`, and the CLI caller. |
| `playback.md` | `d.mpd`, `music_directory`, session state, elapsed time, state pipeline, and playback Actions. |
| `http.md` | HTTP read routes and the `/api/init` snapshot shared with the socket `INIT` frame. |
| `ws.md` | The single `/ws` socket: connection lifecycle, update frames, view subscriptions, errors, and ordering. |
| `web-app/view.md` | Web client data sources, the open View set, request updates, offline behavior, summary map, and prewarmer order. |

## Coverage gaps

These areas are not modeled in this folder yet:

- Lock schema, Compile, and Discovery.
- Images, image masters, and image routes.
- Configuration DSL and its Lua helper surface.
- General CLI. The Action caller is in `actions.md`.
- HTTP security, system control routes, and UI state persistence and sync.
- Search and pagination.
- Interface declarations beyond Presets.
- Literal target lists and playlist compositions.
- MPD playlists, outputs, stickers, range delete, and database update.
- Persistent worker VMs across passes and a content-addressed Logic result cache.
- Per-target Action runs and batched streaming.
- Lua calls into Actions.
- Portable Locks with relative roots.
