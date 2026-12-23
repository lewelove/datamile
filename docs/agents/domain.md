# Domain Docs

How the engineering skills should consume this repo's glossary, generated docs,
ADRs, and design when exploring the codebase.

## Before exploring, read these

- **`GLOSSARY.md`** at the repo root.
- `docs/generated/`: the interface reference, one page per layer. Start at
  `docs/generated/README.md`, then read `config/` for the DSL and the Lock,
  `crates/` for the Rust boundaries, and `web/` for the daemon API. Read it when
  touching media, locks, or the daemon.
- **`docs/adr/`**: read ADRs that touch the area you're about to work in.
- **`design/`**: the future model of the whole codebase, grouped by area under
  `design/`. Read the docs for the area when writing a spec or cutting tickets
  for a change.

If `docs/adr/` doesn't exist yet, **proceed silently**. Don't flag its absence; don't suggest creating it upfront. `/domain-modeling` creates ADRs lazily only when a decision actually clears the bar.

## File structure

```
/
├── GLOSSARY.md
├── docs/
│   ├── adr/
│   │   └── 0001-example.md
│   ├── agents/
│   └── generated/
│       ├── README.md
│       ├── philosophy.md
│       ├── stdlib/
│       ├── config/
│       ├── crates/
│       ├── cli/
│       └── web/
├── crates/
├── actions/
└── interfaces/
```

## Glossary, design, and specs

`GLOSSARY.md`, `docs/`, and `docs/adr/` describe the code that exists today,
the present.

`design/` describes the codebase we intend to build, the future, including the
crates, `interfaces/`, and `actions/`. A design doc may
name concepts the glossary does not have yet, and maps each target term to the
current glossary term at first use. Only a design change edits it.

A spec under `specs/` describes the path from the present code to the design
for one change. It is disposable and may contradict the code and the glossary.
That is expected, not drift.

Update the glossary in the commit that lands the code change, never in a design
doc or a spec. A ticket whose work changes a domain term carries a glossary
line in its acceptance criteria, so the term and the code move together.

## Use the glossary's vocabulary

When your output names a domain concept in code, docs, a ticket, or a test name, use the term as defined in `GLOSSARY.md`. Do not drift to synonyms the glossary explicitly avoids.

A design doc or change spec may name a concept the glossary does not have yet. Map the target term to the current glossary term, and land the glossary change with the code. A concept that is outside the modeled design is either invented language (reconsider) or a real gap (note it for `/domain-modeling`).

## Flag ADR conflicts

If your output contradicts an existing ADR, surface it explicitly rather than silently overriding:

> _Contradicts ADR-0007 (example), but worth reopening because…_
