# Tickets: locator

## #1: [x] Share Step, Steps, Locator and expand_locator

Scope: One shared step type, one locator parser and the pure expand_locator
split in datamile-lock. Existing endpoints keep their behaviour and their wire
shape. The configuration reads and the action target steps use this vocabulary
in logic-model #1 and api-x #1.

Blocked by: None (can start immediately)

Implement: `specs/locator/implement.md`.

TDD tests:
- parse a dotted string and a step list into the same steps
- reject an empty key, index 0, an index above 2^53 - 1 and a leading zero
- an empty step list is the identity path
- expand_locator splits media and steps, and accepts an undeclared media type
- expand_locator rejects an empty locator and a first step that is an index

Acceptance criteria:
- [ ] Step, Steps, Locator and ExpandedLocator live in datamile-lock
- [ ] parse_locator is the one step syntax validator used by the lock path check
- [ ] expand_locator is pure and loads no configuration
- [ ] the existing callers compile and their behaviour is unchanged
- [ ] the d.get tests pass without edits
- [ ] scoped clippy and the datamile-lock tests pass
