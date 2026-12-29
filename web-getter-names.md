# web-getter-names

design range: none
Triage: ready-for-agent

This spec covers the web getter names and the web lint guard in Band 2 item 9.
It follows `CODING_STANDARDS.md` with no design change.

## Problem Statement

Nine web functions use a `get` prefix: `getSocketUrl`, `getThumbnailUrl`,
`getDiscDuration`, `getChroma`, `getTextCanvas`, `getEmptyCoverCanvas`,
`getAlbumAt`, `getRowY`, and `getVisibleIndices`. The naming standard says to
name accessors after the value they return.

The repository lint guard checks the `get_` prefix only in Rust. Web functions
use camelCase, so the guard does not see them.

## Solution

Rename the nine functions after the values they return. Extend the lint guard
to reject `get` prefixed function declarations and method definitions in the
web app.

## User Stories

1. As a web maintainer, I want getter names to name their returned value, so
   that call sites read without decoding a prefix.
2. As a maintainer, I want the lint guard to reject `get` prefixed functions in
   the web app, so that the naming rule has one guard for every language.
3. As a web user, I want the renames to keep behavior unchanged, so that no
   playback, layout, or cover behavior changes.

## Implementation Decisions

- Rename the nine functions to value names: `socketUrl`, `thumbnailUrl`,
  `discDuration`, `chroma`, `textCanvas`, `emptyCoverCanvas`, `albumAt`, `rowY`,
  and `visibleIndices`.
- Update every call site and test import to the new names.
- Extend the lint guard script with a check for web function declarations and
  method definitions whose name starts with `get` followed by an uppercase
  letter. Match declarations and method definitions, not calls to browser or
  WebGL APIs such as `getContext` or `getUniformLocation`.
- Keep the existing Rust `fn get_` guard.
- Do not change function bodies or return values.

## Testing Decisions

- Rely on the existing web test suites for cover URLs, queue durations, shader
  colors, album grid layout, and cover canvas behavior.
- Run the web type check and lint after the renames.
- Run the repository lint guard and check that a sample web function named
  `getValue` fails the guard. A sample call such as `gl.getUniformLocation(...)`
  must pass.
- Existing web tests and the `lint-guards` script are prior art.

## Out of Scope

- Other naming rules such as vague `handle` verbs.
- Renaming external API methods such as `getContext` or `getElementById`.
- Any change to web state ownership. That belongs to
  `web-state-encapsulation.md`.
- Other lint guard rules.

## Further Notes

- This spec covers Band 2 item 9.
- It has no design range change. The naming rule is in `CODING_STANDARDS.md`.
