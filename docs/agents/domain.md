# Domain Docs

How the engineering skills should consume this repo's domain documentation when exploring the codebase.

## Before exploring, read these

- **`GLOSSARY.md`** at the repo root.
- `docs/generated/`: the interface reference, one page per layer. Start at
  `docs/generated/README.md`, then read `config/` for the DSL and the Lock,
  `crates/` for the Rust boundaries, and `web/` for the daemon API. Read it when
  touching media, locks, or the daemon.
- **`docs/adr/`**: read ADRs that touch the area you're about to work in.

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

## Glossary versus specs

`GLOSSARY.md` describes the code that exists today. A spec under `specs/`
describes a change that has not landed, so it may name concepts the glossary
does not have and may contradict a term the code still uses. That is expected,
not a drift.

Update the glossary in the commit that lands the code change, never in the spec
that proposes it. A ticket whose work changes a domain term carries a glossary
line in its acceptance criteria, so the term and the code move together.

## Use the glossary's vocabulary

When your output names a domain concept (in an issue title, a refactor proposal, a hypothesis, a test name), use the term as defined in `GLOSSARY.md`. Don't drift to synonyms the glossary explicitly avoids.

If the concept you need isn't in the glossary yet, that's a signal: either you're inventing language the project doesn't use (reconsider) or there's a real gap (note it for `/domain-modeling`).

## Flag ADR conflicts

If your output contradicts an existing ADR, surface it explicitly rather than silently overriding:

> _Contradicts ADR-0007 (example), but worth reopening because…_
