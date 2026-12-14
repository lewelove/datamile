// Research harness: times the real logic evaluation path on the real config and
// the real locks.
//
// It calls `evaluate_on_vm` and `evaluate_in_parallel` from `datamile-domain`,
// so these are the production functions and not a copy of them.
//
//   cargo run --release --offline -- <init.lua> <library root>

use std::path::{Path, PathBuf};
use std::sync::Arc;

use datamile_domain::{EvaluationRequest, MediaVm, evaluate_on_vm, open_logic_vm};

fn lock_files(root: &Path, out: &mut Vec<PathBuf>) {
    let Ok(entries) = std::fs::read_dir(root) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            lock_files(&path, out);
        } else if path
            .file_name()
            .is_some_and(|name| name == "album.lock.json")
        {
            out.push(path);
        }
    }
}

fn main() -> anyhow::Result<()> {
    let config = std::env::args()
        .nth(1)
        .expect("usage: hooktime <init.lua> <library root>");
    let root = std::env::args()
        .nth(2)
        .expect("usage: hooktime <init.lua> <library root>");

    let mut paths = Vec::new();
    lock_files(Path::new(&root), &mut paths);
    paths.sort();

    let requests: Vec<EvaluationRequest> = paths
        .iter()
        .filter_map(|path| {
            let raw = std::fs::read_to_string(path).ok()?;
            Some(EvaluationRequest {
                media_type: Arc::from("album"),
                raw_json: Arc::from(raw.as_str()),
            })
        })
        .collect();

    let started = std::time::Instant::now();
    let vm: MediaVm = open_logic_vm(Path::new(&config))?;
    println!(
        "VM open + init.lua: {:.1} ms",
        started.elapsed().as_secs_f64() * 1000.0
    );

    // Warm the VM once, then take the best of three passes.
    let _ = evaluate_on_vm(&vm, &requests[..50]);

    let mut best = f64::MAX;
    let mut failures = 0;
    for _ in 0..3 {
        let started = std::time::Instant::now();
        let results = evaluate_on_vm(&vm, &requests);
        best = best.min(started.elapsed().as_secs_f64());
        failures = results.iter().filter(|result| result.is_err()).count();
    }

    println!(
        "decode + hooks, one warm VM, {} locks: {:.1} ms ({:.1} us/lock), {failures} failures",
        requests.len(),
        best * 1000.0,
        best * 1e6 / requests.len() as f64
    );

    // What the action and formatter path pays today for one lock: a typed parse
    // of the stored text, before any Lua conversion.
    let mut best_typed = f64::MAX;
    for _ in 0..3 {
        let started = std::time::Instant::now();
        for request in &requests {
            let lock = datamile_lock::LockFile::from_json_str("album", &request.raw_json)
                .expect("a stored lock parses");
            std::hint::black_box(&lock);
        }
        best_typed = best_typed.min(started.elapsed().as_secs_f64());
    }
    println!(
        "typed parse only (LockFile::from_json_str), {} locks: {:.1} ms ({:.1} us/lock)",
        requests.len(),
        best_typed * 1000.0,
        best_typed * 1e6 / requests.len() as f64
    );

    let cost = datamile_domain::worker_pool::PoolCost::new();
    for threads in [2, 4] {
        let mut best = f64::MAX;
        for _ in 0..3 {
            let started = std::time::Instant::now();
            let results = datamile_domain::evaluate_in_parallel(
                || open_logic_vm(Path::new(&config)),
                &requests,
                threads,
                &cost,
            )?;
            best = best.min(started.elapsed().as_secs_f64());
            failures = results.iter().filter(|result| result.is_err()).count();
        }
        println!(
            "decode + hooks, {threads} worker VMs: {:.1} ms, {failures} failures",
            best * 1000.0
        );
    }

    Ok(())
}
