# Presets

A Preset is a named, labeled record in the interface layer. It carries ready-made View request values and references to other Presets. It owns labels, menus, and composition for interfaces that want configured options. The engine never evaluates a Preset, and a Preset is never used as a predicate or sequence leaf.

Presets are optional for interfaces. An interface may ignore Presets entirely, read the `logic` wire, build its own menus, and send View requests directly. An interface that uses Presets reads them from `INIT` and `LOGIC_UPDATE`.

## Identity

A Preset identity is a two-element pair `[role, name]`.

- `role` and `name` are non-empty strings matching `[a-z0-9_]+`, and each contains at least one non-digit.
- Identity is compared by content. A duplicate `(role, name)` fails the configuration load.
- `role` is free-form data. The engine never interprets it. A client uses the role to decide what a Preset means: a screen, a filter option, an order option, a group option, or a container.

The wire stores Presets in a nested object keyed by role then name. A reference is always the two-element pair `[role, name]`.

## Declaration

```lua
datamile.preset({ role, name }, {
  label = "All Albums",                       -- optional
  predicate = { media = "album" },           -- optional, default true
  sequence = { order = "default" },          -- optional, default { reverse = false }
  split = { { facet = "artist_tree" } },     -- optional
  presets = {                                  -- optional
    { "filter", "main_library" },
    { "order", "default" },
    { "group", "artist_tree" },
  },
})
```

The definition accepts only these fields: `label`, `predicate`, `sequence`, `split`, `presets`. Any unknown field, including `media`, fails the configuration load.

| Field | Default | Meaning |
| --- | --- | --- |
| `label` | absent | Non-empty display text owned by this Preset |
| `predicate` | `true` | A ready-made View `predicate` value |
| `sequence` | `{ "reverse": false }` | A ready-made View `sequence` value |
| `split` | absent | A ready-made View `split` list |
| `presets` | empty | Ordered references to other Presets |

`predicate`, `sequence`, and `split` use the exact shapes from `api-view.md` and the predicate and sequence grammar from `logic-model.md`.

- `predicate` is validated as a `PredicateExpr` against the declared primitives.
- `sequence` is validated as a `Sequence` against the declared Orders.
- `split` is a non-empty list of facet leaves `{ "facet": "name" }`, each naming a declared Facet, with no duplicate facet name. Unknown keys and malformed leaves fail.
- `label`, when present, must be a non-empty string.
- The definition carries no Media type field. One universe applies.

## References

A `presets` entry is `[role, name]`.

- Every reference must name an existing Preset.
- A reference cannot repeat in one list.
- The Preset reference graph must be acyclic. A direct or indirect cycle fails the configuration load.
- References are not inlined on the wire. Several Presets may reference the same Preset.
- Reference list order is preserved. A client uses the order of all references when building ordered choices.

Validation runs in `datamile-logic` at configuration evaluation time. Errors name the Preset and field. The engine validates data and references and never evaluates a Preset's predicate or sequence, and never interprets `role`.

## Interface pattern

Option Presets are the interface layer's named choices. The role names are a client convention. Three roles are conventional:

| Option role | Ready-made value | Meaning for an interface |
| --- | --- | --- |
| `filter` | `predicate` | A selectable refinement of the screen's base predicate |
| `order` | `sequence` | A selectable ordering of the targets |
| `group` | `split` | A selectable bucket split |

Screen and container roles are also client-defined. Conventional examples are `library`, `cabinet`, and `shelf`. A screen Preset carries its base `predicate`, `sequence`, and optional `split`, and lists its options and children in `presets`. A client filters the references by role to build each menu and keeps reference order as menu order.

Example option Presets:

```lua
datamile.preset({ "filter", "main_library" }, {
  label = "Main Library",
  predicate = { filter = "main_library" },
})

datamile.preset({ "order", "az" }, {
  label = "Alphabetical",
  sequence = { order = "az" },
})

datamile.preset({ "group", "genre" }, {
  label = "Genre",
  split = { { facet = "genre" } },
})

datamile.preset({ "group", "artist_year" }, {
  label = "Artist / Year",
  split = {
    { facet = "artist_tree" },
    { facet = "year" },
  },
})
```

Example screen Preset:

```lua
datamile.preset({ "library", "all_albums" }, {
  label = "All Albums",
  predicate = { media = "album" },
  sequence = { order = "default" },
  presets = {
    { "filter", "main_library" },
    { "order", "default" },
    { "order", "az" },
    { "group", "genre" },
    { "group", "artist_year" },
  },
})
```

### Composition in the client

The client owns selection state and builds a View request:

- Base values come from the screen Preset: `predicate`, `sequence`, and optional `split`.
- A chosen `filter` option contributes its `predicate`. The request predicate is `{ "and": [ base.predicate, option.predicate ] }`. The client may also send the option alone when the screen has no base predicate.
- A chosen `order` option replaces `sequence` with its own value.
- A chosen `group` option replaces `split` with its own value.
- The client chooses `branches` for its own rendering and sends it in the request. `branches` is not a Preset field in this model.
- The selected option is kept as a Preset reference while the screen is open, so the label is available without another lookup.

An option Preset exists only where an interface exposes it. A primitive used only inside a screen's base predicate or sequence needs no Preset and no label. One primitive may back several Presets, including a chain of Facets with its own label.

Interface labels live on Presets. Logic primitives carry no labels and no menus. This lets one engine configuration serve several interfaces with different wording, different offered options, or no Presets at all.

## Wire

`INIT` and `LOGIC_UPDATE` carry a top-level `presets` object beside `logic`:

```json
{
  "presets": {
    "filter": {
      "main_library": {
        "label": "Main Library",
        "predicate": { "filter": "main_library" },
        "sequence": { "reverse": false }
      }
    },
    "group": {
      "artist_year": {
        "label": "Artist / Year",
        "predicate": true,
        "sequence": { "reverse": false },
        "split": [ { "facet": "artist_tree" }, { "facet": "year" } ]
      }
    }
  }
}
```

Emission rules:

- `predicate` and `sequence` are always present after defaults are applied, even on option Presets that use only one field.
- `split` appears when declared.
- An omitted `label` has no `label` key.
- References stay two-element arrays.
- Child Presets are not inlined.
- Reference and list order are preserved.
- `LOGIC_UPDATE` replaces the whole Preset map, so a reload cannot leave stale Presets in a client.

## Boundaries

- The engine owns Logic primitives. Presets are interface data validated as data and never evaluated by the engine.
- A Preset is not a predicate leaf, sequence leaf, or split leaf. A client combines Preset values into a View request; the server never looks up a Preset while evaluating a View.
- No Preset field carries a Media type. One universe `U` applies.
- A Preset carries no arbitrary metadata other than `label`. Row projection `branches` is a View request field chosen by the interface.
- Literal target lists and action offerings for playlist-like compositions are not part of this Preset model yet.
- Values in a Preset are checked against the current primitives. A reload that removes a primitive makes the affected Preset fail configuration load rather than leaving a silently invalid option.
