# Locator

A locator is the path vocabulary shared by configuration, the Lua API, and the wire paths. It names one chain of steps into a table or a compiled Lock. It carries no Media type and no schema knowledge.

## Types

```
Step  = Key(string) | Index(usize)
Steps = Step[]
Locator = string | Steps
```

- `Step` is one step into a table. `Key` reads a string key. `Index` reads a 1-based array index.
- `Steps` is a list of steps. It is a Rust vector, so its first element is position 0. The index inside an `Index` step is 1-based. Both rules are stated here once; no layer converts between them.
- `Steps` may be empty. An empty `Steps` applies no steps and returns the root table. It is the identity path.
- `Locator` is a non-empty chain of steps called a locator. The string form is dot-separated keys and numeric segments. The `Steps` form is the canonical structured shape.
- Every key step is non-empty.
- Every index step is between 1 and `2^53 - 1`, the largest integer a Lua number holds exactly.

A locator knows nothing about Media types, Locks, or declared Tags, Objects, Images, or Nodes.

## String syntax

A locator string is split on `.`.

- An empty string, a leading or trailing dot, and a doubled dot are errors.
- A segment of ASCII digits is an index. It must not start with `0` and must be at most `2^53 - 1`.
- Any other non-empty segment is a key. A hyphen or any other character stays in the key.
- A malformed locator is an error at the boundary. The same parser checks configuration, the CLI, and the wire.

## Lock-rooted locators

A lock-rooted locator is a locator usage, not a separate type. Its root table is a full Lock envelope, `{ [media_type] = entity }`. Its first step is therefore the Media type.

`expand_locator(locator) -> { media, steps }` is a pure function:

1. Parse the locator with the same step validator.
2. Take the first step. It must be a non-empty key. That key is `media`.
3. The remaining steps are `steps`. They may be empty.
4. It does not look up declared Media types. It returns the split for any first key, so the CLI can use it without loading a configuration.

Callers that know a configuration check that `media` is a declared Media type. They check only the syntax of `steps`, never the steps against a data schema.

## Empty path

An empty `Steps` is the identity path and returns its root unchanged.

- `d.get(table)`, `d.get(table, nil)`, and `d.get(table, [])` all return the table itself.
- A configuration read is lock-rooted, so an empty locator is invalid because it has no Media type.
- The View request `branches` has two distinct empty spellings. `branches: []` returns the full Lock envelope as the tree root. `branches: [[]]` is one branch with zero steps and returns the whole entity object as the tree root. See `api-view.md`.
- An action target `steps` may be omitted or be `[]`. Both select the whole entity object. A non-empty `steps` selects the value at that path inside the entity. See `actions.md`.
- An empty step list inside a walk returns the current value without further steps.

## Configuration reads

A Logic unit declares its reads as lock-rooted locators under `reads`: one string or a list of strings. The loader calls `expand_locator` on each read, checks that `media` is declared, and records the distinct reads. A read has no id field and no Media type field; every segment is a step. A unit with no reads fails the load; duplicate locators inside one unit fail the load.

A read whose well-formed steps do not land gives `nil` at runtime. For example, `album.tags.genre` gives `nil` when the entity has no `genre` tag. The hook must tolerate the shape the Lock actually holds: a tag may be a scalar on one entity and a list on another.

`d.get` accepts a locator on any table. Its per-VM path memo parses string paths once and walks a fresh path. See `logic-model.md` for read coverage and `logic-runtime.md` for chunks and the memo.

## Boundaries

- The Locator owns locator and step syntax and the pure `expand_locator` split.
- `api-view.md` owns the `branches` projection and the `tree` value.
- `actions.md` owns the action target `{ media, id, steps? }` and the action context.
- `locations.md` owns Location paths, canonicalization, and owner uniqueness.
- A locator names one exact path. There are no wildcards. To apply a rule to every element of a list, name the list itself.
- Steps are syntax-checked only. They are not validated against declared fields at configuration load or at the request boundary. A missing value stays absent or `nil`.
- An index of `0` or above `2^53 - 1` is always an error. A leading zero in an index is an error.
