# Round 2: the sidebar inside the View

> Superseded in part. The current contract is `specs/view-api`. Groups as
> positions stay; Formatters are deferred, so a response carries only `targets`
> and `groups`.

Decisions taken after round 1. The contract they produce is written in
`specs/view-api`; this file records why.

## The sidebar is a projection of the list

A View already returns the ordered **Targets**. A **Grouper** does not need a
second query: each indexed **Entity** already carries its bucket names per
**Grouper**, so the sidebar is one walk over the ordered result.

```
for (position, uid) in ordered_targets:
    for grouper in requested_groupers:
        for bucket in evaluated_logic[uid].groupers[grouper]:
            push position into group(grouper, bucket)
```

Three things follow, and they are the reason this shape won:

- the counts cannot disagree with the list, because they are the list;
- the positions come out for free, which a bitmap intersection could not give
  without a second pass;
- chaining is the same walk with one more key.

The old `build_grouper_items` intersected each bucket with the view mask. That
gave counts and no positions, and it could not nest.

## The group shape

- `groups` is an **ordered array**, not an object, because a sidebar has an order
  and a JSON object does not.
- Each group is `{ key, indices }`, where `indices` are positions in `targets`.
- Positions are **0-based**, because they index a JSON response array the client
  already holds. This is not the 1-based path convention, which indexes a
  **Lock** array that Lua also reads.
- Positions are ascending, so a group is already in the View's order.
- A group's count is `indices.length`, so there is no count field.
- Empty groups are omitted.
- The group order is the **Grouper**'s own order, not the View's.
- An **Entity** appears in every group its **Grouper** selected.
- An **Entity** with no bucket at a level is absent from that level; the config
  prevents that with an `Unknown` bucket.

## Chaining is the feature

`groupers` is a list from the start, even with one name, because a singular field
cannot become a list later without breaking every client.

A chain is a cross-tabulation: group by decade, then by year within each decade.
The response nests in the requested order, and **every level's positions point at
the top-level `targets`**, so a client never translates between levels.

Nesting multiplies entries when a **Grouper** returns several buckets per
**Entity**. That is correct and documented, not a bug.

## What this deletes

- The group endpoint, and `GROUP_REQUEST` / `GROUP_RESULT` on the WebSocket.
- `SHELF_REQUEST` / `SHELF_DATA`, because a **Shelf** is a **Filter** and an
  **Order**, and a client preset pairs them.
- The old grouped View response that carried entities inside groups.

One request now returns the list, the sidebar and the formatter values, and they
cannot disagree.

## Confirmed

1. Chaining is in scope for the first cut, in the shape and in the engine.
2. Group positions are 0-based.
3. `targets`, `groups` and `formatters` sit side by side in one response.
