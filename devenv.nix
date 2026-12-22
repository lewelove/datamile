{ pkgs, config, ... }:

let
  lyricsgenius = ps: ps.buildPythonPackage rec {
    pname = "lyricsgenius";
    version = "3.7.6";
    pyproject = true;

    src = ps.fetchPypi {
      inherit pname version;
      hash = "sha256-zQGrgZEz4o9RSYWmGXH8TcNXUcRSfmF+xJCROQ3cPJ4=";
    };

    nativeBuildInputs = [ ps.hatchling ];
    propagatedBuildInputs = [ ps.requests ps.beautifulsoup4 ];
    doCheck = false;
  };

  pythonEnv = pkgs.python3.withPackages (ps: [
    (lyricsgenius ps)
    ps.requests
    ps.beautifulsoup4
    ps.mutagen
    ps.xxhash
  ]);

  mkPyAction = name: scriptPath: pkgs.writeScriptBin name ''
    #!${pythonEnv}/bin/python3
    ${builtins.readFile scriptPath}
  '';

  pyLyrics = mkPyAction "lyrics" ./actions/python/lyrics/main.py;
  pyRename = mkPyAction "rename" ./actions/python/rename/main.py;
  pySearchCover = mkPyAction "search_cover" ./actions/python/search_cover/main.py;

  pythonActions = [
    pyLyrics
    pyRename
    pySearchCover
  ];
in
{
  languages.rust = {
    enable = true;
    channel = "nightly";
    version = "2026-10-22";
    components = [ "rustc" "cargo" "clippy" "rustfmt" "rust-analyzer" ];
  };

  languages.javascript = {
    enable = true;
    bun.enable = true;
  };

  languages.python = {
    enable = true;
    package = pythonEnv;
  };

  packages = with pkgs; [
    pkg-config
    openssl
    cargo-deny
    git
    ripgrep
    hyperfine
    curl
  ] ++ pythonActions;

  enterShell = ''
    export PATH="$PWD/interfaces/web-app/node_modules/.bin:$PATH"
  '';

  scripts.build.exec = ''
    set -euo pipefail

    ROOT=$(git rev-parse --show-toplevel)
    cd "$ROOT"

    # Just the artifacts: the binary and the actions it shells out to, which are
    # resolved as target/release/<name>. Add any new action crate to this list.
    cargo build --release \
      -p datamile \
      -p calculate_cover_metrics \
      -p collect \
      -p embed \
      -p musicbrainz_fetch \
      -p theme

    ln -sf "${pyLyrics}/bin/lyrics" "$ROOT/actions/lyrics"
    ln -sf "${pySearchCover}/bin/search_cover" "$ROOT/actions/search_cover"
    ln -sf "${pyRename}/bin/rename" "$ROOT/actions/rename"

    (cd "$ROOT/interfaces/web-app" && bun run build)
  '';

  scripts.check.exec = ''
    ROOT=$(git rev-parse --show-toplevel)
    cd "$ROOT"

    cargo check --workspace "$@"
    (cd "$ROOT/interfaces/web-app" && bun run check && bun run lint:logic)
  '';

  scripts.tests.exec = ''
    set -euo pipefail

    ROOT=$(git rev-parse --show-toplevel)
    cd "$ROOT"

    # Keep the tool caches reachable before HOME points at a scratch dir.
    export CARGO_HOME="''${CARGO_HOME:-$HOME/.cargo}"
    export BUN_INSTALL="''${BUN_INSTALL:-$HOME/.bun}"

    # Ambient overrides would leak the developer's config and MPD host into
    # every test, so a test could read or write the real library.
    unset DATAMILE_CONFIG_PATH MPD_HOST MPD_PORT

    # No test may touch ~/.config/datamile, ~/.cache/datamile or the instance
    # lock. Each test also builds its own TempDir for storage, library and
    # external files; this only closes the ambient home path.
    HOME=$(mktemp -d)
    export HOME
    trap 'rm -rf "$HOME"' EXIT

    cargo test --workspace
    (cd "$ROOT/actions/python/rename" && python3 -m unittest discover -p 'test_*.py')
    (cd "$ROOT/interfaces/web-app" && bun run test && bun run lint)
  '';

  scripts.bench.exec = ''
    set -euo pipefail

    ROOT=$(git rev-parse --show-toplevel)
    cd "$ROOT"

    bun "$ROOT/benchmarks/bench.ts" "$@"
  '';

  scripts.format.exec = ''
    set -euo pipefail

    cargo fmt --all "$@"
  '';

  scripts.lint.exec = ''
    set -euo pipefail

    ROOT=$(git rev-parse --show-toplevel)
    cd "$ROOT"

    cargo fmt --all --check
    cargo clippy --workspace --all-targets -- --deny warnings
    (cd "$ROOT/interfaces/web-app" && bun run lint && bun run format:check)

    # The benchmark scripts use the web app's TypeScript and Bun types.
    "$ROOT/interfaces/web-app/node_modules/.bin/tsc" \
      --noEmit -p "$ROOT/benchmarks/tsconfig.json"

    if rg -n --type rust '\bfn get_[a-z]' crates actions; then
      printf '\n' >&2
      echo 'lint: drop the get_ prefix, name the getter after the value' >&2
      exit 1
    fi

    # A reason string does not make a complexity suppression safe. The bound
    # stays, so the function must be split instead of hidden behind an allow.
    # `--multiline` catches an allow split across lines. The pattern has no `#`
    # anchor, so `#![allow(...)]` and `cfg_attr(..., allow(...))` also fail.
    if rg -U -n --type rust 'allow\([^)]*clippy::(too_many_arguments|cognitive_complexity)' crates; then
      printf '\n' >&2
      echo 'lint: split the function; do not allow too_many_arguments or cognitive_complexity' >&2
      exit 1
    fi

    # Fails when one manifest reaches a crate it must sit below.
    guard_manifest() {
      local manifest=$1 pattern=$2 message=$3
      if rg -n "$pattern" "$manifest"; then
        printf '\n' >&2
        echo "lint: $message" >&2
        exit 1
      fi
    }

    guard_manifest crates/datamile-domain/Cargo.toml \
      'datamile-server' 'datamile-domain must not depend on datamile-server'
    guard_manifest crates/datamile-domain/Cargo.toml \
      '\btokio\b' 'datamile-domain must not depend on tokio; the server owns async work'
    guard_manifest crates/datamile-cache/Cargo.toml \
      'datamile-lock|walkdir' 'datamile-cache must not depend on datamile-lock or walkdir'
    guard_manifest crates/datamile-logic/Cargo.toml \
      'mlua|datamile-domain' 'datamile-logic must not depend on mlua or datamile-domain'

    if rg -n --type rust 'trait MediaBackend' crates; then
      printf '\n' >&2
      echo 'lint: trait MediaBackend is deleted; call the concrete MediaEngine' >&2
      exit 1
    fi

    if rg -n --type rust 'LogicEngine' crates/datamile-domain; then
      printf '\n' >&2
      echo 'lint: datamile-domain must not know LogicEngine; pass typed records' >&2
      exit 1
    fi

    # A public lock field lets a handler lock shared state in its own order.
    if rg -U -n --type rust '^\s*pub\s+(r#)?\w+\s*:(?:.*\b(RwLock|Mutex)\b|\s*\n\s*[^\n]*\b(RwLock|Mutex)\b)' crates; then
      printf '\n' >&2
      echo 'lint: keep locks private; expose a domain method on the owner' >&2
      exit 1
    fi
  '';
}
