# lock-info-fields

design range: b4c73a617c0af1bc549340f58f732f96b91cc2ef..9f8508dac8e12c1de512352c2b04f273746fdc76
Triage: ready-for-agent

## Problem Statement

The Lock currently has a single flat data map called `tags`. A tag value can be a string, an integer, a float, a boolean, or a homogeneous list of one of those kinds. Consumers such as Actions programs, web playback helpers, and web cards must check the value kind, coerce with `tonumber` or `string`, or carry union types. Empty tag values are dropped on write and read, so a missing value and an empty value look the same.

Structured metadata that is not arbitrary nested JSON lives by convention under the object name `info`. The album and track `info` objects hold counts, durations, booleans, and codes. No Lock type owns that name or its value shape. Objects themselves are recursively stripped of empty strings, nulls, empty arrays, and empty objects. That transformation changes hook data and makes a hook value differ from the Lock value.

Compile tags run eagerly in undefined table order. A tag hook cannot read another tag, and there is no `info` section to read. Objects are lazy and have cycle detection, but only objects have that behavior. A hook that returns a non-finite number in a tag can fail before the Lock is written. A stored Lock with a valid JSON structure but a bad field value reports the same `Json` error as malformed JSON text.

The target model splits the flat value fields into text-only tags and typed scalar info fields, keeps objects as verbatim JSON, and gives all three maps the same computed-field behavior in the compile context. Lock parsing gains separate syntax and shape errors.

## Solution

Implement the target Lock value model, compile field model, declaration rules, and Lock error identifiers from the Lock, Compile, Discovery, Images, Stdlib, Logic, Locator, Configuration, Actions programs, and Playback design documents.

`tags` holds non-empty strings or non-empty lists of non-empty strings. `info` is a top-level field on every Entity and Node with typed scalar values or homogeneous scalar lists. `objects` holds JSON values as converted from the hook result, including empty strings, arrays, objects, and stored nulls. The compiler exposes `tags`, `info`, and `objects` as computed maps: any hook can read any field, each hook runs once, reads return copies, cycles report the full field chain, and force order is fixed. Invalid tag and info empty values fail. Lock read and validation use `Parse` for invalid JSON text and `Shape` for valid JSON with a bad shape, with one identifier for every failure class.

Programs, playback examples, and Lock consumers read album and track fields from `info` and text fields from `tags`. Existing Lock error naming, fixtures, generated docs, and glossary terms change with the model.

## User Stories

1. As a configuration author, I want a tag value to be a non-empty string or a non-empty list of non-empty strings, so that every tag read returns text without type guessing.
2. As a configuration author, I want a one-item tag list to stay a list, so that the Lock keeps the shape my hook returned.
3. As a configuration author, I want an empty string, empty list, empty object, or null in a tag to fail the compile, so that a missing value must be written as nil and bugs are loud.
4. As a configuration author, I want a number or boolean in a tag to fail the compile, so that typed data goes into the one typed section.
5. As a configuration author, I want to declare an `info` hook with a name matching the declaration name rule, so that info names stay portable and consistent.
6. As a configuration author, I want an info value to be a string, integer, finite float, boolean, or a homogeneous scalar list, so that `info` owns typed scalar data.
7. As a configuration author, I want an empty string, empty list, empty object, or null in an info value to fail, so that empty info values do not silently disappear.
8. As a configuration author, I want a number in an info value to be finite and fit signed 64 bits, so that it always survives JSON round trips.
9. As a configuration author, I want `info` to appear between `tags` and `objects` on Entity and Node records, so that Lock field order is a stable contract.
10. As a configuration author, I want `info` to be omitted when empty and pruned with an empty Node, so that Lock bytes carry no empty sections.
11. As a Lock consumer, I want `Tags.text(name)` to read a scalar tag and return absent on a list, so that callers that need one text value do not guess.
12. As a Lock consumer, I want `Info.text(name)` and `Info.number(name)` to share the documented conversion rules, so that number and text reads have one behavior on every Lock kind.
13. As a Lock consumer, I want an integer or digit string above the signed 64-bit limit to be absent from `Info.number`, so that oversized strings have a fixed result.
14. As a configuration author, I want an object hook value to become the JSON tree defined by Lua value conversion before it is cached, so that a reader and the Lock see the same tree.
15. As a configuration author, I want empty strings, empty arrays, empty objects, and stored nulls to stay in stored object JSON, so that objects are a true escape hatch.
16. As a configuration author, I want an object null in stored Lock JSON to read as an absent Lua key and never be written back from Lua, so that Null and absence have one documented Lua behavior.
17. As a configuration author, I want a non-finite number in an info or object hook result to fail with the shape error before value conversion, so that the error identifier and order are stable.
18. As a configuration author, I want any tag, info, or object hook to read any other field of its Entity or Node, so that derived fields do not depend on declaration order.
19. As a configuration author, I want each field hook to run at most once and cache nil, so that a field has one evaluation result for the compile.
20. As a configuration author, I want a table read to return a copy, so that mutating a local table cannot change another field or the Lock.
21. As a configuration author, I want a self-read or dependency cycle to fail with the full field chain, so that a cyclic configuration is easy to repair.
22. As a configuration author, I want reading an undeclared field to fail and writing a computed map to fail, so that typos do not become nil and fields enter only through declarations.
23. As a configuration author, I want `ctx.tags`, `ctx.info`, `ctx.objects`, and a Node's `ctx.parent` reserved, so that hook context fields cannot be overwritten.
24. As a configuration author, I want a Node context to start with `parent`, canonical `path`, optional `location`, and optional `item`, and to leave parent custom fields on `parent`, so that Node hooks see one stable context shape.
25. As a configuration author, I want root and Node compile force steps in a fixed order, so that the first failing unread hook is deterministic.
26. As a configuration author, I want a `tag`, `info`, or `object` method with a bad name or non-function hook to fail and name the owner, method, and name, so that DSL mistakes point at the declaration.
27. As a configuration author, I want a second call for one method and name to replace the earlier hook, and a name to repeat across methods, so that hook maps stay independent.
28. As a configuration author, I want the `image` method to have the same bad-name, non-function, cross-method name, and replacement rules, so that every hook method declares fields the same way.
29. As a configuration author, I want `nil` hook results to omit fields, and `pairs` over a computed map to force all fields in that map and yield copies of present values, so that Lua table habits work.
30. As a Lock reader, I want one error identifier for each failure class, including `Parse` for invalid JSON and `Shape` for valid JSON with bad fields, so that stored Lock failures are classifiable.
31. As a Lock reader, I want relative Entity and Node location paths to report `RelativeLocation` or `RelativeNodeLocation`, envelope mismatches to report `MediaTypeMismatch`, and locator syntax errors to report `InvalidTargetPath`, so that each invalid Lock has one identifier.
32. As an Actions program maintainer, I want `lyrics` and `rename` to read album and track info fields through the `Info.number` rule and fail naming the field on a bad value, so that wrong Lock types do not coerce silently.
33. As an Actions program maintainer, I want `rename` to require a scalar `tags.title` and fail naming the field for a list, so that filename construction has one input shape.
34. As an Action author following the playback examples, I want track number and disc number examples to read from track `info`, so that examples match the current Lock fields.
35. As a maintainer, I want the glossary to define `Info`, make `Tag` text-only, and keep `Object` as the structured JSON field, so that domain words match the target model.
36. As a maintainer, I want generated configuration docs, fixtures, and tests to stop using numeric tags and `objects.info`, so that the repository describes the current model.

## Implementation Decisions

- Move the Lock value model in `datamile-lock`: `Tags` holds only non-empty strings and non-empty string lists, with only a scalar `text` reader. Add a top-level `Info` type and field on `EntityLock` and `NodeLock` with its value rules, name rule, `text` and `number` readers, and omit-when-empty behavior. `Info` uses the old typed scalar/list value rules.
- Change `Objects` to keep values from Lua conversion without recursive stripping. Object keys still sort recursively for stable bytes. A stored null stays in Lock JSON, View trees, and clients, reads as absent in Lua, and is never written back by a hook.
- Validate hook results against Tags, Info, and Objects shapes before Lua-to-JSON conversion. A non-finite info or object hook result uses the shape error for its field. The conversion non-finite error stays for direct JSON and TOML conversion callers. Update the `Value conversion` contract in the stdlib design owner.
- Replace the Lock `Json` error identifier with `Parse` for invalid JSON text and `Shape` for valid JSON that breaks a field or value rule. Keep and define the full identifier map for `Read`, `Write`, `ReadOnly`, `RelativeLocation`, `RelativeNodeLocation`, `MediaTypeMismatch`, and `InvalidTargetPath`.
- Build the compile field model in the domain compile Lua bridge: reserved context names, computed maps for tags, info, and objects, first-read validation/caching including nil, fresh copies for table reads, one evaluation stack across all three maps, full cycle chains, undeclared-read errors, write errors, `pairs` forcing, and the documented fixed force order for root and node compiles. Hook shape errors name the media type or node owner and field. Object conversion result, not raw Lua table, is cached and readable.
- Add the `info` declaration method to media and node definitions with the shared Info name rule, replacement behavior, and cross-method name independence. Keep the same declaration error identifiers for `tag`, `info`, and `object`; assign the `image` method its error, name independence, and replacement rules in the Images design owner.
- Remove old Tag value rules, the old `TagValue` mixed-scalar model from the public contract, the `Tags.number` reader, empty-value stripping on objects, and the old `Json` error identifier. No compatibility path reads numeric or boolean tags or nested `objects.info`.
- Update Actions programs to read album and track numeric values through `Info.number`, document absent defaults, and reject list or wrong-kind values naming the field. Update the playback Action examples to read track numbers from `info`.
- Update Logic examples to point at the Lock tag shape owner. Add `Info` to locator vocabulary references.
- Update the Lock field order and Node pruning contract, the Node context starting fields and sort hook context, and the media/node declaration surface in the Domain schema and DSL code.
- Update glossary terms, generated configuration docs, fixtures, and existing Lock, compile, action, and playback tests. Do not keep a fallback to the old `objects.info` naming.
- This spec covers the Lock value fields, compile context and hook evaluation, declaration methods for tag/info/object, the image method declaration rules, Lock value errors, Actions program data reads, and their design documents. Path admission and the execution working directory belong to the path spec. View branch maps and web app changes belong to the view spec.

## Testing Decisions

- Tests assert external contracts: Lock JSON bytes and round trips, Lua hook results and errors, declaration failures, program CLI behavior, and Action Lock data. Do not assert private helper names, table layout, or error prose beyond the required identifiers.
- Test the Lock crate directly for: Tag string/list acceptance and empty/wrong-kind errors; Info field shape, name, readers, numeric limits, and value errors; Objects preserving empty and null values and sorting keys; field order and omission; error identifier mapping; image source path shape errors in the path spec.
- Test the domain compile through existing Lua config compile and integration seams for: tag/info/object cross-reads in both declaration orders, run-once caching including nil, copy-on-read isolation, cycle chains across all maps, undeclared reads, reserved-name writes, `pairs`, force and failure order for root and Node, Node context fields, object conversion and non-finite errors, and method declaration validation.
- Test Actions programs through their existing command behavior with Lock fixtures: absent defaults, valid digit strings and integers, list/boolean/negative/oversized values, and scalar versus list titles.
- Add integration coverage through existing compile, action, image, and web fixture seams where Lock JSON or config declarations changed. Update existing lock tests and fixture configs that return numeric or boolean tags or use `objects.info`.
- Keep tests scoped by crate and package: Lock unit tests, domain Lua and compile tests, integration action/program tests, and the relevant web tests changed by the view spec. Prior art is the existing Lock shape suite, compile hook tests, Action integration tests, and program unit tests.
- Include a stored Lock round-trip test for `Parse` versus `Shape` failures and for key-value-rule names, plus a test that a stored object null survives Lock write, View projection, and client display rules.

## Out of Scope

- Absolute path admission, path canonicalization, the execution working directory, `d.fs` resolution, image source path storage, and Lock path parser checks. The path spec owns these.
- The map-only View `branches` contract, View validation ordering, web View request construction, web tree consumption, and UI null display. The view spec owns these.
- Compatibility with old numeric or boolean tags, old `objects.info` reads, old `Json` identifier, old object stripping, or silent coercion in programs.
- Changes to Logic primitives, Filters, Orders, Facets, sorting semantics, or the View query model beyond the tag shape reference.
- New media types, new programs, or changes to MPD session tags.
- Changes to generated docs beyond the contracts changed here belong to the landing cleanup for this range.

## Further Notes

- This spec and the path and view specs share the design range above. This spec is the value and compile foundation; the view spec consumes `Info` fields from it. The path spec is independent of this spec except for shared Lock parser error identifiers.
- The design range also adds the changed-fact debt rule to the design process document. It changes review flow only and needs no product code.
- The landing commit updates `GLOSSARY.md` for `Tag`, `Info`, `Object`, and the Lock error terms, and updates generated docs and examples to the new field paths.
- If implementation finds a conflict between this spec and the design, stop and reopen design before editing code or this spec.
