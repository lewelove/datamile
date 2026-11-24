for AGENTS.md

Treat `/code-review` results that hurt (or contradict) natural tickets flow (while you move from one to another) as noise (apply judgment). pay much closer attention to review findings when finalizing the spec / last ticket.

run format, check, and scoped tests often; run full green gate only at the very end

treat ADRs as coding standard overrides

`review-inconsistent-naming` agent: checks all introduced names/keywords, asks do they follow and self-document what they actually are / are doing

think of do we need `you seem to be trying to use match for destructuring a single pattern` clippy error

make clean tests and source split by easy FS heuristic (e.g. filename) to filter them out when running repomix
