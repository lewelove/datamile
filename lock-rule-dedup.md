# lock-rule-dedup

design range: none
Triage: ready-for-agent

This spec covers the remaining duplicate empty-value rule in the Lock crate.
It follows the existing Lock contract in `model/lock.md` with no design
change.

## Problem Statement

The entity empty-value rule exists twice in the Lock crate: once for tag
values and once for info values, byte for byte. The two copies agree today.
A change to the rule will update one path and miss the other.

## Solution

Keep one private empty-value predicate that both the tag value check and the
info value check call. Behavior and error identifiers stay unchanged.

## User Stories

1. As a Lock writer, I want tag and info empty values to use one rule, so that
   both maps accept the same value shapes.
2. As a maintainer, I want one owner for the rule, so that a Lock change does
   not leave a stale twin.

## Implementation Decisions

- Add one private value predicate for the empty-value rule. The tag value check
  and the info value check call it.
- Keep the same error variants and messages for every rejected shape.
- Keep the public Lock API and the serde shape unchanged.
- Delete the duplicate body after both callers switch.

## Testing Decisions

- Rely on the existing Lock unit tests and integration tests for empty tag
  values and empty info values.
- Add a regression test only if the extraction finds a case the existing suites
  do not cover. Do not add tests that assert a private helper exists.
- The existing Lock crate tests are prior art.

## Out of Scope

- The one-key envelope parser, which already has one owner.
- Changing Lock envelope rules, path admission, or value shape validation.
- Lock entity field names, serde representation, or error prose.
- Other duplicate rules in `datamile-lock` such as identifier validation shared
  with presets.

## Further Notes

- This spec covers the remaining Lock crate duplicate from Band 2 item 8.
- It has no design range change. `model/lock.md` already owns the target rules.
