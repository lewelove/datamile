# One absolute path, one owner per Media type

## Problem Statement

A **Location** path is the boundary between Datamile and the outside world. An
**Action** reads `location.path` from a **Lock** and passes it to a player, a
file manager, or another program. Today a **Node** path is relative when the
target is inside the **Entity dir** and absolute when it is outside. So an
**Action** that wants one path must read the parent **Entity** location and join
the two values. The stored path shape depends on where the target sits.

When every physical path is absolute, one path can name several **Targets**.
The same file can be a **Node** in two **Entities**. A directory can be both an
**Entity** root and a **Node** location. One path can also match **Targets** from
different **Media types**. Without a rule, a path lookup returns many owners and
the client cannot choose one by **Media type**.

The current MPD bridge hides this problem with an album-owner preference. That
is a hidden rule in one bridge, not a property of the index. Every consumer that
maps a path back to data needs the same answer.

## Solution

Every non-virtual **Location** stores a canonical absolute path. This covers
every **Entity** root and every **Node** with a **Location**.

Inside one **Media type**, one canonical absolute path has at most one
non-virtual **Target**. That **Target** is either an **Entity** target or a
**Node** target. A second non-virtual **Target** in the same **Media type** with
the same path is an index error. The error names the **Media type**, the path,
and both **Targets**. The pass fails and the previous **Entity index** stays
active.

Across **Media types**, the same path can repeat. One directory can already
hold locks for two **Media types**. Nodes follow the same rule.

The server derives one lookup from path to owners. Each owner is a **Target**.
The invariant makes the `media` field unique inside one owner list. A client
picks the owner for its own **Media type**. The server does not rank owners.

## User Stories

1. As a config author, I want every **Node** **Location** to hold an absolute
   path, so that I never read the parent **Entity** location to find a file.
2. As an action author, I want `location.path` to be the value I pass to the
   outside world, so that one path works for MPD, mpv, a file manager, and a
   shell command.
3. As an action author, I want a value **Target** on a **Node** to give me the
   node and its absolute `location.path`, so that one request names one file.
4. As a client developer, I want one lookup from a path to its owner
   **Targets**, so that I can show a queue item or a file without a second
   query.
5. As a client developer, I want each owner list to have at most one entry per
   **Media type**, so that my client can pick the entry that matches the screen
   it is showing.
6. As an album client, I want to filter owners for the `album` **Media type**, so
   that I get one exact **Target** when the file is also owned by another
   **Media type**.
7. As a mixed-media client, I want every owner from every **Media type**, so that
   I can show all of them or choose my own order.
8. As a client developer, I want an unknown path to return an empty owner list,
   so that a file from outside the library stays visible without a fake owner.
9. As a collector, I want the same file to be a **Node** in two different
   **Media types**, so that one recording can belong to an album and to a
   separate recording catalogue.
10. As a collector, I want a duplicate path in one **Media type** to fail
    loudly, so that two entities cannot claim one file by accident.
11. As a collector, I want the error to name both **Targets**, so that I can fix
    the duplicate without searching the library.
12. As a collector, I want a **Node** path equal to its own **Entity** root path
    in the same **Media type** to fail, so that the one-owner invariant holds for
    every non-virtual **Location**.
13. As a collector, I want the same path in two **Nodes** of one **Entity** to
    fail, so that one entity cannot own one path twice.
14. As a collector, I want symlinks and `..` segments to compare as the same
    canonical path, so that two spellings of one file cannot pass as two owners.
15. As a collector, I want a **Lock** with a relative **Node** path to fail
    loudly, so that an old lock cannot keep the two-shape path rule alive.
16. As a collector, I want a clear message that the lock must be recompiled, so
    that the fix is one command and not a guess.
17. As a daemon maintainer, I want the uniqueness check to run when **Locks**
    enter the **Entity index**, so that scan, compile ingest, **Reset**, and
    **Reload** use one rule.
18. As a daemon maintainer, I want a failed check to keep the previous **Entity
    index**, so that one bad **Lock** does not publish half an index.
19. As a daemon maintainer, I want the owner lookup to be derived from the
    current **Entity index**, so that it cannot drift from the locks.
20. As a daemon maintainer, I want to delete the album-owner fallback and the
    **Playable** lookup, so that no bridge chooses an owner by a hidden rule.
21. As a daemon maintainer, I want the compiler to store canonical absolute
    paths for targets inside and outside the **Entity dir**, so that one rule
    replaces two branches.
22. As a daemon maintainer, I want an outside target to keep its hot-reload
    dependency, so that changing an external file still marks the **Entity**
    **Dirty**.
23. As a Logic author, I want `location.path` to stay a fixed **Lock** field, so
    that a locator or read can name it like any other field.
24. As a CLI user, I want `execute: false` to return the same locks, so that a
    local **Action** sees the same absolute `location.path` values.
25. As a player client, I want owner lists to come from the current index at
    frame build time, so that a **Reload** updates owners without a stored copy.
26. As a reader, I want one invariant that covers **Entity** roots and **Nodes**,
    so that I do not need to remember two path rules.

## Implementation Decisions

### 1. Every non-virtual Location path is absolute

An **Entity** root already requires an absolute directory. A **Node**
**Location** of kind `file` or `dir` now requires an absolute path too. The
compiler canonicalizes the selected target and stores the canonical path. It
no longer stores a path relative to the **Entity dir** when the target is
inside the root.

The **Location** fields stay the same: `kind`, `path`, and the file stats where
they apply. Only the path invariant changes. A **Lock** with a relative
**Node** path is refused by the lock parser. The error names the media type, the
entity id, and the relative path, and says that the lock must be recompiled.

A target outside the **Entity dir** still records an external dependency. The
path is absolute and the watcher still sees changes.

### 2. One owner per Media type

A non-virtual **Target** is an **Entity** target for an **Entity** root
**Location**, or a **Node** target for a **Node** with a **Location**. Two
paths are equal when their canonical absolute strings are equal.

For one **Media type**, one canonical absolute path maps to at most one
non-virtual **Target** across all **Entity** roots and **Nodes**. A duplicate
in the same **Media type** is an error. A duplicate across **Media types** is
valid.

The check covers:

- two **Entities** of one **Media type** with the same root path;
- two **Entities** of one **Media type** with the same **Node** path;
- one **Entity** with two **Nodes** on the same path;
- a **Node** path equal to an **Entity** root path in the same **Media type**.

An **Entity** root and a **Node** in another **Media type** can share a path.
Two **Nodes** in different **Media types** can share a path.

### 3. Check at index ingest

The check runs where **Locks** enter the **Entity index**. Scan, compile ingest,
**Update pass**, **Reset**, and **Reload** all call the same validation.

The index builds the complete new view for the affected **Media types** before
it publishes it. If a duplicate exists, the pass fails with one error that names
the **Media type**, the canonical path, and both **Targets**. It does not drop
one owner, keep the first, or publish a partial index. The previous **Entity
index** stays active.

### 4. Derived owner lookup

The server derives a lookup from canonical path to owner **Targets** from the
current **Entity index**. Owners are sorted by **Target** identity:
**Media type**, then id, then steps. The uniqueness rule makes the **Media
type** unique inside one owner list.

The lookup is not stored in a **Lock**, not stored in a player queue, and not
sent as a separate wire table. Consumers that need owners get them inline with
the path in their state. A **Reload** or **Update pass** that changes a
**Location** changes the next lookup result.

An unknown path has an empty owner list. The server does not invent an owner.

### 5. No Playable lookup

The **Entity index** builds no **Playable** lookup or playable URI list. The
MPD bridge picks no album owner. A path lookup returns all owners from the
current index, and the client decides which **Media type** it wants.

### 6. Target and locator shape

The action target shape is defined by `specs/api-x`. An owner is the action
target whose `steps` point at the **Entity** or **Node** that owns the
**Location**. An **Entity** root owner omits `steps`. A **Node** owner uses the
steps to the **Node**, for example `["nodes", "track", 1]`. `location.path` stays
inside the **Lock** under the fixed `location` section. A locator can name it.

### 7. Lock migration

Existing **Locks** with relative **Node** paths are not accepted. The user
recompiles them with the normal **Compile** path. The new **Locks** hold
canonical absolute paths for every non-virtual **Location**.

## Testing Decisions

A good test drives a real **Lock** or a real **Entity index** and asserts what a
caller sees: the stored path, the error text, or the owner list. It does not
inspect the lookup map or internal key types.

### Seam 1: compile and lock parse

Tests use a real configuration, a real **Entity dir**, and real files inside
and outside the root, including a symlink. They assert that every non-virtual
**Node** **Location** in the written **Lock** is a canonical absolute path. They
assert that a **Lock** with a relative **Node** path fails with an error that
names the entity and the path.

Prior art: the lock tests and the compiler tests in the domain crate.

### Seam 2: Entity index and Daemon

Tests load real **Locks** through the **Entity index** and the Daemon reset and
reload paths. They cover a duplicate path in one **Media type** failing with an
error that names both **Targets**, the previous index staying active, a duplicate
across two **Media types** succeeding, a **Node** matching an **Entity** root in
one **Media type** failing, and an owner list with one entry per **Media type**.
Each owner entry carries `media` and `id`. An Entity root owner omits `steps`. A
Node owner carries the steps to the Node.

The owner list is observed through the playback state frame defined by
`specs/mpd-actions`, not through a private lookup.

Prior art: the existing Daemon reset and reload tests and the `TestServer` and
`TestSocket` seams.

### Seam 3: CLI compile

A CLI compile over a fixture with a **Node** inside the root and a **Node**
outside the root writes absolute paths for both. The test asserts the lock JSON,
not the compiler internals.

Prior art: the existing CLI compile end-to-end tests.

## Out of Scope

- The action target wire shape. `specs/api-x` owns it.
- The **Action** contract. `specs/api-x` owns it.
- The `d.mpd` namespace and playback state. `specs/mpd-actions` owns them.
- How a mixed-media client ranks two valid owners from different **Media
  types**.
- Portable locks whose paths are relative to a media root. This spec keeps one
  absolute **Entity** root and absolute **Node** paths.
- Remote URLs as **Locations**.
- Case-insensitive filesystem comparison rules. Equality is exact after
  canonicalization.

## Further Notes

Absolute **Node** paths make lock bytes depend on the mount path. The **Entity**
root path already has that property, so this spec adds no new class of
portability problem. A later spec can make the **Entity** root relative if
portable locks become a goal.

The uniqueness rule is the same shape as **Entity** identity. An **Entity** key
is a **Media type** and an **Entity dir**. A non-virtual **Location** is a
**Media type** and a path. Both use the **Media type** as the scope where one
value must be unique.

The word "owner" in this spec means a **Target** that has the path. It is not a
new stored object.
