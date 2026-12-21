# Tickets: logic-model

## #1: [x] Reads and the per-run contract

Scope: Filter, Grouper and Order declare `reads` (a lock-rooted locator or a
list) instead of `media`. The loader validates the reads and derives coverage
from them. Evaluation runs each unit once per Entity per covering read with the
value at the read's steps, checks the return shape strictly with an error that
names the unit, locator and type, and fails only that Entity on a Lua error.

Blocked by: locator #1

Implement: `specs/logic-model/implement.md`.

TDD tests:
- a malformed read locator, an undeclared media type, a unit with no reads, a duplicate locator and an Order with two reads for one media type fail the config load
- a Filter match receives the read value, not the whole Lock
- a wrong match, select or sort return shape fails the Entity with the unit, locator and type in the message
- a Grouper empty string is an error and an empty list is no group
- an Order sort accepts zero or more strings, finite numbers or nil and rejects tables, booleans, NaN and infinity
- a hook that writes to its value does not change the next run
- a throwing hook fails one Entity and the rest still evaluate

Acceptance criteria:
- [ ] configuration declares `reads` and derives coverage from the first step
- [ ] each unit runs once per Entity per covering read
- [ ] each return contract and its error text matches the spec
- [ ] one failing Entity does not drop the rest
- [ ] the old view path keeps working through derived media coverage

## #2: [x] One universe

Scope: The Entity index uses one uid space U across all Media types. Media
type bitmaps, Filter bitmaps, Grouper group bitmaps and Order sequences live in
U. Media type scopes reads only. Existing view behaviour is unchanged.

Blocked by: #1

Implement: `specs/logic-model/implement.md`.

TDD tests:
- an entity keeps one uid across a reload
- a Filter bitmap over one media type has no bits for the other media types
- an Order over two media types orders them together
- the existing view tests pass with the same output

Acceptance criteria:
- [ ] one uid space across Media types
- [ ] every cache is keyed in U
- [ ] no wire change
- [ ] the existing tests pass

## #3: [x] Order sort keys and Order caches

Scope: An Order sort key is a tuple of strings, finite numbers and nil with the
identity (media type, id) as the tiebreak. Keyless Entities form a tail in
identity order. The Order set form contains keyed Entities and the sequence
form contains the full universe. The sort supports any tuple length.

Blocked by: #2

Implement: `specs/logic-model/implement.md`.

TDD tests:
- equal keys order by (media_type, id) and stay stable after a recompile that changes uids
- a keyless Entity sorts last
- an Entity whose media type is not covered sorts last
- multi-value keys, trailing and middle nil slots, and an empty string slot work
- all-nil and zero-value keys are keyless
- a shorter prefix tuple sorts first
- mixed number and string slots sort by the spec order
- tuple lengths 0, 1, 2, 5, 6, 8 and 16 work
- the Order set form and sequence form match the spec

Acceptance criteria:
- [ ] the comparator compares the finished hook tuple then the identity rank
- [ ] the sort handles any tuple length
- [ ] the Order set bitmap and sequence are rebuilt together
- [ ] the tests above pass

## #4: [x] Grouper groups order

Scope: A Grouper's `groups` table or function orders all observed group names.
The loader accepts a table of strings or a function. The `groups` hook runs
once per pass on the actor VM with the observed groups in natural order. Its
result must be exactly the observed groups, each once. A wrong result fails the
pass and keeps the old state. The ordered list is used in the `logic` wire and
View group output.

Blocked by: #1

Implement: `specs/logic-model/implement.md`.

TDD tests:
- a `groups` table orders the group list
- a `groups` function orders the group list
- an omitted `groups` keeps natural order
- a missing, extra, duplicate, non-string or non-table result fails the pass and keeps the old state
- a group list change broadcasts an updated `logic`

Acceptance criteria:
- [ ] the `groups` hook runs once per pass
- [ ] a wrong result fails the pass and keeps the old state
- [ ] the ordered list reaches the wire and View output

## #5: [x] Set and sequence primitives

Scope: One shared set expression validator and evaluator over U with all leaves
(media, media+id, filter, grouper, grouper+group, order) and the boolean
combinators. One sequence primitive with optional order and reverse, and the
builtin identity sequence. Unknown names and an unknown grouper group are
errors. `{}` sequence is an error.

Blocked by: #3

Implement: `specs/logic-model/implement.md`.

TDD tests:
- every set leaf selects the right Entities
- empty `and` is U, empty `or` is empty, `not` complements in U
- unknown Filter, Grouper, Order, Media type and Grouper group are errors
- a known Media type and an absent id select nothing
- an Order set form contains keyed Entities only
- a sequence walks the full universe including the keyless tail
- `reverse` reverses the full sequence
- an omitted sequence uses the builtin identity sequence
- `{}` is an error

Acceptance criteria:
- [ ] one validator handles every set and sequence request
- [ ] every leaf is one bitmap over U
- [ ] the sequence walk matches the spec

## #6: [x] The `logic` wire beside the old manifest

Scope: `INIT` and `LOGIC_UPDATE` carry a top-level `logic` object with
`filters`, `groupers` and `orders` maps, optional labels and Grouper `groups`
lists. The old `manifest` key stays until the client reads `logic`.

Blocked by: #1, #4

Implement: `specs/logic-model/implement.md`.

TDD tests:
- `INIT` carries `logic` with the three maps in natural name order
- an absent label has no `label` key
- a Grouper entry carries its ordered `groups` list
- the maps carry no `*_order` arrays and no Library, Shelf or Cabinet entries
- `LOGIC_UPDATE` replaces the `logic` maps

Acceptance criteria:
- [ ] the wire shape matches section 13
- [ ] the old `manifest` key stays until the contract ticket
- [ ] the tests above pass

## #7: [x] Remove the old manifest and Library, Shelf, Cabinet

Scope: Remove the `manifest` wire key and the Library, Shelf and Cabinet
configuration declarations once the client reads `logic` and `presets`.

Blocked by: #6, `specs/api-view` #4, and `specs/presets` #2

Implement: `specs/logic-model/implement.md`.

TDD tests:
- the old `manifest` key is absent
- a config that declares a Library, Shelf or Cabinet fails the load

Acceptance criteria:
- [x] the old key and the three old unit kinds are gone
- [x] the client reads only `logic` and `presets`
