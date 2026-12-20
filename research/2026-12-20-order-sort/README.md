# Order sort: fastest Rust path under the final key rules

Date: 2026-12-20

Question: which Rust representation and sort path for Order keys is fastest
under the final rules in `specs/logic-model`, and which one must the
implementation use?

Short answer: use the compact adaptive hybrid. It stores each key as a small
fixed word list with dense ranks for low-cardinality values and precomputed
ASCII natural keys for high-cardinality strings. On 100,000 entities it cuts
the current sort path by 1.9x to 28x across the tested data shapes. The exact
measured pick is `compact-natkey-1024`, with one size switch: skip natural-key
building for small Orders because the key build cost is larger than the sort
saving below about 10,000 entities.

## Short list

1. Precompute the identity rank once. Sort all Entities by
   `(media_type, id)` natural order and store a `u32` rank per Entity. The
   comparator then breaks ties with one integer compare and does no id lookup.
2. Keep keyless Entities out of the sort. A keyless Entity is one with zero
   hook values, all-`nil` hook values, or an uncovered Media type. Iterate in
   identity order and append the keyless tail directly.
3. Use a compact adaptive entry. Each slot is one `u32` word. The top two
   bits hold the kind: missing, number, string, or nil. The lower bits hold a
   dense rank when the slot has at most 1024 unique values. A slot with more
   values keeps an index into a side list.
4. Precompute ASCII natural keys only for direct string slots. The key is
   an order-preserving byte string that compares exactly like
   `alphanumeric_sort::compare_str` for ASCII input. Non-ASCII strings fall back
   to `compare_str`.
5. Sort with radix when all slots are ranked. Start entries in identity
   order and run a stable LSD radix sort over the slot words. Equal keys keep
   identity order. When a slot is direct, use `sort_unstable_by` on the compact
   entries and break ties by identity rank.
6. The simpler compact path wins at 1,000 entities. At 1,000 entities the
   natural-key build cost is 1.7 ms to 3.5 ms for the whole build. At 10,000 and
   100,000 entities the natural key wins on almost every shape. Use natural
   keys when an Order covers at least 10,000 Entities, or accept the small
   extra cost at 1,000 and use one path everywhere.
7. Incremental update is much faster than a full rebuild. One changed
   Entity across all 12 Orders took 0.60 ms against 4,243 ms for a full rebuild
   in the same key representation. The current spec rebuilds caches in
   `apply_evaluations`, so treat incremental update as a separate spec change,
   not part of the first sort slice.
8. Rayon across Orders scales on this machine. The simple SmallVec path
   with Rayon took 1,578 ms against 4,213 ms sequential on 100,000 mixed
   entities. `specs/logic-runtime` lists parallelising `build_cache` as out of
   scope. Record this result, but do not plan it unless the spec changes.

## What to implement

The measured winner is the compact adaptive hybrid with these pieces.

- Precompute `identity_rank: Vec<u32>` in `TypeIndex` whenever the Entity set
  changes. Sort once by natural `(media_type, id)` order.
- For each Order, iterate Entities in identity order. Partition keyed and
  keyless entries. The keyless list is already in identity order.
- Build one compact entry per keyed Entity. The harness uses 24 bytes: five
  `u32` slot words plus the identity rank. The harness caps keys at five slots.
  Production must support longer tuples, for example with `SmallVec<[u32; 5]>`
  or a spill list.
- Use one pass per Order to collect unique values per slot. Use a fast hash map.
  Stop interning a slot when it reaches 1024 unique values. Keep the values
  collected before the switch as the start of the direct list, then append
  later values without dedup.
- Assign dense ranks per slot in kind order: missing, then numbers, then
  strings, then nil. This makes the raw `u32` word compare correct for every
  ranked slot.
- For direct string slots, build an ASCII natural key once per string value.
  The key encodes non-digit characters as `byte + 1`, digit runs as a marker in
  the gap between `0` and `9` plus big-endian significant length and digits, an
  end marker, then big-endian leading-zero counts. Byte compare of two keys
  equals `compare_str` for ASCII. Non-ASCII strings use `compare_str`.
- Sort with stable LSD radix sort when every slot is ranked. Use 8-bit digits
  and skip passes whose digit is constant. Otherwise use `sort_unstable_by`
  over compact entries and break ties by identity rank.
- At the measured threshold, skip natural-key building when an Order has fewer
  than 10,000 keyed Entities. Use the compact path without natural keys there.

## Final data

The main matrix used warmup 1 and 3 repeats at 100,000 Entities, and warmup 1
and 5 repeats at 1,000 and 10,000 Entities. The raw TSV files in `results/`
contain min, median, p95, max, build, sort, allocation count, and peak bytes.

### 1,000 and 10,000 Entities, median milliseconds

| Scenario | Baseline | SmallVec direct | Compact | Compact + natural key | Speedup |
| --- | ---: | ---: | ---: | ---: | ---: |
| 1k-3slot | 23.5 | 12.8 | 12.2 | 13.9 | 1.69x |
| 1k-1slot | 20.6 | 10.4 | 4.5 | 5.2 | 3.97x |
| 1k-5slot | 23.6 | 14.3 | 18.0 | 21.5 | 1.10x |
| 10k-3slot | 395.0 | 240.1 | 151.3 | 135.3 | 2.92x |
| 10k-1slot | 368.2 | 171.3 | 64.2 | 58.8 | 6.26x |
| 10k-5slot | 398.3 | 309.4 | 177.7 | 175.0 | 2.28x |
| 10k-unique | 345.3 | 208.1 | 202.2 | 184.9 | 1.87x |
| 10k-repeated | 457.8 | 275.1 | 44.2 | 44.5 | 10.29x |
| 10k-half-keyless | 402.5 | 103.0 | 71.8 | 70.5 | 5.71x |
| 10k-mostly-keyless | 486.5 | 19.9 | 20.2 | 22.1 | 22.02x |
| 10k-20orders | 667.3 | 401.4 | 249.3 | 226.9 | 2.94x |

### 100,000 Entities, median milliseconds

| Scenario | Baseline | SmallVec direct | Compact | Compact + natural key | Speedup |
| --- | ---: | ---: | ---: | ---: | ---: |
| 100k-3slot | 6722.2 | 4235.6 | 2751.6 | 2160.9 | 3.11x |
| 100k-1slot | 6759.8 | 2955.0 | 1360.4 | 1099.8 | 6.15x |
| 100k-5slot | 6484.4 | 5624.8 | 2960.9 | 2461.0 | 2.63x |
| 100k-unique | 5470.1 | 3410.6 | 3609.8 | 2854.1 | 1.92x |
| 100k-repeated | 7811.1 | 4561.9 | 780.8 | 781.9 | 9.99x |
| 100k-half-keyless | 7562.0 | 1964.0 | 1311.5 | 1077.0 | 7.02x |
| 100k-mostly-keyless | 8795.0 | 389.9 | 326.4 | 309.6 | 28.41x |
| 100k-20orders | 11322.9 | 7031.0 | 4527.8 | 3605.7 | 3.14x |

### Winner phases and memory at 100,000 Entities

| Scenario | Build ms | Sort ms | Allocs | Peak MB |
| --- | ---: | ---: | ---: | ---: |
| 100k-3slot | 895.0 | 1265.7 | 1350 | 18.6 |
| 100k-1slot | 480.0 | 619.5 | 464 | 15.6 |
| 100k-5slot | 1215.4 | 1245.6 | 1920 | 27.0 |
| 100k-unique | 1037.7 | 1816.2 | 2015 | 35.4 |
| 100k-repeated | 589.2 | 192.8 | 762 | 9.2 |
| 100k-half-keyless | 561.2 | 516.0 | 1494 | 12.6 |
| 100k-mostly-keyless | 239.7 | 69.8 | 1434 | 8.8 |
| 100k-20orders | 1521.0 | 2084.4 | 2307 | 22.6 |

### Winner min, median, p95, max at 100,000 Entities

| Scenario | Min ms | Median ms | p95 ms | Max ms |
| --- | ---: | ---: | ---: | ---: |
| 100k-3slot | 2159.1 | 2160.9 | 2162.5 | 2162.5 |
| 100k-1slot | 1099.6 | 1099.8 | 1100.0 | 1100.0 |
| 100k-5slot | 2460.0 | 2461.0 | 2462.9 | 2462.9 |
| 100k-unique | 2849.6 | 2854.1 | 2871.8 | 2871.8 |
| 100k-repeated | 781.5 | 781.9 | 782.1 | 782.1 |
| 100k-half-keyless | 1076.4 | 1077.0 | 1078.1 | 1078.1 |
| 100k-mostly-keyless | 309.1 | 309.6 | 311.0 | 311.0 |
| 100k-20orders | 3604.0 | 3605.7 | 3605.8 | 3605.8 |

## Candidate hill climb on 100k-3slot

This table used warmup 1 and one measured repeat. Treat it as an exploratory
comparison, not a final timing. The matrix above has the repeated runs.

| Candidate | Median ms | Build ms | Sort ms | Allocs | Peak MB |
| --- | ---: | ---: | ---: | ---: | ---: |
| baseline | 6734.1 | 1496.8 | 5237.2 | 3735749 | 24.2 |
| flat-vec | 5382.4 | 510.6 | 4871.8 | 1200205 | 15.8 |
| smallvec3 | 4213.1 | 447.6 | 3765.4 | 205 | 17.4 |
| smallvec5 | 4482.5 | 493.7 | 3988.8 | 205 | 23.7 |
| smallvec-index | 5089.6 | 501.6 | 4559.5 | 409 | 24.6 |
| id-string | 4700.4 | 494.6 | 4205.7 | 205 | 23.7 |
| intern-compare | 6454.9 | 5941.8 | 513.0 | 425 | 28.9 |
| packed | 6286.6 | 6086.6 | 199.9 | 658 | 10.1 |
| radix | 6290.3 | 6097.4 | 192.4 | 670 | 10.1 |
| hybrid-1024 | 3586.8 | 1206.6 | 2380.1 | 455 | 23.7 |
| compact-1024 | 2731.6 | 722.1 | 2009.3 | 705 | 10.4 |
| compact-natkey-1024 | 2162.1 | 897.2 | 1264.6 | 1350 | 18.6 |
| msd | 4449.8 | 493.5 | 3928.8 | 70886 | 30.5 |
| rayon-orders | 1577.6 | 0.0 | 0.0 | 205 | 79.1 |

Findings from the hill climb:

- Flat `Vec` keys beat the recursive baseline but lose to SmallVec because
  every key allocates its own slot vector.
- SmallVec with 3 slots beats 5 slots on 3-slot data because entries move fewer
  bytes. Sorting indices was slower than moving entries.
- Identity rank beats natural id string compare. On 10,000 mixed Entities the
  ablation saved about 6 percent.
- Eagerly interning every slot wastes time on slots that the sort never reaches.
  The adaptive compact path interns only low-cardinality slots.
- The lazy MSD bucket sort lost because it allocated maps and count arrays per
  bucket. Its allocation count was 70,886 against 1,350 for the winner.
- Natural keys pay for their build cost at 10,000 and 100,000 Entities. The
  compare table shows the sort phase drop from 2,009 ms to 1,265 ms on
  100,000 mixed Entities while build rises from 722 ms to 897 ms.
- Threshold 1024 and threshold 4096 tied on 100,000 mixed Entities (2,203 ms
  against 2,212 ms). Threshold 256 lost (2,891 ms) because more slots became
  direct.
- The natural key comparator passed a self-test against `compare_str` on fixed
  samples, 20,000 random pairs with Unicode, and 5,000 random ASCII pairs.

## Incremental update

Scenario: 100k-3slot, all 12 Orders, same owned natural-key representation.
The full rebuild row builds and sorts all keys from scratch. The other rows
change that many Entities across all Orders by binary-search remove and insert.

| Operation | Min ms | Median ms | p95 ms | Max ms |
| --- | ---: | ---: | ---: | ---: |
| full rebuild | 4238.1 | 4243.1 | 4358.3 | 4358.3 |
| k=1 changed | 0.42 | 0.60 | 0.64 | 0.64 |
| k=10 changed | 5.24 | 5.59 | 5.88 | 5.88 |
| k=100 changed | 52.46 | 53.70 | 54.27 | 54.27 |

The incremental path needs stable per-Entity keys. The ranked compact path
assigns ranks from the whole Order, so it cannot update one Entity without
recomputing ranks. The incremental harness therefore uses owned natural keys
and direct compare. Its full rebuild is 4.24 s against 2.16 s for the ranked
winner. Even with that slower base representation, one changed Entity is about
7,000 times faster than a full rebuild.

## Machine and data

Everything ran on one machine.

- CPU: AMD A6-7310 APU with AMD Radeon R4, four cores, 1.0 to 2.0 GHz, x86_64.
- RAM: 6 GiB.
- Toolchain: Rust nightly from `devenv`.
- Real input: 953 `album.lock.json` files at
  `/run/media/lewelove/x2000/backup-everything/FB2K/Library Historyfied/`,
  read-only.
- Synthetic data: fixed-seed datasets built from the real album ids and tag
  strings. Sizes are 1,000, 10,000, and 100,000 Entities. Default is 12 Orders.
  The 5-slot scenarios use 10 Orders. The 20-order scenarios use 20 Orders.
  String modes are mixed, repeated, and unique. Keyless modes are all keyed,
  half keyless, and mostly keyless (90 percent keyless). All benchmark Entities
  use Media type `album`.
- Timing noise: the laptop load moved between runs. Absolute milliseconds
  differ from run to run. The ratios are the useful result.

## Method

The harness is in `rust/sortbench`. It reads the real lock files, builds each
scenario once, and checks every candidate result against the current recursive
`SortKey` path on the warmup run. It measures total time with `Instant`, sums
build and sort phases inside each candidate, and counts allocations and peak
live bytes with a global allocator wrapper. The wrapper adds one relaxed atomic
load per allocation, the same cost for every candidate.

The baseline copies the current `cache.rs` path: `HashMap` lookups per Entity
and Order, recursive `SortKey` clones, `sort_by`, and natural id lookup inside
the comparator. The candidates read an order-major compact source, so their
speedup includes both the representation change and the sort change. The
`smallvec3`, `id-string`, and `compact-1024` rows show the separate effects.

The harness keeps all experiment code out of the workspace. Every candidate
uses the same final comparator rules: number before string before nil, shorter
prefix first, identity tie-break, and keyless tail.

## Caveats and not measured

- The 100,000 final matrix used 3 repeats. Its p95 equals the max in several
  rows. The hill-climb table used one repeat.
- The data is synthetic and derived from real locks. The harness does not run
  Lua hooks, decode locks, build bitmaps, or swap caches. It measures the sort
  path only.
- The compact candidate caps keys at 5 slots. Production must handle longer
  tuples. The benchmark does not measure that spill path.
- Non-ASCII strings use `compare_str` fallback. The self-test checks equality,
  but no performance run uses a non-ASCII-heavy library.
- The incremental benchmark uses a different owned-key representation and does
  not count allocations or peak bytes. It also does not measure the cache swap
  contract.
- Rayon across Orders was measured on the simple SmallVec path, not combined
  with the compact winner. `specs/logic-runtime` lists parallelising
  `build_cache` as out of scope.
- The harness uses a small Fx-style hasher for candidate maps. Production can
  use an existing fast hasher or add one.
- No production code, tests, or spec changes were made in this research.

## Reproducing the data

The harness resolves dependencies offline and copies the workspace `Cargo.lock`
into the crate. Run it from a `devenv` shell:

```fish
cd /home/lewelove/dev/datamile
devenv shell -- bash exp/research/2026-12-20-order-sort/rust/run.sh \
  "/run/media/lewelove/x2000/backup-everything/FB2K/Library Historyfied!" \
  --selftest
```

The exact commands that produced `results/`:

```fish
cd /home/lewelove/dev/datamile/exp/research/2026-12-20-order-sort
devenv shell -- bash rust/run.sh \
  "/run/media/lewelove/x2000/backup-everything/FB2K/Library Historyfied!" \
  --scenario 1k-3slot --scenario 1k-1slot --scenario 1k-5slot \
  --scenario 10k-3slot --scenario 10k-1slot --scenario 10k-5slot \
  --scenario 10k-unique --scenario 10k-repeated \
  --scenario 10k-half-keyless --scenario 10k-mostly-keyless \
  --scenario 10k-20orders \
  --candidate smallvec3 --candidate compact-1024 \
  --candidate compact-natkey-1024 --repeats 5 --warmup 1 \
  > results/final-small.tsv

devenv shell -- bash rust/run.sh \
  "/run/media/lewelove/x2000/backup-everything/FB2K/Library Historyfied!" \
  --scenario 100k-3slot --scenario 100k-1slot --scenario 100k-5slot \
  --scenario 100k-repeated \
  --candidate smallvec3 --candidate compact-1024 \
  --candidate compact-natkey-1024 --repeats 3 --warmup 1 \
  > results/final-large-a.tsv

devenv shell -- bash rust/run.sh \
  "/run/media/lewelove/x2000/backup-everything/FB2K/Library Historyfied!" \
  --scenario 100k-unique --scenario 100k-half-keyless \
  --scenario 100k-mostly-keyless --scenario 100k-20orders \
  --candidate smallvec3 --candidate compact-1024 \
  --candidate compact-natkey-1024 --repeats 3 --warmup 1 \
  > results/final-large-b.tsv

devenv shell -- bash rust/run.sh \
  "/run/media/lewelove/x2000/backup-everything/FB2K/Library Historyfied!" \
  --scenario 100k-3slot \
  --candidate flat-vec --candidate smallvec3 --candidate smallvec5 \
  --candidate smallvec-index --candidate id-string \
  --candidate intern-compare --candidate packed --candidate radix \
  --candidate hybrid-1024 --candidate compact-1024 \
  --candidate compact-natkey-1024 --candidate msd --candidate rayon-orders \
  --repeats 1 --warmup 1 > results/compare-100k-3slot.tsv

devenv shell -- bash rust/run.sh \
  "/run/media/lewelove/x2000/backup-everything/FB2K/Library Historyfied!" \
  --scenario 100k-3slot --skip-baseline \
  --candidate compact-natkey-1024 --repeats 1 --warmup 0 --incremental \
  > results/incremental-100k-3slot.tsv
```
