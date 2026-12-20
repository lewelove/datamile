# Implementation: locator

## Scope

The shared `Step`, `Steps` and `Locator` types, the one locator parser and the
pure `expand_locator` split. The code lives in
`crates/datamile-lock/src/path.rs` and is re-exported from `datamile-lock`.

## Types

```rust
pub enum Step { Key(String), Index(usize) }
pub type Steps = Vec<Step>;
pub enum Locator { Text(String), Steps(Steps) }
pub struct ExpandedLocator { pub media: String, pub steps: Steps }
```

`Step` replaces `PathStep`. The rename is mechanical and covers every Rust
crate. `Steps` is a vector, so its first element is index `0`. The index inside
`Step::Index` is 1-based.

`Locator` is the wire and configuration shape: a dotted string or a step list.
`From<&str>`, `From<String>` and `From<Steps>` build it.

The web app type `PathStep` stays as it is. `api-x #1` replaces the target type
with `{ media, id, steps? }` and renames the client type there.

## Functions

`parse_locator(locator: Locator) -> Result<Steps, LockError>`

- `Text(raw)`: reject an empty string, a leading or trailing dot, and `..`.
  Split on `.`. A segment of ASCII digits is an index. It must not start with
  `0` and must be at most `2^53 - 1`. Any other segment is a key and must be
  non-empty. A hyphen stays in the key.
- `Steps(steps)`: validate each step. A key must be non-empty. An index must be
  at least `1` and at most `2^53 - 1`. An empty list is valid and is the
  identity path.
- This is the one step syntax validator. `validate_path` and the configuration
  loader use it.

`expand_locator(locator: Locator) -> Result<ExpandedLocator, LockError>`

- Call `parse_locator`.
- Take the first step as `media`. It must be a non-empty key, else error "a
  lock-rooted locator must start with a media type key".
- The rest is `steps`.
- It checks no media type against the configuration.

`parse_path` is removed. The CLI calls `parse_locator(path.into())`.
`TargetKey` keeps the media type as the first path step until `api-x #1`
changes the action target shape. `validate_path` keeps its media-type check and
walk and calls the shared step validator.

## Files

- `crates/datamile-lock/src/path.rs`: the types, parser, validator,
  `expand_locator`.
- `crates/datamile-lock/src/lib.rs`: re-export `Step`, `Steps`, `Locator`,
  `ExpandedLocator`, `parse_locator`, `expand_locator`.
- `crates/datamile-lock/src/lock_file.rs`: `validate_path` takes `&[Step]`.
- `crates/datamile-lock/src/tests.rs`: the parser and `expand_locator` tests.
- `crates/datamile-domain/src/action.rs`, `lua_vm.rs`, `lua_tests.rs`: `Step`.
- `crates/datamile-server/src/lib.rs`, `tests.rs`: `Step`.
- `crates/datamile/src/x.rs`: `Step`, `parse_locator`.
- `crates/datamile/tests/x_cli.rs`: the comment names `parse_locator`.

## Edge cases

- `Text("")`, `Text(".a")`, `Text("a.")`, `Text("a..b")`: error.
- `Steps([])`: valid identity path.
- `Text("0")`, `Text("01")`, `Text("a.0")`, `Text("a.01")`,
  `Text("9007199254740992")`: error.
- `Locator::Steps([Key("")])`: error.
- `Locator::Steps([Index(0)])`, `Index(2^53)`: error.
- `expand_locator` on `Steps([])` or `Steps([Index(1)])`: error.
- `expand_locator` on `Text("album")`: media `album`, steps `[]`.
- `expand_locator` on `Text("album.tags.genre")`: media `album`, steps
  `[tags, genre]`.
- `expand_locator` on `Text("mystery.tags.genre")` succeeds even when `mystery`
  is not a declared media type.

## Tests

Seam 1: unit tests in `datamile-lock` for every edge case above, plus the
`d.get` tests in `datamile-stdlib` pass without edits. Seam 2 (a Logic unit's
`reads` locator) lands with `logic-model #1` because `reads` does not exist yet.
