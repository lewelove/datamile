# `datamile compile`

```text
datamile compile <PATH> [--type <MEDIA_TYPE>] [--pretty]
```

Renders one or more Locks and prints them. It never writes a Lock file.

## Arguments

| Argument | Meaning |
| --- | --- |
| `<PATH>` | Required. A root Entity directory, a path inside one, or a path above one. |
| `--type <MEDIA_TYPE>` | Keep only this media type. |
| `--pretty` | Print the pretty Lock text. |

## What it does

1. Loads the configuration, validates the media schema and runs discovery.
2. Expands `~` in `PATH`, then canonicalizes it when the path exists.
3. Keeps every root Entity whose directory overlaps `PATH` in either
   direction. A path inside a root Entity matches it, and a path above several
   root Entities matches all of them.
4. Keeps only the requested Media type when `--type` is given.
5. Runs a preview Compile for each kept root Entity.

The preview Compile runs the same hooks as a real Compile, so images are
rendered into the cache. It does not write the Lock and does not record a State
entry.

## Output

One JSON document per kept root Entity, in discovery order.

- The default form is one compact line.
- `--pretty` prints the stored pretty text, over several lines.

The command prints nothing when no root Entity matches. That case is an error.

## Exit codes

| Code | When |
| --- | --- |
| `0` | Every kept root Entity rendered. |
| `1` | A load, a discovery or a Compile failed, or no root Entity matches. |
| `2` | The arguments did not parse, for example a missing `<PATH>`. |

A path with no matching root Entity fails with `no media root matches <path>`.

## What it does not do

- It does not take the instance lock, so it runs beside a Daemon.
- It does not read or write the Entity index.
- It does not touch the State entries, so the next Update pass sees the same
  dirty set as before.

## Examples

```sh
# One album, compact, one line.
datamile compile "~/music/Aphex Twin/SAW 85-92"

# Every album under the library, pretty, one document each.
datamile compile "~/music" --type album --pretty

# One root Entity from an explicit configuration directory.
datamile --config "$HOME/.config/datamile" compile "~/music/Selected"
```

The command expands a leading `~` itself, so a quoted path still works. The
`--config` directory is used as written, so let the shell expand it.
