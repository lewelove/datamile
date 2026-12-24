# Presets

Owns: Preset identity, fields, references, View composition from Preset values, and wire emission.
Code homes: crates/datamile-logic, crates/datamile-server

A Preset is a named record in the interface layer. It carries ready-made View request values, interface text, and references to other Presets. It owns labels, descriptions, menus, action offerings, and ready-made View values for interfaces that want configured options. The engine validates Presets at configuration load. Presets serve as interface data for clients.

Presets are optional for interfaces. An interface may ignore Presets entirely, read the snapshot sections, build its own menus, and send View requests directly. An interface that uses Presets reads them from `GET /api/init` and the socket `INIT` frame.

## Identity

A Preset identity is a two-element pair `[role, name]`.

- `role` and `name` are non-empty strings matching `[a-z0-9_]+`, and each contains at least one non-digit.
- Identity is compared by content. A duplicate `(role, name)` fails the configuration load.
- `role` is free-form data. A client uses the role to decide what a Preset means: a screen, a filter option, an order option, a group option, an action, or a container.

The wire stores Presets in a nested object keyed by role then name. Role keys and names inside each role use natural name order. A reference is always the two-element pair `[role, name]`.

## Declaration

```lua
datamile.preset({ role, name }, {
  label = "All Albums",                       -- optional
  description = "Every album in the library", -- optional
  action = "play",                             -- optional, declared Action name
  predicate = { media = "album" },           -- optional
  sequence = { order = "default" },          -- optional
  split = { { facet = "artist_tree" } },     -- optional
  presets = {                                  -- optional
    { "filter", "main_library" },
    { "order", "default" },
    { "group", "artist_tree" },
  },
})
```

The definition accepts only these fields: `label`, `description`, `action`, `predicate`, `sequence`, `split`, `presets`. Any unknown field, including `media`, fails the configuration load.

| Field | Default | Meaning |
| --- | --- | --- |
| `label` | absent | Non-empty display text owned by this Preset |
| `description` | absent | Non-empty second line of display text owned by this Preset |
| `action` | absent | Non-empty name of a declared Action to call |
| `predicate` | absent | A ready-made View `predicate` value. If absent, the View request default `true` applies. |
| `sequence` | absent | A ready-made View `sequence` value. If absent, the View request default `{ "reverse": false }` applies. |
| `split` | absent | A ready-made View `split` list |
| `presets` | empty | Ordered references to other Presets |

`predicate`, `sequence`, and `split` use the exact shapes from `engine/view.md` and the predicate and sequence grammar from `engine/logic.md`.

- `predicate` is validated as a `PredicateExpr` against the declared primitives.
- `sequence` is validated as a `Sequence` against the declared Orders.
- `split` is a non-empty list of facet leaves `{ "facet": "name" }`, each naming a declared Facet. Duplicate facet names fail. Unknown keys and malformed leaves fail.
- `label` and `description`, when present, must be non-empty strings.
- `action`, when present, must be a non-empty string that names a declared Action. Any Preset may carry `action`.
- One universe applies to every Preset.

## References

A `presets` entry is `[role, name]`.

- Every reference must name an existing Preset.
- A reference cannot repeat in one list.
- The Preset reference graph must be acyclic. A direct or indirect cycle fails the configuration load.
- A reference stays the two-element pair `[role, name]`. Several Presets may reference the same Preset.
- Reference list order is preserved. A client uses the order of all references when building ordered choices.

Validation runs at configuration evaluation time. The declaration layer checks the declaration shape, identity pair, field whitelist, duplicate identities, and reference list shape. The logic layer then validates the text fields as non-empty, the declared Action, the predicate, sequence, and split against declared primitives, reference existence, and acyclic references. Errors name the Preset and field. The engine validates predicate, sequence, action, and references as data. The client interprets `role` and sends the selected predicate and sequence in a View request.

## Interface pattern

Option Presets are the interface layer's named choices. The role names are a client convention. Four roles are conventional:

| Option role | Ready-made value | Meaning for an interface |
| --- | --- | --- |
| `filter` | `predicate` | A selectable refinement of the screen's base predicate |
| `order` | `sequence` | A selectable ordering of the targets |
| `group` | `split` | A selectable bucket split |
| `action` | `action` | A button that calls a declared Action |

Screen and container roles are also client-defined. Conventional examples are `library`, `cabinet`, and `shelf`. A screen Preset carries its base `predicate`, `sequence`, and optional `split`, and lists its options and children in `presets`. A client filters the references by role to build each menu and keeps reference order as menu order.

Action Presets use role `action` by convention. They carry `label`, optional `description`, and `action` naming the declared Action. A screen lists action Presets in `presets` like other options. The client shows the Preset text and calls the Action by the `action` field value with the client's chosen targets.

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

Example action Preset:

```lua
datamile.preset({ "action", "play" }, {
  label = "Play",
  description = "Replace the queue with the chosen tracks",
  action = "play",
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
    { "action", "play" },
  },
})
```

### View composition in the client

View composition builds one View request. The client owns selection state and
builds that request from the screen Preset and the chosen option Presets:

- Base values come from the screen Preset: declared `predicate`, `sequence`, and optional `split`. A declared value carries into the View request. An undeclared `predicate` or `sequence` stays absent from the request, and the server applies the View default at call time.
- A chosen `filter` option contributes its `predicate`. When the screen Preset declares a base predicate, the request predicate is `{ "and": [ base.predicate, option.predicate ] }`. A screen without a base predicate uses the option predicate directly.
- A chosen `order` option replaces `sequence` with its own value.
- A chosen `group` option replaces `split` with its own value.
- An `action` Preset exposes a declared Action. The client shows its label and description and calls the Action by its `action` field value with the client's chosen targets.
- The client sets `branches` for its own rendering in the request.
- The selected option is kept as a Preset reference while the screen is open, so its label and description are available without another lookup.

An option Preset exists where an interface exposes it. A screen may use a primitive directly in its base predicate or sequence. One primitive may back several Presets, including a chain of Facets with its own label.

Interface text lives on Presets. This lets one engine configuration serve several interfaces with different wording, different offered options, or an interface with zero Presets.

## Wire

`GET /api/init` and the socket `INIT` frame carry a top-level `presets` object:

```json
{
  "presets": {
    "action": {
      "play": {
        "label": "Play",
        "description": "Replace the queue with the chosen tracks",
        "action": "play"
      }
    },
    "filter": {
      "main_library": {
        "label": "Main Library",
        "predicate": { "filter": "main_library" }
      }
    },
    "group": {
      "artist_year": {
        "label": "Artist / Year",
        "split": [ { "facet": "artist_tree" }, { "facet": "year" } ]
      }
    }
  }
}
```

Emission rules:

- Every field is emitted only when declared. The wire copies declared fields. A client sends View requests with the declared fields present, and the server applies View defaults for absent fields.
- `split`, `description`, and `action` appear when declared.
- References stay two-element arrays.
- Role keys and names inside each role use natural name order. Reference list order is preserved.
- `CONFIG_UPDATE` tells a client that the snapshot changed. The client calls `GET /api/init`; a reload cannot leave stale Presets in a client.

## Boundaries

- Logic primitives are engine data. Presets are interface data validated at configuration load.
- A client combines Preset values into a View request. The server evaluates the View request from primitives.
- One universe `U` applies to every Preset.
- The Preset fields are `label`, `description`, `action`, `predicate`, `sequence`, `split`, and `presets`. The client chooses row projection `branches` in each View request.
- Values in a Preset are checked against the current primitives and Actions. A reload that removes a primitive or Action makes the affected Preset fail configuration load rather than leaving a silently invalid option.
