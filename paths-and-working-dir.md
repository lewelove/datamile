# paths-and-working-dir

design range: b4c73a617c0af1bc549340f58f732f96b91cc2ef..9f8508dac8e12c1de512352c2b04f273746fdc76
Triage: ready-for-agent

## Problem Statement

Compile paths currently mix several bases. `init` resolves through a configuration-directory lookup and sibling-directory fallback. Returned `select` paths are canonicalized, which quietly lets a relative path resolve through the process working directory. Node `select` string items resolve relative to the Entity root. Image source paths resolve relative to the Entity root when not absolute, and an image source path inside the Entity root is stored relative in the Lock. Those rules hide a base and make stored paths inconsistent.

`d.fs` calls always use the process working directory after `~` expansion. That makes `datamile eval` relative reads use the CLI process directory, but the same relative call in a compile hook depends on where the daemon started. Daemon Actions, interface launchers, Logic hooks, configuration evaluation, and worker VMs have no explicit execution base. Missing-path reads, `on_read`, memo keys, and dependency recording do not state one consistent resolved-path rule.

The target model separates two things. Paths that leave a hook for a Location or Lock source are absolute after optional `~` expansion and are canonicalized before keeping. `d.fs` arguments are easy to write relative to a simulated execution working directory that each scope sets explicitly. Every scope has a defined directory, and missing paths have a defined resolved path.

## Solution

Implement path admission for hook outputs and Lock paths, and implement the execution working directory for `d.fs` and child processes.

Media `init` and root `select` outputs are absolute after optional `~` expansion. Node path items and image sources follow the same absolute output rule. No hook resolves a relative output path against a parent directory. The engine canonicalizes an admitted absolute path, resolves `.`, `..`, and symlinks, and stores that canonical path in Locations, the compile context, and image source entries. The Lock parser checks absolute paths, including image source paths, and reports the proper error identifier.

Every Lua VM has one execution working directory set through the standard library seam. Relative `d.fs` paths resolve through `~` expansion, execution-directory join, lexical normalization, and longest-existing-prefix canonicalization. Existing paths canonicalize before reads, memo keys, and dependency recording. Missing paths keep a resolved absolute path, are never memoized, and follow each call's missing rule. Traversal returns absolute lexical entry paths. Configuration evaluation, discovery `select`, Entity compile and all its Nodes, CLI `x` and `eval`, interface `run`, daemon Actions, and Logic hooks each set the documented working directory.

## User Stories

1. As a configuration author, I want media `init` to accept an absolute path or a `~`/`~/...` path, so that I can use my home directory without a relative config base.
2. As a configuration author, I want a relative `init` to fail instead of resolving against the configuration directory, so that the scan root is explicit.
3. As a configuration author, I want media root `select` to return absolute paths or `~` paths, so that Entity roots do not depend on a process directory.
4. As a configuration author, I want a relative `select` result to fail naming the media type, `select`, and raw path, so that I can join manually.
5. As a configuration author, I want `select` results canonicalized before deduplication and nesting checks, so that symlink aliases collapse to one Entity root.
6. As a configuration author, I want Node `select` path items to be absolute or `~` paths, so that Node Locations do not resolve against the Entity root.
7. As a configuration author, I want a relative Node path item to fail naming the Node owner, `select`, and raw path, so that the error points at the hook.
8. As a configuration author, I want a physical Node `ctx.path` to be the canonical item path equal to its Location path, and a virtual Node to inherit the parent canonical path, so that hooks see one path value.
9. As a configuration author, I want image `sources` to contain absolute or `~` paths, and empty strings to skip, so that image inputs do not use an implicit Entity-root base.
10. As a configuration author, I want a relative image source to fail naming the owner, namespace, and path, so that the mistake is loud.
11. As a Lock consumer, I want every image `source.file.path` in stored Lock JSON to be an absolute canonical path, so that no reader must join it with an Entity root.
12. As a Lock reader, I want a relative or `~` image source path in a stored Lock to fail with `Shape` and name the Entity, namespace, and path, so that stored paths obey one rule.
13. As a configuration author, I want symlink paths returned by hooks to resolve to their target path before they enter the compile context or Lock, so that one real path appears everywhere.
14. As a configuration author, I want two symlinks to one directory or file to collapse by canonical path, so that duplicate owners behave by real path.
15. As a configuration author, I want relative `d.fs` paths in an Entity or any of its Nodes to resolve from the canonical Entity root, so that I do not spell out the album directory repeatedly.
16. As a configuration author, I want relative `d.fs` paths inside media root `select` to resolve from the canonical `init` directory, so that scanning uses the directory argument directly.
17. As a configuration author, I want relative `d.fs` paths in `init.lua` and required configuration chunks to resolve from the canonical configuration directory, so that configuration files can read sibling files easily.
18. As a CLI user, I want `datamile eval` relative `d.fs` paths to resolve from the directory that ran the command, so that one-off audio probes work from my shell directory.
19. As a CLI user, I want `datamile x` relative `d.fs` paths to resolve from the directory that ran the command, so that Actions keep the caller working directory.
20. As a daemon user, I want an Action called through `/api/x` to resolve relative `d.fs` paths from the canonical configuration directory, so that relative behavior does not depend on how the daemon started.
21. As an interface user, I want interface `run` relative `d.fs` paths and child processes to use the canonical configuration directory, so that launchers have a stable base.
22. As a Logic configuration author, I want Logic hook relative `d.fs` paths to use the canonical configuration directory, so that evaluation does not depend on daemon startup.
23. As a Lua author, I want `~` and `~/...` to expand to home and `~user` not to expand, so that tilde handling has one rule.
24. As a Lua author, I want an existing `d.fs` path to canonicalize symlinks before the read, memo key, `on_read`, and dependency path, so that one file has one key.
25. As a Lua author, I want a missing `d.fs` path to resolve its existing prefix canonically and keep the missing suffix absolute, so that `on_read` and dependency recording get a stable absolute path.
26. As a Lua author, I want a missing file never stored in the read memo and to follow `exists`, reader, and traversal missing rules, so that a missing result is not cached as a file result.
27. As a Lua author, I want a blank path to mean nil, empty string, or whitespace-only string and to skip path resolution, so that whitespace-only path names have a defined distinction.
28. As a Lua author, I want `d.fs.files` and `d.fs.dirs` to return absolute lexical entry paths under the resolved directory and keep a symlink entry's link path, so that `paths_only` returns usable absolute paths without losing entry names.
29. As a Lua author, I want `d.fs.roots` to resolve `dir` through the path rule and return canonical directories, so that discovery roots are canonical absolute paths.
30. As a Lua author, I want `d.fs.abspath` to use the execution working directory by default and resolve a relative or `~` `opts.cwd` against it, so that I can turn a working-directory path into an absolute output path.
31. As a Lua author, I want `d.system` to default child `cwd` to the execution working directory and resolve relative `cwd` and `~` against it, so that child tools share the hook base.
32. As a Lua author, I want `d.fs.abspath`, `d.system`, and all `d.fs` calls to stop reading the host process directory once a scope sets its execution working directory, so that behavior is independent of process launch directory.
33. As a Lua author, I want each scope to restore the previous execution working directory after a nested scope, so that one scope cannot leak its base to another.
34. As a Lock consumer, I want Entity records and owner lookup to store canonical Locations after index ingest, so that a noncanonical stored absolute path cannot leak into runtime ownership.
35. As a Lock consumer, I want stored Lock parser checks for Location paths and image source paths owned in one place, so that a relative or `~` path has one documented identifier.
36. As an Actions program maintainer, I want the shared cover lookup to use the absolute image source path from the Lock without joining the album directory, so that one path rule serves every action.
37. As a CLI user, I want `x` and `eval` to keep their existing local file flags and shell working-directory behavior, so that the new execution working directory does not break command usage.
38. As a maintainer, I want glossary, generated docs, fixtures, and tests to describe one absolute-path and working-directory model, so that examples do not teach implicit parent joins.

## Implementation Decisions

- Move path admission into the Locations design owner. Hook output paths for `init`, media root `select`, Node `select`, and image `sources` are absolute after expanding a leading `~` or `~/...`; relative paths fail and name owner, hook/field, and raw path. The engine canonicalizes the admitted path before keeping or passing it.
- Change media discovery: `init` no longer uses configuration-directory lookup or sibling fallback. Expand tilde, require absolute, canonicalize, and require an existing directory. Root `select` calls run with the canonical `init` directory as the execution working directory and must return absolute paths after optional tilde expansion.
- Change Node compile: string items no longer join the Entity root. They must be absolute after tilde expansion, canonicalize before Location and `ctx.path`, and fail for relative input. Node `ctx.path` is canonical item path for a physical Node and parent path for a virtual Node.
- Change image source handling: sources are output paths and must be absolute after tilde expansion; empty strings still skip. Store the canonical absolute path in the Lock image source entry. The Lock parser checks the path and reports `Shape` for relative or tilde paths. Remove album-dir joining from the shared cover lookup.
- Add the execution working directory as one per-VM state in `datamile-stdlib`. Add a host setter seam that sets an absolute canonical directory and restores the previous directory for nested scopes. A new VM copies the host process directory as its default. After a host sets it, `d.fs` and `d.system` no longer consult the process directory.
- Define the `d.fs` path pipeline in order: expand leading `~` or `~/...` (`~user` does not expand), join relative paths to the execution working directory, normalize `.` and `..` lexically, canonicalize the longest existing prefix and append any missing suffix. Existing paths are canonical. Missing paths are never memoized and follow existing missing rules. Blank paths (`nil`, empty, or whitespace-only) skip the steps and use each call's absent rule.
- Define working directories by scope: configuration evaluation uses the canonical configuration directory; media root `select` uses canonical `init`; Entity compile and every Node under it use the canonical Entity root; CLI `eval` and `x` use the CLI process working directory; daemon `/api/x` Actions use the canonical configuration directory; interface `run` uses the canonical configuration directory; Logic hooks use the canonical configuration directory.
- Update `d.fs` traversal: `files` and `dirs` resolve their directory through the path rule and return absolute lexical entry paths with symlink link names. `roots` resolves its directory and returns canonical directories. `abspath` defaults to the execution working directory; relative and tilde `opts.cwd` resolve against it. `d.system` defaults child `cwd` to the execution working directory and resolves relative and tilde `cwd` against it.
- Update `d.fs` read memo and hooks: `on_read` receives the resolved absolute path. Existing files are keyed by canonical path. Missing files are not memoized. Compile dependencies record resolved absolute paths, canonical for existing files and canonical-prefix plus missing suffix for missing paths; the external dependency list is a sorted set of resolved absolute paths.
- Change Lock path parsing and ingest: Entity and Node Location checks map to `RelativeLocation` and `RelativeNodeLocation`; image source path checks map to `Shape`. Preserve the full Lock error identifier mapping. The compiler writes canonical paths. Index ingest canonicalizes an absolute stored path before keeping it in the Entity record and owner lookup.
- Remove old path behaviors: configuration-directory/relative `init` lookup, Entity-root joins for Node `select` and image sources, relative image source storage in the Lock, process-directory base for `d.fs` and default child processes, and relative path results from hook outputs.
- Update configuration, CLI, interface, action, logic, program, storage, and Lock docs that name path admission, working directories, path output errors, and cover lookup. Update glossary terms and generated docs for execution working directory and absolute stored paths.
- This spec covers path admission, stored image source paths, the execution working directory, `d.fs` and `d.system` path behavior, read memo and dependency paths, path-related Lock checks, and scope working directories. The Lock value fields, compile computed fields, error identifier set, programs' info field rules, and View branch maps/browser behavior belong to the other two specs in this range.

## Testing Decisions

- Test through external boundaries: path outputs from config hooks and programs, Lock JSON bytes and parse errors, `d.fs` Lua return values/errors, child process working directory observable via command output, and CLI/interface/Action behavior. Do not assert private path helper names or internal function layout.
- Unit-test filesystem path expansion and resolution for absolute, tilde, `~user`, parent segments, symlinks, missing prefixes, and symlink targets. Reuse the existing path utility tests as prior art.
- Test the standard library seam and `d.fs` behavior for `set_working_dir`, scope restore, relative and tilde resolution, blank paths, existing versus missing reads, `on_read` path, memo key and missing-file non-caching, `files`/`dirs` entry paths including symlink entries, `roots` canonical output, `abspath` with default and relative or tilde `opts.cwd`, and `d.system` default and relative `cwd`.
- Test discovery and compile through config load and compile seams: `init` absolute/tilde/relative errors; `select` working directory and output admission; `select` symlink dedup and non-directory/nesting checks; Node absolute/relative/missing paths; `ctx.path` and Location canonical values; image source admission, skip, external dependency, and absolute Lock path; missing `d.fs` dependency path recording and dirty checks.
- Test Lock parsing through stored Lock JSON for relative and tilde Entity/Node Location errors, `RelativeLocation` and `RelativeNodeLocation` identifiers, image source `Shape`, and canonicalization at ingest into Entity record and owner lookup.
- Add integration tests for scope working directories: evaluation of `init.lua` and required chunks, `datamile eval`, `datamile x`, daemon `/api/x` Action execution, interface `run`, and Logic hooks. Assert relative `d.fs` reads and `d.system` child directory observe the documented directory.
- Test the shared actions cover lookup with absolute image source paths and no album-directory join. Prior art is the existing action integration and cover resolution tests.
- Update existing fixture configs and Lock fixtures that use relative `init`, relative Node items, relative image sources, or process-directory assumptions. Keep tests scoped to the changed crates and integration test binaries.

## Out of Scope

- Tag/Info/Object value rules, compile computed fields, method declarations, and Lock error identifier definitions. The value/compile spec owns these.
- The View branches map, View validation order, web View request construction, web info display, and browser null handling. The view spec owns these.
- Configuration path settings that keep their own base, such as cache path resolution, MPD music directory, and media `init` only loses its config-directory fallback here.
- Changes to the watcher's watch-root or event rules beyond recording resolved missing dependency paths.
- Remote URL handling, MPD path translation, or non-Linux path syntax.
- Cross-version compatibility for old relative Lock paths or old config scripts that rely on implicit Entity-root or config-directory joins.

## Further Notes

- This spec and the value and view specs share the design range above. This spec owns path admission and the execution working directory. Lock error identifier names are defined by the value spec, and this spec assigns paths to `Shape` and the two relative Location identifiers.
- The landing commit updates `GLOSSARY.md` for canonical absolute path and execution working directory language, plus generated configuration, CLI, and Lock docs. Existing generated docs that show config-relative `init`, relative Node items, relative image sources, or process-directory `d.fs` examples change with this landing.
- If implementation finds a path rule conflict with the design, stop and reopen design before editing code or this spec.
