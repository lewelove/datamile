# lock-rule-dedup

design range: none
Triage: ready-for-agent

This spec covers the two duplicate rules in the Lock crate. It follows the
existing Lock contract in `model/lock.md` with no design change.

## Problem Statement

Two single rules exist twice in the Lock crate. Lock file parsing and the
`Deserialize` implementation for the Lock file both split the one-key envelope
and run the same path checks. The entity empty-value check exists once for tag
values and once for info values, byte for byte.

The copies agree today. A change to the envelope rule or the empty-value rule
will update one path and miss the other.

## Solution

Keep one private envelope parser that both the file parse path and the
`Deserialize` path call. Keep one private empty-value predicate that both the
tag value check and the info value check call. Behavior and error identifiers
stay unchanged.

## User Stories

1. As a Lock reader, I want file parsing and `Deserialize` to apply the same
   one-key envelope checks, so that both entry points accept and reject the same
   Lock text.
2. As a Lock writer, I want tag and info empty values to use one rule, so that
   both maps accept the same value shapes.
3. As a maintainer, I want one owner for each rule, so that a Lock rule change
   does not leave a stale twin.

## Implementation Decisions

- Add one private function that takes the key-value entries, checks the one-key
  envelope, and runs the existing path checks. Both file parsing and the
  `Deserialize` implementation call it.
- Add one private value predicate for the empty-value rule. The tag value check
  and the info value check call it.
- Keep the same error variants and messages for every rejected shape.
- Keep the public Lock API and the serde shape unchanged.
- Delete the duplicate bodies after the callers switch.

## Testing Decisions

- Rely on the existing Lock unit tests and integration tests for envelope shape,
  path validation, empty tag values, and empty info values.
- Add a regression test only if the extraction finds a case the existing suites
  do not cover. Do not add tests that assert a private helper exists.
- The existing Lock crate tests are prior art.

## Out of Scope

- Changing Lock envelope rules, path admission, or value shape validation.
- Lock entity field names, serde representation, or error prose.
- Other duplicate rules in `datamile-lock` such as identifier validation shared
  with presets. That is not part of Band 2.

## Further Notes

- This spec covers Band 2 item 8 lock-crate duplicates.
- It has no design range change. `model/lock.md` already owns the target rules.
