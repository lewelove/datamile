# discogs-track-loop

design range: none
Triage: ready-for-agent

This spec covers the duplicate Discogs track-fill loop in the collect action.
It follows the existing collect behavior in `actions/programs.md` with no
design change.

## Problem Statement

The Discogs master fill path and the Discogs release fill path hold the same
track loop. Each loop reads a tracklist and fills the album data for every
track. A change to track number, title, or duration extraction must update both
copies, and the two copies can drift.

## Solution

Keep one private fill function that takes the title, date, artist credits, and
tracklist, and writes the album data. Both master and release paths call it.

## User Stories

1. As a collect user, I want master and release pages to produce the same album
   track fields, so that the source page type does not change the manifest.
2. As a collect maintainer, I want one track-fill loop, so that a track field
   change lands in one place.

## Implementation Decisions

- Add one private function that fills album title, date, artist credits, and
  tracks from the shared inputs.
- Call it from both the master fill path and the release fill path.
- Keep the existing track number, title, and duration extraction rules and
  output fields unchanged.
- Keep the existing missing-field handling unchanged.
- Delete the duplicate loop in both callers.

## Testing Decisions

- Rely on the existing collect tests for Discogs master and release parsing,
  including track fields and album fields.
- Add a missing master or release case only if one side lacks coverage for the
  shared output.
- Assert the produced album data, not the private helper call.
- Existing collect Discogs tests are prior art.

## Out of Scope

- Changing Discogs URL parsing, API requests, token handling, or cover fetch.
- Error propagation changes in Discogs parsing. Those belong to
  `actions-shared-errors.md`.
- The shared MusicBrainz move, which belongs to `actions-shared-errors.md`.

## Further Notes

- This spec covers the Discogs track-loop duplicate in Band 2 item 8.
- It has no design range change. `actions/programs.md` already owns the collect
  output fields.
