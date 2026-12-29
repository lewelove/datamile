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

  lockFields = pkgs.writeTextDir "lock_fields.py"
    (builtins.readFile ./actions/python/lock_fields.py);

  mkPyAction = name: scriptPath: pkgs.writeScriptBin name ''
    #!${pythonEnv}/bin/python3
    import sys
    sys.path.insert(0, "${lockFields}")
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

  bun = pkgs.bun.overrideAttrs (old: {
    version = "1.5.0";

    src = pkgs.fetchurl {
      url = "https://github.com/oven-sh/bun/releases/download/bun-v1.5.0/bun-linux-x64-baseline.zip";
      hash = "sha256-leV+7L4V1FcLA1O60Onu4zZWyKTlM67oZ3ga2+LacB0=";
    };
  });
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
    bun = {
      enable = true;
      package = bun;
    };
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
    if [ -d "$PWD/.githooks" ]; then
      git config --local core.hooksPath "$PWD/.githooks"
    fi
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

  scripts.bench.exec = ''
    set -euo pipefail

    ROOT=$(git rev-parse --show-toplevel)
    cd "$ROOT"

    bun "$ROOT/benchmarks/bench.ts" "$@"
  '';

  scripts.lint-guards.exec = ''
    set -euo pipefail

    ROOT=$(git rev-parse --show-toplevel)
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

    if rg -U -n --type rust '^\s*pub\s+(r#)?\w+\s*:(?:.*\b(RwLock|Mutex)\b|\s*\n\s*[^\n]*\b(RwLock|Mutex)\b)' crates; then
      fail 'keep locks private; expose a domain method on the owner'
    fi
  '';
}
