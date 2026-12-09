# Logic evaluation: measured cost of each shape

## What was measured

The full-index logic pass over 953 stored `album.lock.json` files (9.5 MB
total) from `/mnt/library`, evaluated with the real config in
`~/.config/datamile`. Release build, same machine and same data for every row.
Each row times only the evaluation stage: the VM opens plus the Lua hooks. It
does not include discovery, the index upsert, or the cache rebuild.

23 of the 953 locks raise in a grouper hook, so the hook count is 930 in every
row.

## Results

| Shape | Wall time |
| --- | --- |
| Old chunked pool, 4 threads, one VM per chunk | 106.7 ms |
| Worker pool, 1 thread | 217.9 ms |
| Worker pool, 2 threads | 117.7 ms |
| Worker pool, 4 threads | 101.2 ms |

## What the numbers say

The two shapes are close on this collection: 101 ms against 107 ms. That is
expected, because this collection divides into four equal chunks, so a fixed
split has no imbalance for a shared cursor to fix.

The change is not a throughput win here. It is:

- one VM per thread instead of one per chunk, so a configured worker count far
  above the thread count can no longer open a VM per chunk;
- work stealing, which matters for a collection where one entity is much
  heavier than the rest;
- no fixed entity threshold, so the choice between the actor's warm VM and a
  pool follows this machine, this config and this data.

## Where the remaining time is

From the same session, on one thread:

| Stage | Time |
| --- | --- |
| Stored JSON to Lua tables | 72 ms |
| Lua hooks on a warm table | 63 ms |
| Index upsert | 9 ms |
| Cache rebuild | 11 ms |
| One VM open plus `init.lua` | 15 ms |

A 4-thread pass spends about 100 ms on evaluation, of which roughly 60 ms is
the four VM opens running concurrently and their config loads.

The largest single item inside the hooks is `d.get`: 36,214 calls at about
660 ns each, roughly 24 ms of the pass, because it re-parses its path string on
every call.

## Reproducing

`bench server` needs a running daemon whose config matches the collection, so
its numbers belong to the machine that serves that library:

```fish
devenv shell -- build
devenv shell -- bench server --runs 20
devenv shell -- bench ws --runs 20
```
