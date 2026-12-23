# Locations and owner uniqueness

A Location is the path from the Lock to the outside world. Every non-virtual Location stores a canonical absolute path. Within one Media type, one canonical path has at most one non-virtual owner Target. Across Media types, the same path may have one owner in each type.

## Absolute paths

An Entity root is an absolute directory. A Node Location of kind `file` or `dir` is also an absolute path. The compiler canonicalizes the selected target and stores the canonical absolute path. It never stores a path relative to the Entity dir, including for targets inside the Entity dir.

A Lock with a relative Node Location path is refused by the lock parser. The error names the Media type, the Entity id, the relative path, and says that the Lock must be recompiled.

A target outside the Entity dir still records an external dependency, so changing that file marks the Entity Dirty. The path stays absolute.

Absolute paths make Lock bytes depend on the host mount path. The Entity root already had that property. Portable locks with a relative root are outside this model.

## Owner rule

A non-virtual Target is either:

- an Entity root owner, whose Target steps are empty, or
- a Node owner, whose steps lead from the Entity root to the Node that holds the Location.

Two paths are equal when their canonical absolute strings are equal. Symlinks and `..` segments compare as the same path after canonicalization.

Within one Media type, one canonical path maps to at most one non-virtual Target across all Entity roots and Nodes. A duplicate in one Media type is an error. The error names the Media type, the path, and both Targets.

Across Media types, the same canonical path may have one owner in each Media type. The same file may be a Node in an `album` Entity and a Node in a separate recording catalogue, or an Entity root in a second Media type.

The rule covers:

- two Entities of one Media type with the same root path;
- two Entities of one Media type with a Node on the same path;
- one Entity with two Nodes on the same path;
- a Node path equal to an Entity root path in the same Media type.

A Node path equal to another Media type's Entity root is valid. A duplicate across Media types is valid.

## Check at index ingest

The uniqueness check runs where Locks enter the Entity index. Discovery, Compile ingest, an Update pass, Reset, and Reload all call the same validation.

The affected Media types are built into the complete new index view before it is published. If a duplicate exists, the pass fails with one error that names the Media type, the canonical path, and both Targets. It does not drop one owner, keep the first, or publish a partial index. The previous Entity index stays active.

## Derived owner lookup

The server derives a lookup from canonical path to owner Targets from the current Entity index. An owner is a Target `{ media, id, steps }`:

- An Entity root owner omits `steps`.
- A Node owner carries the steps from the Entity root to the Node, for example `["nodes", "track", 1]`.

An owner list is sorted by Target identity: Media type, then id, then steps, with natural string order. The Media type is unique inside one owner list.

The lookup is not stored in a Lock, not stored in a player queue, and not sent as a separate wire table. Consumers that need owners derive them from the current index and include them in the state they send. A Reload or Update pass that changes a Location changes the next lookup result.

An unknown path has an empty owner list. The server never invents an owner. A remote URL is not a Location and has no owners.

## No Playable lookup

The Entity index builds no separate Playable list or playable URI table. A playback bridge does not choose an owner by Media type on the server. A path lookup returns every owner, one per Media type, and the client chooses the owner for its own Media type. Actions resolve targets through the same owner uniqueness rule.

## Lock migration

A Lock that predates this rule and carries a relative Node path is not accepted. The error says to recompile it. Running Compile rewrites every non-virtual Location as a canonical absolute path.

## Boundaries

- Remote URLs are not Locations.
- Case-insensitive path comparison is not used. Equality is exact after canonicalization.
- The server does not rank owners across Media types. Ranking is a client choice.
- The word owner means a Target that owns the path. It is not a stored object.
