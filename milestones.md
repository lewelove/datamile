# Datamile Milestones

This document describes the system design and architecture milestones I have in mind for Datamile.

## Lua Driven Manifest Engine

The `datamile manifest` should be a Lua function. It is designed to manifest data from physical filesystem state into plaintext files. The definition is:

```lua
d.manifest("name", {
  select = function(dir) return { dir } end -- example of default implementation
  write = function(dir) 
    return {
      path = "manifest_name.toml/json",
      content = "" or {} -- either string to validate and write verbatim or table to be serialized
    }
  end
})
```

The `select` runs first. It takes the directory path from `--dir` option in CLI call (defaults to `.`). It must return an array of directory paths. All paths are canonicalized by Rust and validated to be directories and exist.

Then for every directory path in this array runs `write`. It always returns Lua table containing two keys: `file` and `content`.

The file format to write will be inferred from the `file` path extension. We allow both TOML and JSON as valid extensions.

If JSON and returned Lua table -> serialize into a sorted standard JSON -> write to path
If JSON and returned a string -> check the string to be valid JSON -> write to path unchanged -> else throw error

Same with TOML

## `Tantivy` Based Full Text Search Engine

