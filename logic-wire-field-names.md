# logic-wire-field-names

design range: none
Triage: ready-for-agent

This spec covers the duplicate predicate wire field names in the logic crate.
It follows the predicate contract in `engine/logic.md` with no design change.

## Problem Statement

The predicate request shape writes the wire field names twice. The serialize
side builds keys such as `media`, `id`, `filter`, `facet`, `value`, `order`,
`and`, `or`, and `not`. The parse side inspects the same names as string
literals. A field rename must touch both sides, and a missed change makes one
direction disagree with the other.

## Solution

Keep one field-name owner for the predicate wire shape. The parse and serialize
directions both read from it. The wire JSON and error identifiers stay
unchanged.

## User Stories

1. As a View client, I want predicate requests and responses to use the same
   field names in both directions, so that a client cannot send a shape the
   server itself would not produce.
2. As a maintainer, I want one owner for the predicate wire field names, so
   that a rename cannot split parse and serialize.

## Implementation Decisions

- Define the predicate wire field names once. Use one enum or one static table
  that both the parse path and the serialize path call.
- Keep the exact wire names and their order of precedence in the parse path.
- Keep the error identifier naming the failing field path unchanged.
- Keep unknown-field rejection and shape validation unchanged.
- Do not add a new public type to the crate API. Keep the field-name owner
  internal to the predicate module.

## Testing Decisions

- Rely on the existing predicate parse, serialize, and View integration tests.
- Cover a round trip of each predicate leaf and each composite form in the
  existing predicate test suite if a form lacks coverage.
- Assert wire JSON shapes and error identifiers, not the private name table.
- Existing predicate and View tests are prior art.

## Out of Scope

- Changing the predicate grammar, supported leaf forms, or error rules.
- Changing Filter, Facet, Order, or Facet value evaluation.
- Duplicate order-value names outside the predicate module.

## Further Notes

- This spec covers the predicate wire-name duplicate in Band 2 item 8.
- It has no design range change. `engine/logic.md` already owns the wire
  grammar and validation rules.
