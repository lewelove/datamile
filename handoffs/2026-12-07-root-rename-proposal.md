# Handoff: the `root` rename proposal

Written 2026-12-07 02:25 MSK.

Every claim below was true when I wrote this. State moves. Check the branch, the
working tree, the commit log and the test suite before you act on any of it.

## Where things stand

Repo: `/home/lewelove/dev/datamile`. Branch `main`, working tree clean, HEAD
`538aae1`.

The `specs/rename/` ticket set is finished. Do not redo it:

- `specs/rename/tickets.md` ticket 01, `core/` to `crates/`, commit `344b2bd`.
- ticket 02, `datamile-lua-stdlib` to `datamile-stdlib` and `datamile-media` to
  `datamile-domain`, commit `112b1a4`.
- ticket 03, the DSL is now `d.media(name, def)` and `d.node(name, def)`,
  commit `538aae1`.

Commit `a388981` added a rule to `CODING_STANDARDS.md` under
`## Documentation & Inline Comments`. Read it before you write any comment, doc
comment or error string. It forbids naming a removed function, field, flag,
file, crate or spelling in the source. The migration note goes in the commit
message.

Three places still break that rule. They are not part of this proposal and
nobody has decided to remove them:

- `devenv.nix` around line 179, the lint guard that scans for `trait MediaBackend`.
- `AGENTS.md` item 6, which says "the deleted `trait MediaBackend` must not return".
- `docs/generated/crates/README.md`, "The removed `trait MediaBackend` must not come back."

The operator already rewrote `~/.config/datamile/album.lua` for ticket 03 and
verified it against the release binary.

## The problem

The word `root` carries seven meanings in this tree. `GLOSSARY.md` already
admits it under "Flagged ambiguities" and tells the reader to always qualify
it. A term that always needs a qualifier is a broken term. The docs invented
"root Entity" as a workaround, which is the tell.

The design value the user stated for this work: fewer concepts and fewer messy
words. So the fix is not to rename `root` to a new word in each place. It is to
delete it and lean on words that already exist. The replacement vocabulary adds
nothing: `Entity`, `Entity dir`, `Media schema`, `Media type`, `Init`, `Node`,
`dir`. The glossary loses one term and one ambiguity entry.

## The meanings today

| Meaning | Evidence | Verdict |
| --- | --- | --- |
| The `d.media("album", def)` declaration | `MediaRootSchema`, `MediaRootPlan`, `REGISTRY.media_roots`, `roots_order`, `root_schema`, 32 doc mentions | Rename to Media schema |
| The compiled entity | "root Entity" in docs, `CompiledRoot`, `DiscoveredRoot`, `RootState`, `RootChange`, `compile_root`, 37 doc mentions | Rename to Entity |
| A storage prefix | `cache_root` 202 sites, `state_root` 15 | Rename to dir |
| A directory that holds a marker | `d.fs.roots(dir, marker, opts)`, 49 repo sites | Fold into `d.fs.dirs` |
| The filesystem root `/` | `d.fs.parents`, one test name | Keep, it is the only word for it |
| A TOML or JSON document root | two test names | Reword to document |
| A square root | `std_root`, `mean_root` in `actions/rust/calculate_cover_metrics` | Rename to sqrt |

## Proposal, group 1: the Entity sense

`GLOSSARY.md` already defines **Entity** as one compiled instance of a Media
schema. Nothing new is needed.

| Current | Proposed | Sites |
| --- | --- | --- |
| `CompiledRoot` | `CompiledEntity` | 21 |
| `DiscoveredRoot` | `DiscoveredEntity` | 18 |
| `RootState` | `EntityState` | 17 |
| `RootStates` | `EntityStates` | 17 |
| `RootChange` | `EntityChange` | 14 |
| `compile_root` | `compile_entity` | 24 |
| `preview_root` | `preview_entity` | 9 |
| `discover_roots` | `discover_entities` | 10 |
| `root_is_dirty` | `entity_is_dirty` | 16 |
| `root_files` | `entity_files` | 5 |
| `record_roots` | `record_entities` | 4 |
| `select_roots` | `select_entities` | 3 |
| `remove_roots` | `remove_entities` | 3 |
| `known_root_ancestor` | `known_entity_ancestor` | 3 |
| `overlapping_roots` | `overlapping_entities` | 2 |
| `load_root_states` | `load_entity_states` | 2 |
| `handle_known_root` | `handle_known_entity` | 2 |
| `compile_roots` | `compile_entities` | 3 |
| `compile_root_impl` | `compile_entity_impl` | 3 |
| `compiled_root` local variable | `compiled_entity` | 3 |
| `two_root_manifest` test helper | `two_entity_manifest` | 5 |
| `Discovery.roots` field | `Discovery.entities` | 1 |
| `__DATAMILE_COMPILE_ROOT` | `__DATAMILE_COMPILE_ENTITY` | 2 |
| `compile_root.lua` | `compile_entity.lua` | file |
| `COMPILE_ROOT_LUA` | `COMPILE_ENTITY_LUA` | 2 |
| `_root: TempDir` in the test `Fixture` | `_temp: TempDir` | 4 |
| `root_dir`, `root_path`, `root_canon`, `root_expanded` | `entity_dir`, `entity_path`, `entity_canon`, `entity_expanded` | 30 |

Test names:

- `watcher_resolves_a_deleted_root_from_the_key_set` becomes `watcher_resolves_a_deleted_entity_from_the_key_set`
- `watcher_discovered_root_is_clean_on_the_next_pass` becomes `watcher_discovered_entity_is_clean_on_the_next_pass`
- `track_edit_recompiles_the_ancestor_root` becomes `track_edit_recompiles_the_ancestor_entity`
- `scoped_pass_with_no_matching_root_is_an_error` becomes `scoped_pass_with_no_matching_entity_is_an_error`
- `returning_root_is_added_and_its_lock_is_not_rewritten` becomes `returning_entity_is_added_and_its_lock_is_not_rewritten`
- `removed_root_loses_its_entry_and_keeps_its_lock` becomes `removed_entity_loses_its_entry_and_keeps_its_lock`
- `record_roots_writes_a_whole_batch` becomes `record_entities_writes_a_whole_batch`
- `lock_orders_root_and_node_primitives_first` becomes `lock_orders_entity_and_node_primitives_first`
- `external_dependency_change_recompiles_its_root` becomes `external_dependency_change_recompiles_its_entity`
- `discovery_rejects_nested_roots_within_one_media_type` becomes `discovery_rejects_nested_entities_within_one_media_type`
- `discovery_allows_pruned_nested_roots` becomes `discovery_allows_pruned_nested_entities`
- `deleting_the_whole_root_removes_the_entity` becomes `deleting_the_whole_entity_dir_removes_the_entity`
- `deleting_the_marker_removes_the_root_and_keeps_its_lock` becomes `deleting_the_marker_removes_the_entity_and_keeps_its_lock`
- `clean_pass_counts_unchanged_roots` becomes `clean_pass_counts_unchanged_entities`

User-facing strings:

| Current | Proposed |
| --- | --- |
| `Compiled root is not a valid lock entity` | `Compiled entity is not a valid lock record` |
| `Compiled root has no id` | `Compiled entity has no id` |
| `root id function returned an empty or nil value` | `id function returned an empty or nil value` |
| `selected root vanished: {}` | `selected entity dir vanished: {}` |
| `root entities of media type '{}' may not nest` | `entities of media type '{}' may not nest` |
| `no root entity matches the given path` | `no entity matches the given path` |
| `no media root matches <path>` | `no entity matches <path>` |

The last two appear in `docs/generated/cli/compile.md` and
`docs/generated/cli/update.md`, so update those pages in the same commit.

## Proposal, group 2: the Media schema sense

| Current | Proposed | Sites |
| --- | --- | --- |
| `MediaRootSchema` | `MediaSchema` | 7 |
| `MediaRootPlan` | `MediaPlan` | 5 |
| `media_roots` Rust field | `media` | 7 |
| `roots_order` Rust field and Lua JSON key | `media_order` | 7 |
| `REGISTRY.media_roots` | `REGISTRY.media` | 7 |
| `REGISTRY.media_roots_order` | `REGISTRY.media_order` | 4 |
| `register_root` Lua local | `register_media` | 2 |
| `root_schema` | `media_schema` | 4 |
| `select_media_roots` | `select_entities` | 5 |
| `media_roots()` method on `MediaState` | `media_inits()` | 1 |
| `watch_roots` | `watch_dirs` | 7 |
| `recursive_roots` local | `recursive_dirs` | 2 |

The JSON keys `roots` and `roots_order` in the media manifest cross the Lua to
Rust boundary only. Both ends live in this repo, so no on-disk data breaks.
The state file is a JSON map keyed by path, with `files` and `lock_stat` values,
so it holds no `root` string either. Check that claim again before you rely on
it.

`MediaManifest` keeps its name. "Manifest" is a separate ambiguity that this
proposal does not touch.

## Proposal, group 3: the storage prefixes

| Current | Proposed | Sites |
| --- | --- | --- |
| `cache_root` | `cache_dir` | 202 |
| `state_root` | `state_dir` | 15 |
| `with_cache_root` | `with_cache_dir` | 5 |
| `set_cache_root` | `set_cache_dir` | 4 |
| `engine_cache_root` | `engine_cache_dir` | 5 |

The biggest mechanical change and the one with the least thinking. It also
turns the glossary line `<cache_root>/images/<address>/master.qoi` into
`<cache_dir>/images/<address>/master.qoi`.

## Proposal, group 4: `d.fs.roots`

This is the only user-facing break and the only one that needs a design
decision.

Today there are two directory walkers. `d.fs.dirs(dir, opts)` returns
subdirectories. `d.fs.roots(dir, marker, opts)` returns directories that hold a
marker, recursively, with `prune`. Both return paths or entries.

Recommended: fold the marker into `d.fs.dirs` and delete `d.fs.roots`. That
removes a function instead of renaming one.

```lua
d.fs.dirs(dir, {
  marker = { "album.toml", "virtual.toml" },
  recursive = true,
  prune = true,
  paths_only = true,
})
```

Touch points: `crates/datamile-stdlib/src/functions/fs/mod.lua`, the tests in
`functions/fs/tests.rs`, `docs/generated/stdlib/fs.md`,
`docs/generated/stdlib/README.md`, five fixture configs under
`crates/datamile-tests/fixtures/configs/`, the test crates, `README.md`, and
one line in the operator's `album.lua`.

Test names `roots_finds_directories_by_marker`, `roots_prunes`,
`roots_honours_allow_entry` and `roots_matches_a_marker_with_a_path_separator`
become `dirs_*`.

Fallback if merging behaviour is too much: rename to
`d.fs.marked_dirs(dir, markers, opts)`. That keeps two walkers and adds no new
concept.

## Proposal, group 5: the leftovers

| Current | Proposed |
| --- | --- |
| `std_root`, `mean_root` | `std_sqrt`, `mean_sqrt` |
| `nil_root` test variable in the `d.get` tests | `nil_path` |
| `to_toml_rejects_a_non_table_root` | `to_toml_rejects_a_non_table_document` |
| `encode_rejects_a_list_or_scalar_root` | `encode_rejects_a_list_or_scalar_document` |
| `at_root` in the `d.fs.parents` test | `at_filesystem_root` |
| `parents_iterates_up_to_the_root` | `parents_iterates_up_to_the_filesystem_root` |

These keep the word only where it means `/`, the filesystem root. That is the
one meaning no other word covers.

## Proposal, group 6: documentation and glossary

| Current phrase | Proposed | Count |
| --- | --- | --- |
| media root | media schema | 32 |
| root Entity, root entity | Entity | 37 |
| root entity directory | entity dir | several |
| kept root, discovered root, per root, unchanged root | kept Entity, discovered Entity, per Entity, unchanged Entity | about 15 |
| cache root, state root | cache dir, state dir | 3 |
| config root | configuration dir | 2 |
| repository root, repo root | top of the repository | 7 |
| "the root's `nodes`" in `docs/generated/web/media.md` | "the Entity's `nodes`" | 1 |

`GLOSSARY.md` changes:

- Delete **Media root**. Add **Media schema**, described as the `d.media` declaration.
- Update **Media type** to read "the canonical name of a Media schema".
- Delete the **Root** entry under "Flagged ambiguities".
- Update the **Image master** path to `<cache_dir>`.
- Keep **Entity**, **Entity dir**, **Init**, **Node** exactly as they are.

## Proposal, group 7: the operator's config

Outside the repo, so no commit. The operator asked for the config to follow the
new DSL and it already does. These are optional, for consistency with the new
vocabulary:

| File | Current | Proposed |
| --- | --- | --- |
| `album.lua` line 1 comment | "Album root and its track node" | "Album media schema and its track node" |
| `album.lua` line 8 comment | "the mounted library root" | "the mounted library dir" |
| `album.lua` line 13 | `d.fs.roots(dir, {...}, { prune = true })` | `d.fs.dirs(dir, { marker = {...}, recursive = true, prune = true, paths_only = true })` |
| `helpers.lua` | `library_root()` and `LIBRARY_ROOTS` | `library_dir()` and `LIBRARY_DIRS` |
| `helpers.lua` error string | "no library root for host" | "no library dir for host" |
| `actions.lua` line 1 | `local root_dir` | `local repo_dir` |

`helpers.lua` holds per-host library paths. Read the file if you need the
values. Do not copy them into any artifact.

## What does not change

`media_type`, **Media type**, **Node**, **Entity**, **Entity dir**, **Init**,
**Lock**, **State entry**, **Dirty**, **Discovery**, **Compile**, and the
`:root` pseudo-class in `interfaces/web-app/src/app.css` and
`interfaces/web-app/src/App.svelte`, which is CSS and unrelated.

## Suggested order

Groups 1, 2, 3 and 5 are mechanical and safe, about 640 sites total, with no
user-facing break. Group 4 is the only breaking change. Group 6 follows from the
others. One commit per group, and each commit must leave
`devenv shell -- lint` and `devenv shell -- tests` green. Run
`devenv shell -- build` after the last one.

The repo rule is: commit the group, then review against the previous commit.

## Open decisions

1. Does **Media root** become **Media schema**? The alternative is to keep
   "Media root" and accept that the DSL says `d.media`.
2. Does `cache_root` become `cache_dir`? 216 sites, all mechanical.
3. Does `d.fs.roots` fold into `d.fs.dirs`, or just get a new name?
4. Does the group that removes the `trait MediaBackend` guards happen at all?
   It is unrelated to this proposal and it breaks a lint step.

## Suggested skills

- `/simple-english` before writing or editing any `///`, `//!`, code comment,
  error string or doc page. `AGENTS.md` makes it mandatory.
- `/ponytail` to keep each group a deletion rather than an addition, and to
  refuse speculative renaming beyond the table above.
- `/code-review` after each group, against the previous commit.
- `/commit-rules` before writing any commit message. `feat(config)!` and
  `refactor(...)` are the shapes used so far.
- `/domain-modeling` if you touch `GLOSSARY.md`, because it owns the vocabulary
  and the ADR rules.
- `/tdd` is not needed. Groups 1, 2, 3, 5 and 6 are renames. The existing 39
  test binaries cover the behaviour. Group 4 does change behaviour, so write
  the `d.fs.dirs` marker test first there.
