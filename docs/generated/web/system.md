# System routes

| Method | Path | Effect |
| --- | --- | --- |
| `GET` | `/api/identity` | what the Daemon serves |
| `POST` | `/api/reload` | reload the configuration and Logic manifest |
| `POST` | `/api/reset` | rebuild the Entity index from the Lock files |

## `GET /api/identity`

```json
{
  "config_path": "/home/me/.config/datamile/init.lua",
  "version": "0.1.0",
  "reload_error": null
}
```

| Field | Meaning |
| --- | --- |
| `config_path` | The canonical `init.lua` this Daemon serves. |
| `version` | The Daemon version. |
| `reload_error` | `null`, or why the last configuration reload failed. |

A CLI compares all three before it delegates work. A mismatch means the Daemon
serves another configuration, another version, or a configuration the disk no
longer matches.

A failed reload keeps the previous configuration, VM, index, MPD run, sample,
and session active, and stores the error here. The Daemon keeps serving, and
every CLI refuses to delegate.

## `POST /api/reload`

Reloads the configuration and the Logic manifest on demand. The route runs the
same steps as the Hot reload watcher, without the filesystem event and the
debounce delay.

1. Re-reads `init.lua` and runs Discovery.
2. Re-evaluates every Logic manifest hook over the stored Locks.
3. Swaps the config, Lua VM, Logic state, Entity index, and MPD service state,
   then applies the MPD reconcile rule.
4. Broadcasts `CONFIG_UPDATE` over `/ws` with the new revision. The same publish
   sends one `SESSIONS` frame after the View frames when the rebuilt session
   differs outside elapsed.

The body is empty. The response is `{ "status": "ok" }`.

One server commit gate orders Actions and reload commits. An Action holds the
read side for its whole run. A reload holds the write side while it swaps the
config, VM, Logic state, index, and MPD service, and while it builds the
publish payload.

- A reload that changes `server.host` or `server.port` answers `200` and then
  stops the Daemon. The next start binds the new address.
- A reload that fails answers `500` with `{ "error": "<message>" }`. The
  previous configuration, VM, index, MPD run, sample, and session stay active,
  and `GET /api/identity` reports the error in `reload_error`.

| Code | When |
| --- | --- |
| `200` | The reload finished. |
| `403` | The `Host` or `Origin` guard refused the request. |
| `500` | The reload failed. The previous configuration still serves. |

## `POST /api/reset`

Rebuilds the Entity index from every Lock file on disk.

- The response is `{ "status": "ok" }`.
- The Daemon broadcasts `CONFIG_UPDATE` with the new revision. The same publish
  sends one `SESSIONS` frame after the View frames when the rebuilt session
  differs outside elapsed.
- A rebuild that fails answers `500` with `{ "error": "<message>" }`.

The route does not compile anything. It reads the Locks the last pass wrote.

| Code | When |
| --- | --- |
| `200` | The Entity index was rebuilt. |
| `403` | The `Host` or `Origin` guard refused the request. |
| `500` | The rebuild failed. |

## Examples

```sh
# Compare a Daemon before delegating work.
curl -s http://127.0.0.1:8000/api/identity

# Rebuild the Entity index after a manual Lock edit.
curl -s -X POST http://127.0.0.1:8000/api/reset

# Reload the config and the Logic manifest after an edit.
curl -s -X POST http://127.0.0.1:8000/api/reload
```
