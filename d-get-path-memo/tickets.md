## #1: [ ] Remember parsed paths inside `d.get`

**What to build:**
Keep one table from path text to parsed steps inside the `d.get` module.
`parse_string` returns the remembered list when it has one, and otherwise
parses, stores and returns. Only string paths are memoized. The remembered list
stays local to the module and is only read.

Nothing outside the module changes. The argument check, the nil and empty path
behaviour, the literal key reads, the numeric segment rules and the `nil` result
for a missing step all stay as they are.

**Blocked by:** None.

**Status:** ready-for-agent

**Acceptance criteria:**
- [ ] The same path read twice returns the same value both times.
- [ ] A malformed path fails on its first call and on its second call.
- [ ] A path with numeric segments returns the same value on the second call.
- [ ] A list path still works after a string path has been read.
- [ ] Every existing `d.get` test passes without an edit.
- [ ] A benchmark over one real collection records the before and after times in the benchmark report beside the spec.
- [ ] `devenv shell -- lint`, `devenv shell -- tests` and `devenv shell -- build` pass.
