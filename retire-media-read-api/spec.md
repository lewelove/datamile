# retire-media-read-api

## Problem Statement

The server still exposes the old `/api/media` read routes. These routes return
Media type Entity counts, a list of Entity ids with `q` search rules, and one
Entity's Lock with optional `depth` truncation. The target API removes these
reads. Entity data reads use `POST /api/view` and `GET /api/init` lists declared
Media type names only.

Media type counts, the `q` search rules, and `depth` truncation have no target
route. Keeping the old routes leaves a second Entity read API, old docs, old
tests, and old web references alive.

## Solution

Retire the `/api/media` GET read surface after the View and init replacements
from `facet-preset-split` exist.

Remove counts, list, search, single Entity read, and `depth` truncation routes
from the router and handlers. Remove their route docs and route table entries.
Update tests that used those routes for setup or assertions to use the init
snapshot or `POST /api/view`. Update web comments and helpers that name the old
paths.

Keep the forced Compile command route `POST /api/media/{media_type}/update/{id}`
unless a later system-route change moves it. The Python action scripts call that
command route, and it is not an Entity data read.

## User Stories

1. As an HTTP caller, I want `GET /api/media` removed, so that Media type counts are not a separate route.
2. As an HTTP caller, I want `GET /api/media/{media_type}` removed, so that Entity listing uses `POST /api/view`.
3. As an HTTP caller, I want the `q` search rules removed, so that no route mixes Filter lookup and substring search outside the View model.
4. As an HTTP caller, I want `GET /api/media/{media_type}/{id}` removed, so that single Entity reads use View with `branches: [[]]`.
5. As an HTTP caller, I want `depth` truncation removed, so that tree shape comes from View `branches`.
6. As an HTTP caller, I want old media read paths to answer not found, so that stale clients fail clearly.
7. As a web app user, I want the app to use `POST /api/view` and `GET /api/init` only, so that it has one Entity read path.
8. As a web app maintainer, I want old media read path comments and helpers removed, so that tests and source no longer suggest a route that does not exist.
9. As a doc reader, I want the web media route page and route table updated or removed, so that docs match the server routes.
10. As a doc reader, I want ADR references to the old single Entity route updated or superseded, so that the decision record does not point to a dead route.
11. As a test maintainer, I want tests that used `/api/media` for setup or assertions moved to `/api/init` or `/api/view`, so that test behavior checks the target API.
12. As a configuration author, I want the forced Compile command route to keep working for the Python action scripts, so that retiring Entity reads does not break rename and lyrics actions.

## Implementation Decisions

- Remove the GET handlers and router entries for `/api/media`, `/api/media/{media_type}`, and `/api/media/{media_type}/{id}`. Remove their `q` parsing, Filter lookup, substring search, count aggregation, and `depth` truncation code.
- Keep `POST /api/media/{media_type}/update/{id}` as a command route. Its path and behavior stay unchanged in this spec. Action scripts that call it remain valid.
- Move all Entity data reads to `POST /api/view` and bootstrap declarations to `GET /api/init` per `http.md` and `view.md`.
- Remove the web app read helpers, types, comments, and tests that name the old media read paths. Playback and forced Compile calls to `/api/media/...` paths are outside this read retirement.
- Delete the generated web media route page. Update the web API route table in generated docs to list only modeled routes. Update old examples and route references in ADRs or add a superseding ADR when the decision text points to the removed route.
- Update tests that used the old routes for setup, counts, lists, search, single Entity detail, or depth truncation. Use `GET /api/init` for declared types and counts where valid, `POST /api/view` for Entity reads and lists, and keep forced Compile tests on the command route.
- No compatibility alias or redirect exists for the removed read routes. Their old paths answer not found.

## Testing Decisions

- Test at the daemon HTTP integration seam. Use a configured test server and assert that the removed GET routes answer not found.
- Assert that list and single Entity reads work through `POST /api/view`, declared Media type names come from `GET /api/init`, and forced Compile still works through its command route.
- Update existing daemon integration tests that used `/api/media` for counts, list, search, detail, or depth. Keep tests focused on user-visible responses, not removed helper names.
- Use web app API tests to assert no client code calls the removed read routes and that Entity reads call `POST /api/view`.
- Run the full repository checks so docs route references and fixture configs are caught where tests cover them.

## Out of Scope

- `POST /api/media/{media_type}/update/{id}` removal or move. It stays until a system route change moves it.
- New View, init, Facet, Preset, Action, and web data behavior belong to `facet-preset-split`.
- Fixed playback routes and playback actions belong to `mpd-playback`.
- Full generated docs, glossary, benchmark, and fixture cleanup belongs to `retire-legacy-references`.
- HTTP security, system control routes, and UI state sync are out of scope.

## Further Notes

- Blocked by `facet-preset-split`, which supplies the View and init replacements.
- The spec is a work description. Target API surface lives in `design/http.md` and `design/view.md`.
- `/code-review` reads this spec, the design, `CODING_STANDARDS.md`, and the diff. It does not read local tickets.
- If implementation shows that the design is unclear, contradictory, or impractical, stop and discuss with the user before editing design, this spec, or the code.
