#!/usr/bin/env bash
set -euo pipefail

ROOT="${LINT_GUARDS_ROOT:-$(git rev-parse --show-toplevel)}"
cd "$ROOT"

fail() {
  printf '\n' >&2
  echo "lint-guards: $1" >&2
  exit 1
}

if rg -n --type rust '\bfn get_[a-z]' crates actions; then
  fail 'name getters after the value'
fi

if rg -n -g '*.ts' -g '*.svelte' 'function get[A-Z]|^\s*get[A-Z][A-Za-z0-9_]*\s*\(' interfaces/web-app/src | rg -v 'getItem\('; then
  fail 'name web getters after the value'
fi

if rg -U -n --type rust 'allow\([^)]*clippy::(too_many_arguments|cognitive_complexity)' crates; then
  fail 'split the function; do not allow too_many_arguments or cognitive_complexity'
fi

if rg -n 'datamile-server' crates/datamile-domain/Cargo.toml; then
  fail 'datamile-domain must not depend on datamile-server'
fi

if rg -n '\btokio\b' crates/datamile-domain/Cargo.toml; then
  fail 'datamile-domain must not depend on tokio; the server owns async work'
fi

if rg -n 'datamile-lock|walkdir' crates/datamile-cache/Cargo.toml; then
  fail 'datamile-cache must not depend on datamile-lock or walkdir'
fi

if rg -n 'mlua|datamile-domain' crates/datamile-logic/Cargo.toml; then
  fail 'datamile-logic must not depend on mlua or datamile-domain'
fi

if rg -n --type rust 'trait MediaBackend' crates; then
  fail 'trait MediaBackend is deleted; call the concrete MediaEngine'
fi

if rg -n --type rust 'LogicEngine' crates/datamile-domain; then
  fail 'datamile-domain must not know LogicEngine; pass typed records'
fi

if rg -U -n --type rust '^\s*pub(?:\s*\(\s*crate\s*\))?\s+(r#)?\w+\s*:(?:.*\b(RwLock|Mutex)\b|\s*\n\s*[^\n]*\b(RwLock|Mutex)\b)' crates; then
  fail 'keep locks private; expose a domain method on the owner'
fi
