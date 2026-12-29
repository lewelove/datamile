# stdlib-helper-dedup

design range: none
Triage: ready-for-agent

This spec covers the duplicate Lua validation helpers in the standard library.
It follows the existing stdlib contracts in `config/stdlib.md` with no design
change.

## Problem Statement

The stdlib Lua modules repeat the same small validation shapes. Three modules
write their own unknown-option-key loop, and the list module writes the
function-type check three times even though the shared helpers table already
has a type check helper. A change to allowed keys or the function error shape
must touch each copy.

The target is one shared helper for unknown option keys and one shared
function-type check call at each site. Error text and accepted options stay
unchanged.

## Solution

Add an unknown-key helper to the shared Lua helpers module and call it from the
string, table, and filesystem modules. Use the existing type-check helper in the
list module at its three function argument checks.

## User Stories

1. As a Lua config author, I want every option-table function to reject unknown
   keys with the same error rule, so that option handling is consistent.
2. As a Lua config author, I want list functions to reject a non-function
   argument with the existing helper error, so that the error text stays
   consistent across modules.
3. As a maintainer, I want one helper for each repeated check, so that an error
   text or option rule change lands once.

## Implementation Decisions

- Add one helper to the shared Lua helpers module that takes an option table
  and the allowed key list, and raises the existing unknown-key error naming
  the key.
- Replace the local unknown-key loops in the string, table, and filesystem
  modules with calls to the helper.
- Replace the three local function-type checks in the list module with the
  existing shared type-check helper. Keep the same argument name and error text.
- Keep the accepted option keys and their types unchanged for every function.
- Delete the removed local loops and inline checks in the same change.

## Testing Decisions

- Rely on the existing stdlib tests for unknown option keys, option types, and
  list function arguments. Add a missing case only when a module lacks a test
  for its unknown-key or non-function error.
- Assert the error message and failing key at the Lua call seam.
- Do not add tests that assert a local loop is gone.
- Existing string, table, filesystem, and list tests are prior art.

## Out of Scope

- Changing option keys, validation order, or error text.
- Changing shared helper APIs used outside these modules.
- Other stdlib duplicates such as repeated eval loops or configuration
  unknown-field loops. Those are advisory unless a Band 2 item names them.

## Further Notes

- This spec covers the Lua unknown-key and function-type checks in Band 2 item
  8.
- It has no design range change. `config/stdlib.md` already owns the option and
  function argument rules.
