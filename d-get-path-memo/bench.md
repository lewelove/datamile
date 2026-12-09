# `d.get` path memo: measured effect

## What was measured

The full-index logic pass over 953 stored `album.lock.json` files (9.5 MB
total) from `/mnt/library`, evaluated with the real config in
`~/.config/datamile`. Release build, same machine and same data for every row.
Each row times the evaluation stage only: the VM opens plus the Lua hooks. It
does not include discovery, the index upsert, or the cache rebuild.

Each cell is the best of three runs. 23 of the 953 locks raise in a grouper
hook, so the hook count is 930 in every row.

## Results

| Worker threads | Before | After | Change |
| --- | --- | --- | --- |
| 1 | 217.9 ms | 147.2 ms | −32% |
| 2 | 117.7 ms | 92.1 ms | −22% |
| 4 | 101.2 ms | 75.8 ms | −25% |

## Why the gain is larger than the call cost

A single call to `d.get` with a short path measured about 660 ns before the
change, and the pass makes 36,214 of them, which is roughly 24 ms. The saving
is three times that.

The extra comes from what the parse allocated. Every call built a step table,
and every segment came from `string.gmatch`, so the pass produced tens of
thousands of short-lived Lua objects. Remembering the steps removes those
allocations as well as the parse, and the garbage collector has far less to
sweep.

## What this means for a Reload

The evaluation stage is about 60% of a Reload on this collection. A 25 ms cut
on a four-thread pass is roughly 15% of the whole Reload, which is the largest
single win in the worker-pool series so far.

## Reproducing

The pass needs a config whose **Media roots** match the collection:

```fish
devenv shell -- build
devenv shell -- bench server --runs 20
devenv shell -- bench ws --runs 20
```
