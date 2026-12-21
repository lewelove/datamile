# Web API helpers treat HTTP errors as success

- Severity: Must fix
- Area: Web app HTTP client
- Date: 2026-12-21T15:32:02+05:00
- Status: open

## Problem

Most helpers in `api.ts` return the parsed JSON body without checking
`response.ok`. A server error or missing resource becomes a resolved promise.
Callers think the Action, update, or playback command succeeded.

## Evidence

- `interfaces/web-app/src/api.ts:129` `executeAction` returns
  `response.json()` without a status check.
- `interfaces/web-app/src/api.ts:142` `updateMedia` does the same.
- `interfaces/web-app/src/api.ts:73`, `:97`, and `:118` have the same pattern
  for playback commands.
- `postView` already checks `response.ok` and throws the server error.

## Example

Calling `executeAction("missing")` gets a `404` with `{ "error": "Action
'missing' is not registered." }`. The function resolves with that object, so
the caller does not enter its `catch` path.

## Fix

Check `response.ok` in every helper. On failure, read the error body and throw
an `Error` with the server message and status, matching `postView`.

## Acceptance criteria

- Every helper in `api.ts` throws on a non-2xx response.
- Tests cover an error response for `executeAction` and one other helper.
- Callers no longer need to inspect returned error objects.
