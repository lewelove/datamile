//! Lint guard behavior for public lock fields.

use std::path::Path;
use std::process::Command;

fn script() -> std::path::PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../scripts/lint-guards.sh")
}

fn write_fixture(root: &Path, source: &str) {
    let check_paths = [
        "crates/datamile-domain/Cargo.toml",
        "crates/datamile-cache/Cargo.toml",
        "crates/datamile-logic/Cargo.toml",
        "interfaces/web-app/src/placeholder.ts",
        "actions/rust/placeholder.rs",
    ];
    for path in check_paths {
        let full = root.join(path);
        std::fs::create_dir_all(full.parent().expect("fixture parent"))
            .expect("fixture directories");
        std::fs::write(full, "name = \"fixture\"\n").expect("fixture file");
    }

    let fixture = root.join("crates/datamile-lock/src/fixture.rs");
    std::fs::create_dir_all(fixture.parent().expect("fixture parent"))
        .expect("fixture directories");
    std::fs::write(fixture, source).expect("fixture source");
}

fn run_guard(root: &Path) -> std::process::Output {
    Command::new("bash")
        .arg(script())
        .env("LINT_GUARDS_ROOT", root)
        .output()
        .expect("run lint guard")
}

/// The guard rejects a `pub(crate)` lock field and accepts a private one.
///
/// The failure this catches is a guard that only checks plain `pub` fields
/// and lets a crate-visible lock escape its owner.
#[test]
fn guard_rejects_a_pub_crate_lock_field() {
    let blocked = tempfile::tempdir().expect("temp dir");
    write_fixture(
        blocked.path(),
        "pub(crate) struct Fixture {\n    pub(crate) lock: std::sync::RwLock<u8>,\n}\n",
    );

    let output = run_guard(blocked.path());
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(!output.status.success(), "{stderr}");
    assert!(stderr.contains("keep locks private"), "{stderr}");

    let allowed = tempfile::tempdir().expect("temp dir");
    write_fixture(
        allowed.path(),
        "pub(crate) struct Fixture {\n    lock: std::sync::RwLock<u8>,\n}\n",
    );

    let output = run_guard(allowed.path());
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(output.status.success(), "{stderr}");
}
