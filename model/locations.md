# Locations and owner uniqueness

Owns: Path admission, absolute Location paths, path owner uniqueness, and derived owner lookup.
Code homes: crates/datamile-lock, crates/datamile-domain, crates/datamile-logic, crates/datamile-server

A Location is the path from the Lock to the outside world. Every non-virtual
Location stores a canonical absolute path. The Lock parser checks that a path
is absolute; the compiler and index ingest canonicalize it. Owner entries
store the canonical path for lookup; the Entity record keeps the location path
as the Lock holds it. Within one Media
type, one canonical path has at most one non-virtual owner Target. Across
Media types, the same path may have one owner in each type.

## Path admission

A path that a hook returns for a Location or a Lock source is absolute
after expanding a leading `~` or `~/...`. `~user` is not expanded. A
relative path fails and names the owner, the field or hook, and the raw
path.

The engine canonicalizes the absolute path, resolving `.`, `..`, and
symlinks, before storing it or passing it to another hook. The canonical
path is the only form in the compile context, Locations, Lock image
sources, and Locks.

- `init` and media root `select` results follow `library/discovery.md`.
- Node `select` path items follow `library/compile.md`.
- Image `sources` follow `library/images.md`.
- Stored Lock paths are canonical absolute paths. The Lock parser refuses
  relative and `~` paths. Index ingest canonicalizes an absolute stored
  path before keeping it in the Entity record.

A `d.fs` call resolves its path argument against the execution working
directory; see `config/stdlib.md`. A path returned by `d.fs` becomes an
admitted path only when a hook returns it for a Location or Lock source.

## Absolute paths

An Entity root is an absolute directory. A Node Location of kind `file` or `dir` is also an absolute path. The compiler canonicalizes the selected target and stores the canonical absolute path for every target, including targets inside the Entity dir.

A Lock with a relative Node Location path is refused by the lock parser. The error names the Media type, the Entity id, the relative path, and says that the Lock must be recompiled. A stored `~` path is not absolute and fails the same check.

A file target outside the Entity dir still records an external dependency, so changing that file marks the Entity Dirty. The path stays absolute.

Absolute paths make Lock bytes depend on the host mount path. The Entity root has the same property.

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

The uniqueness check runs where Locks enter the Entity index. The index
upsert runs the check for every Entity that an Update pass ingest or a
Lock scan rebuild upserts. Discovery and Reload run no separate location
check; a Reload reuses the current index.

The affected Media types are built into the complete new index view before it is published. If a duplicate exists, the pass fails as a whole with one error that names the Media type, the canonical path, and both Targets. The previous Entity index stays active.

## Derived owner lookup

The server derives a lookup from canonical path to owner Targets from the current Entity index. An owner, written `OwnerTarget` in Rust code, is a Target `{ media, id, steps }`:

- An Entity root owner omits `steps`.
- A Node owner carries the steps from the Entity root to the Node, for example `["nodes", "track", 1]`.

An owner list is sorted by Target identity: Media type, then id, then steps,
all in byte string order. The Media type is unique inside one owner list.

Consumers that need owners derive them from the current index and include them in the state they send. A Reload or Update pass that changes a Location changes the next lookup result.

An unknown path and a remote URL both have an empty owner list. Locations cover local paths.

## Path lookup

The Entity index derives the owner lookup directly. A path lookup returns every owner, one per Media type, and the client chooses the owner for its own Media type. Actions resolve targets through the same owner uniqueness rule.

## Relative path rejection

The lock parser refuses a relative Node Location path. The error names the Media type, the Entity id, the relative path, and says that the Lock must be recompiled. Running Compile writes every non-virtual Location as a canonical absolute path.

## Boundaries

- Locations cover local paths. Remote URLs have an empty owner list.
- Path equality is exact after canonicalization.
- The client ranks owners across Media types. The server returns every owner.
- The word owner means a Target that owns the path.
