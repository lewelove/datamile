# Locator

Owns: Locator and Steps syntax, empty paths, and the lock-rooted locator split.
Code homes: crates/datamile-lock, crates/datamile-domain

A locator is the path vocabulary shared by configuration, the Lua API, and the wire paths. It names one chain of steps into a table or a compiled Lock. Callers supply the Media type and schema.

## Types

```
Step  = Key(string) | Index(usize)
Steps = Step[]
Locator = string | Steps
```

- `Step` is one step into a table. `Key` reads a string key. `Index` reads a 1-based array index.
- `Steps` is a list of steps. It is a Rust vector, so its first element is position 0. The index inside an `Index` step is 1-based. Every layer uses these two rules directly.
- `Steps` may be empty. An empty `Steps` is the identity path and returns the root table unchanged.
- `Locator` is `string | Steps`: either the dot-separated text form or the structured `Steps` form. The string form is a non-empty chain of steps. The `Steps` form is the canonical structured shape and may be empty.
- Every key step is non-empty.
- Every index step is between 1 and `2^53 - 1`, the largest integer a Lua number holds exactly.

A locator names steps into a table. Media types, Locks, and declared Tags, Info, Objects, Images, and Nodes belong to callers.

## String syntax

A locator string is split on `.`.

- An empty string, a leading or trailing dot, and a doubled dot are errors.
- A segment of ASCII digits is an index. It must not start with `0` and must be at most `2^53 - 1`.
- Any other non-empty segment is a key. A hyphen or any other character stays in the key.
- A malformed locator is an error at the boundary. The same parser checks configuration, the CLI, and the wire.

## Lock-rooted locators

A lock-rooted locator is one use of the Locator type. Its root table is a full Lock envelope, `{ [media_type] = entity }`. Its first step is therefore the Media type.

`expand_locator(locator) -> { media, steps }` is a pure function:

1. Parse the locator with the same step validator.
2. Take the first step. It must be a non-empty key. That key is `media`.
3. The remaining steps are `steps`. They may be empty.
4. It returns the split for any first key, so the CLI can use it without loading a configuration.

Callers that know a configuration check that `media` is a declared Media type. They check only the syntax of `steps`. Data schema belongs to the Lock.

## Empty path

An empty `Steps` is the identity path and returns its root unchanged.

- `d.get(table)`, `d.get(table, nil)`, and `d.get(table, [])` all return the table itself.
- A configuration read is lock-rooted, so an empty locator is invalid because the Media type is absent.
- The View request `branches` is a map from Media type to a branch list. `{ "<media>": [] }` returns the full Lock envelope as the tree root for that Media type. `{ "<media>": [[]] }` is one branch with zero steps and returns the whole entity object as the tree root for that Media type. See `engine/view.md`.
- An action target `steps` may be omitted or be `[]`. Both select the whole entity object. A non-empty `steps` selects the value at that path inside the entity. See `config/actions.md`.
- An empty step list inside a walk returns the current value without further steps.

## Configuration reads

A Logic unit declares its reads as lock-rooted locators under `reads`: one string or a list of strings. The loader calls `expand_locator` on each read, checks that `media` is declared, and records the distinct reads. Every segment of a read is a step. A unit with an empty read list fails the load; duplicate locators inside one unit fail the load.

A well-formed read that lands nowhere gives `nil` at runtime. For example, `album.tags.genre` gives `nil` when the `genre` tag is absent. The hook must tolerate the shape the Lock actually holds: a tag or info field may be a scalar on one entity and a list on another.

`d.get` accepts a locator on any table. Its per-VM path memo parses string paths once and walks a fresh path. See `engine/logic.md` for read coverage and `engine/runtime.md` for chunks and the memo.

## Boundaries

- The Locator owns locator and step syntax and the pure `expand_locator` split.
- `engine/view.md` owns the `branches` projection and the `tree` value.
- `config/actions.md` owns the action target `{ media, id, steps? }` and the action context.
- `model/locations.md` owns path admission, Location paths, canonicalization, and owner uniqueness.
- A locator names one exact path. To apply a rule to every element of a list, name the list itself.
- Steps are syntax-checked. Values are read from the Lock shape. A missing value stays absent or `nil`.
- An index of `0` or above `2^53 - 1` is always an error. A leading zero in an index is an error.
