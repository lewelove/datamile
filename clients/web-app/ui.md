# Web app screens, modules, and UI state

Owns: the web app module layout, screens, keyboard shortcuts, saved UI state shape and its browser storage key, image URL construction, grid and drawer geometry, and the theme rules.
Code homes: interfaces/web-app

The web app is a Svelte 5 single-page application. It draws two screens,
a Canvas album grid and a Canvas queue view, over the View data layer
defined in `clients/web-app/view.md`.

## Module layout

```
interfaces/web-app/src/
  main.ts              entry: loads app.css, mounts App.svelte
  App.svelte           stacked screens, keyboard handler, initApp call
  app.css              the theme and layout stylesheet
  api.ts               HTTP helpers and URL builders
  config.svelte.ts     reactive copy of bundled config.json
  colors.svelte.ts     canvas colour state read from CSS variables
  types.ts             wire and UI types
  library/             state and logic, no markup
  modules/             screen and component files
```

The state modules under `src/library/`:

| Module | State it owns |
| --- | --- |
| `sync.svelte.ts` | The one `/ws` socket, `isReady`, reconnect timer, DOM events `open`, `close`, `message`. |
| `view.svelte.ts` | Four View documents, last-sent request strings, the summary map, grid rows and buckets, selected Preset state, sidebar width, shader toggle, focus target, and all user operations. |
| `collection.svelte.ts` | Snapshot sections: `revision`, `media`, `filters`, `orders`, `facets`, `actions`, `presets`; Action labels and descriptions. |
| `presets.ts` | Pure Preset and View helpers: `viewRequest`, `focusViewRequest`, `queueViewRequest`, `coversViewRequest`, `normalizePresetState`, `bucketTree`, `rowsForBucket`, `cardsFromView`, `menuItems`. |
| `persistence.svelte.ts` | Applies saved UI state from browser storage on start and saves it on change. |
| `prewarmer.svelte.ts` | Cover warming order, texture pinning, pruning. |
| `nowPlaying.ts`, `nowPlaying.svelte.ts` | Maps queue and current items to Entities by owners; derives the now-playing palette. |
| `actions.ts`, `tracks.ts`, `init.ts` | Album target builder, track list reader, and the app start call. |

Modules under `modules/`: `player.svelte.ts` (the `mpd` session object from
the last session frame and the local elapsed tick), `HomeView/` (grid,
sidebar, drawer), `QueueView/` (shader background, track panel, queue panel,
player controls), `NavigationBar.svelte`, and `ClearCover.svelte`.

## Screens

There is no URL router. Two screens stack in one window and one tab is
active:

- **Home** (`home`, default): the album grid, the right sidebar with
  filter, order, and split menus plus the bucket tree, and the drawer
  overlay.
- **Queue** (`queue`): the shader background, track panel, cover, queue
  panel, and playback controls.

Playback controls call the Actions listed in `clients/web-app/view.md` when
declared. Play album and queue album send one whole album target. Play disc and
queue disc send one whole album target plus the disc number in `options[0]`.
Double-clicking a drawer track row sends one clicked track target to
`play_track`. The config Actions decide the queue contents and start position.
Each undeclared Action hides its own control. The player controls call
`toggle_pause`, `next`, and `previous`. Clicking a queue row calls `jump` with
the item id in `options[0]`. Track rows take no keyboard focus.

The grid is a Canvas-drawn virtual grid with wheel scrolling, hover, and
click hit testing. Layout comes from `config.json`:

- Columns are `max(1, floor((width - 40 + gapX) / (cardSize + gapX)))`.
- Row height is `gapY + cardSize + textHeight`.
- Cover size and filter come from `album_grid.album_card.cover`. Current
  values: size 220, filter `catmullrom`; defaults 200 and `lanczos`.

The drawer's left column is `0.36 × window width`; its cover size is that
width minus 64. The sidebar width is a draggable value clamped to 140..400
pixels, default 280.

## Keyboard shortcuts

Window-level shortcuts are skipped when focus is in an input.

| Key | Effect |
| --- | --- |
| Ctrl/Cmd+`,` | Action `open_config_in_terminal`. |
| Ctrl/Cmd+`T` | Action `open_terminal`. |
| Ctrl/Cmd+`L` | Action `open_lock`. |
| Ctrl/Cmd+`D` | Action `open_folder`. |
| Space | Action `toggle_pause`. |
| Escape | Close the drawer. |
| `1`, `h` | Go to Home. |
| `2`, `q` | Go to Queue. |
| `j`, `k`, Down, Up | Scroll the grid. |

An Action shortcut runs only when the Action is declared. Album-targeted
shortcuts use the focused album, or the now-playing album when the drawer
is closed. On an already-active Home tab, `1` and `h` refresh the grid and
save the UI state.

## Saved UI state

The app owns the saved UI state in browser storage. It reads the
`localStorage` key `datamile.ui` once at start, before it connects to the
daemon. It writes the whole JSON object to that key after every user change
to a field below:

```json
{
  "activeTab": "home",
  "homeSubView": "libraries",
  "activeCabinet": ["cabinet", "name"],
  "activeLibrary": ["library", "name"],
  "activePreset": ["role", "name"],
  "presetStates": {
    "role/name": {
      "filter": "key",
      "order": "key",
      "reverse": false,
      "group": "key",
      "bucket": { "group": "key", "value": "bucketValue" }
    }
  },
  "isShaderEnabled": true,
  "sidebarWidth": 280
}
```

| Key | Default | Meaning |
| --- | --- | --- |
| `activeTab` | `home` | Active screen. |
| `homeSubView` | `libraries` | `cabinets` or `libraries` sidebar mode. |
| `activeCabinet`, `activeLibrary` | absent | Active `[role, name]` Preset references. |
| `activePreset` | absent | Active screen Preset `[role, name]`. |
| `presetStates` | `{}` | Per-Preset selected filter, order, reverse, group option, and applied bucket. `group` names the selected group option Preset; `bucket` holds that option's key and the chosen bucket value. |
| `isShaderEnabled` | `true` | Queue shader toggle. |
| `sidebarWidth` | `280` | Sidebar width in pixels. |

Fields that are absent take the default. After `INIT` or `CONFIG_UPDATE`, a
Preset reference that no longer resolves is replaced by the first available
Preset in that role, and a key whose Media type is gone clears that field.

Browser storage rules:

- An absent key, unparsable JSON, or a value that is not an object loads as
  no saved state. Every field takes its default and the app shows no error.
- A failed write leaves the in-memory state active and the app shows no error.
- Browser storage belongs to one origin. Two host names or ports for one
  daemon have separate saved state.

## Image URLs

The app builds one image URL:

```
/api/images/<address>.bmp[?size=<n>][&filter=<name>][&cache=true]
```

- An empty address gives an empty URL.
- `size` and `filter` are present only when set.
- `cache=true` is present only for a disk-cached request; the prewarmer
  and grid thumbnails use it. Other callers use memory-only requests.

Grid thumbnails use the cover size and filter from `config.json` and
`cache=true`. The drawer cover uses a size derived from the window width
and `catmullrom` in memory. The queue cover uses no parameters.

## Theme and styling

`app.css` holds the single theme. It defines `:root` custom properties in
`oklch`:

- Backgrounds: `--bg-main`, `--bg-queue`, `--bg-panel`, `--bg-menu`,
  `--bg-album-grid`, and modal surfaces.
- Text: `--text-main`, `--text-muted`, `--text-subtle`.
- Surfaces, items, buttons, and borders: `--border-muted`,
  `--bg-surface-hover`, `--bg-surface-active`, `--bg-item-*`,
  `--bg-button-*`.
- Canvas colours mirrored in `colors.svelte.ts`: `--canvas-bg`,
  `--canvas-text-title`, `--canvas-text-artist`,
  `--canvas-shadow-outer`, `--canvas-shadow-inner`.
- Shadows and fonts: `--album-cover-shadow*`, `--modal-shadow`,
  `--panel-shadow`, `--button-shadow`, `--panel-text-shadow`,
  `--font-stack`, `--font-mono`.

There is one dark theme. The queue screen derives its text and surface
colours from the playing album's `objects.colors.foreground` with
`color-mix` while the shader is active. Fonts come from the bundled
`public/fonts` files plus remote Google Fonts imports.

The shader runs only when `isShaderEnabled` is true, the player state is
not `stopped`, and the now-playing palette is non-empty. The palette comes
from the album `objects.colors`; at most 12 colours reach the shader.

## Boundaries

- `clients/web-app/view.md` owns the View data layer, the four open Views,
  snapshot handling, the summary map, the prewarmer order, and the offline
  behavior.
- `library/images.md` owns the `/api/images/{file}` contract that the URL
  builder targets.
- `playback/playback.md` owns the session object; `playback/mpd.md` owns the
  raw sample it derives from.
- `config/presets.md` owns the Preset data model; `clients/web-app/view.md`
  owns the web app Preset roles and View composition.
- `clients/web-app/view.md` owns the playback Action names, target payloads,
  and option values; this document owns which buttons call them.
- `clients/interfaces.md` owns the interface launch contract.
- Generated user docs under `docs/generated/` describe this app for
  readers; they are not the design target.
