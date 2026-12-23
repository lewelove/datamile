# retire-legacy-references

## Problem Statement

After the feature and retirement changes land, repository documents, generated
references, benchmarks, fixture configs, and comments still carry old names and
old contracts. The target design cannot name those old things because it states
only the target model.

Remaining old references include Grouper and `groups` terminology for Facets,
the `Action map` term, `Playable URI` and playback wording, old socket frame
names, old View and Preset shapes, old `/api/media` read routes, and old config
helper names in generated docs. Benchmarks and fixtures also use old Preset,
Grouper, and socket shapes. This cleanup needs one explicit work record.

## Solution

Sweep the repository after the feature and retirement changes land.

Rewrite generated docs, glossary terms, benchmarks, fixtures, and stale comments
to the target model. Remove old route, frame, term, and DSL references outside
the historical branches `specs/`, `notes/`, `exp/`, and Git history. Update ADRs
where a route or symbol they name changed, or add a superseding ADR when the
decision text must stay as history.

## User Stories

1. As a documentation reader, I want generated configuration docs to describe Filter, Order, Facet, Presets, and Actions in the target terms, so that config examples match current behavior.
2. As a documentation reader, I want generated web docs to describe `/api/init`, `/api/view`, `/api/x`, `/api/sessions`, and `/ws` in the target shapes, so that client authors see one current API.
3. As a documentation reader, I want generated crate docs to describe the current crate boundaries and types, so that internal docs match the code.
4. As a documentation reader, I want the philosophy page to name current configuration helpers and concepts, so that it does not mention retired helpers.
5. As a glossary reader, I want `Facet` used instead of `Grouper`, and I want Logic manifest, Preset, View, and Action terms to match the target glossary, so that domain words stay stable.
6. As a glossary reader, I want Playable URI removed and owner or path language used instead, so that the glossary matches playback and location behavior.
7. As a benchmark user, I want the WebSocket benchmark to use the target init snapshot, Preset values, View request, and update frames, so that benchmark runs measure the target protocol.
8. As a benchmark user, I want benchmark docs to avoid Grouper terms and describe current frames, so that the benchmark is reproducible from its notes.
9. As a test maintainer, I want fixture configs to use Facet declarations and target Preset and Action fields, so that fixtures load under the target configuration loader.
10. As a test maintainer, I want stale test names, comments, and symbols that name old concepts cleaned up, so that the suite describes the current model.
11. As a maintainer, I want generated docs updated from the target source or hand-edited where no generator exists, so that docs cannot drift from current behavior.
12. As a maintainer, I want ADRs that name a retired route or symbol updated or superseded, so that decision records remain useful.
13. As a maintainer, I want no old route, frame, DSL, or glossary term left in the code branches outside `specs/`, `notes/`, and `exp/`, so that the branch tip describes only the target model.

## Implementation Decisions

- Update `GLOSSARY.md` to the target domain terms: Facet in place of Grouper, updated Logic manifest, Preset, View and Action definitions, no Playable URI entry, current Entity index wording, and updated relationships.
- Rewrite generated docs for configuration, web API, and crates from the current code and design. Cover the config logic, actions, and config pages; web init, view, ws, system, playback, media, and route index pages; and crate pages for domain, logic, MPD, and server. Update the philosophy page helper names and concepts.
- Update the WebSocket benchmark and benchmark README to use `INIT` snapshot fields, target Preset values, target View request fields, and target update frames. Remove Grouper and old frame assumptions.
- Update fixture configs that still use `d.grouper`, Grouper fields, old Preset fields, or Action label fields to the target configuration DSL.
- Sweep source, tests, docs, and benchmark comments for old names and contracts: Grouper, `groups` where it means Facet values, `ActionMap` and action label map, `MEDIA_UPDATED`, `LOGIC_UPDATE`, `MPD_STATUS`, `Playable URI`, old `/api/media` read routes, old `/api/playback` routes, old View request and response fields, and old Preset fields.
- Keep old terms where they are ordinary English or unrelated domain words, such as general groups in non-Logic prose, and keep them in `specs/`, `notes/`, `exp/`, and Git history.
- Update ADR references to retired routes or symbols where the current route or symbol changed. Add a superseding ADR when the original decision record must remain as written.
- Update the generated web route index and examples to the modeled routes. Include `/api/init`, `/api/view`, `/api/x`, `/api/sessions`, `/api/update`, `/api/identity`, `/api/reload`, `/api/reset`, `/api/state`, images, and `/ws` as their owning docs define them.

## Testing Decisions

- Run the full repository checks: format, lint, tests, and build. Fixture config load and generated docs checks are covered where existing tests or build steps cover them.
- Use an integration config load test for the updated fixture configs so old Grouper or Preset fields fail before landing.
- Run benchmark type check and benchmark smoke behavior where available so changed frame and Preset shapes compile and run.
- Add or update repository checks only where a stale reference is mechanically detectable without brittle prose rules. Use a final search sweep for terms and route names across the code branches and record the audited matches in the change notes or commit message.
- Test behavior through existing seams. Do not add unit tests for documentation text.

## Out of Scope

- Feature implementation belongs to `facet-preset-split`, `ws-view-subscriptions`, and `mpd-playback`.
- Media read route removal belongs to `retire-media-read-api`.
- Design changes are out of scope. If a design conflict appears, stop and discuss with the user.
- Historical branches `specs/`, `notes/`, and `exp/` are not rewritten.
- Unmodeled coverage gaps in `design/README.md` are not implemented here.

## Further Notes

- Blocked by `facet-preset-split`, `ws-view-subscriptions`, `mpd-playback`, and `retire-media-read-api`.
- The spec is a work description. It exists because `design/` states the target model and does not carry old names.
- `/code-review` reads this spec, the design, `CODING_STANDARDS.md`, and the diff. It does not read local tickets.
- If implementation shows that the design is unclear, contradictory, or impractical, stop and discuss with the user before editing design, this spec, or the code.
