//! The `compile` subcommand: render the matching roots and print their locks.

use std::io::Write;
use std::path::Path;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex};

use anyhow::{Context, Result, bail};
use clap::Args;
use datamile_domain::{
    DiscoveredRoot, DiscoveredStandalone, MediaState, MediaVm, load_config_only,
    load_discovered, preview_root,
};
use datamile_fs::expand_path;
use serde_json::Value;

#[derive(Args)]
pub(crate) struct CompileArgs {
    #[arg(value_name = "PATH", required = true)]
    path: String,
    #[arg(long = "type", value_name = "MEDIA_TYPE")]
    media_type: Option<String>,
    /// Number of workers. Default: `compiler.jobs`, then the available
    /// parallelism.
    #[arg(long, short = 'j', value_name = "JOBS")]
    jobs: Option<usize>,
    /// End each Lock with a NUL byte instead of a newline, for `xargs -0`.
    #[arg(short = '0')]
    null: bool,
    #[arg(long)]
    pretty: bool,
}

/// The bytes inside one printed Lock.
#[derive(Clone, Copy)]
enum OutputForm {
    Compact,
    Pretty,
}

/// The byte after one printed Lock.
#[derive(Clone, Copy)]
enum Terminator {
    Newline,
    Nul,
}

#[derive(Clone, Copy)]
struct OutputFormat {
    form: OutputForm,
    terminator: Terminator,
}

impl CompileArgs {
    /// Renders locks and prints them. Nothing is written in the roots.
    pub(crate) fn run(self, config_path: &Path) -> Result<()> {
        let loaded = load_discovered(config_path)?;
        let expanded = expand_path(&self.path);
        // A path that does not exist yet has no canonical form. Keep the
        // expanded path so the root match below can still report the miss.
        let path = expanded.canonicalize().unwrap_or(expanded);
        let roots = overlapping_roots(&loaded.state, &path, self.media_type.as_deref());

        if roots.is_empty() {
            bail!("no media root matches {}", path.display());
        }

        let format = OutputFormat {
            form: if self.pretty {
                OutputForm::Pretty
            } else {
                OutputForm::Compact
            },
            terminator: if self.null {
                Terminator::Nul
            } else {
                Terminator::Newline
            },
        };
        let stream = OrderedLocks::new(format);
        let workers = worker_count(self.jobs, loaded.state.compiler_jobs(), roots.len());

        if workers == 1 {
            render_serially(&loaded, &roots, &stream);
        } else {
            render_in_parallel(config_path, &loaded, &roots, workers, &stream)?;
        }

        stream.finish()
    }
}

/// Clamps the worker count so a run never opens more workers than roots and
/// never falls below one.
fn worker_count(
    requested: Option<usize>,
    configured: Option<usize>,
    roots: usize,
) -> usize {
    let available =
        std::thread::available_parallelism().map_or(1, std::num::NonZero::get);

    requested
        .or(configured)
        .unwrap_or(available)
        .clamp(1, roots.max(1))
}

/// Renders every matched root on the VM that already evaluated `init.lua`.
fn render_serially(
    loaded: &DiscoveredStandalone,
    roots: &[&DiscoveredRoot],
    stream: &OrderedLocks,
) {
    for (index, root) in roots.iter().enumerate() {
        let result = render_root(&loaded.vm, &loaded.state, root);

        if stream.publish(index, result) == Published::Stop {
            break;
        }
    }
}

/// Renders every matched root on a pool of workers.
fn render_in_parallel(
    config_path: &Path,
    loaded: &DiscoveredStandalone,
    roots: &[&DiscoveredRoot],
    workers: usize,
    stream: &OrderedLocks,
) -> Result<()> {
    let pool = rayon::ThreadPoolBuilder::new()
        .num_threads(workers)
        .build()
        .context("failed to build the compile pool")?;
    let next = AtomicUsize::new(0);
    // `state` alone is shared with the workers: the loaded VM stays on this
    // thread, because every worker opens its own config-only VM.
    let state = &loaded.state;

    pool.broadcast(|_| render_worker(config_path, state, roots, &next, stream));

    Ok(())
}

/// Compiles roots off the shared cursor on one config-only VM.
///
/// The VM is opened when this worker takes its first root, so a worker that
/// finds the cursor dry costs no config evaluation. A failed compile ends the
/// worker and drops its half-built VM, and the error reaches `finish` through
/// the ordered stream.
fn render_worker(
    config_path: &Path,
    state: &MediaState,
    roots: &[&DiscoveredRoot],
    next: &AtomicUsize,
    stream: &OrderedLocks,
) {
    let mut index = next.fetch_add(1, Ordering::Relaxed);

    if index >= roots.len() {
        return;
    }

    let engine = match load_config_only(config_path) {
        Ok(loaded) => loaded.vm,
        Err(error) => {
            stream.publish(index, Err(error));

            return;
        }
    };

    while let Some(root) = roots.get(index) {
        let result = render_root(&engine, state, root);

        if stream.publish(index, result) == Published::Stop {
            return;
        }

        index = next.fetch_add(1, Ordering::Relaxed);
    }
}

/// Renders one root and names the directory when the compile fails.
fn render_root(
    engine: &MediaVm,
    state: &MediaState,
    root: &DiscoveredRoot,
) -> Result<Arc<str>> {
    preview_root(engine, &root.media_type, &root.dir, &state.cache_root)
        .with_context(|| format!("failed to compile {}", root.dir.display()))
}

/// Whether a worker must stop after publishing.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Published {
    Printed,
    Stop,
}

/// Why the ordered stream stopped before every root printed.
enum StopReason {
    Failure(anyhow::Error),
    ClosedPipe,
}

struct PrintState {
    next: usize,
    stop: Option<StopReason>,
}

/// Prints rendered locks in discovery order, on whichever worker finishes the
/// next index.
///
/// A worker holds at most the one Lock it just rendered while it waits for its
/// turn, so memory stays at the worker count and never grows with the library.
struct OrderedLocks {
    state: Mutex<PrintState>,
    ready: Condvar,
    format: OutputFormat,
}

impl OrderedLocks {
    fn new(format: OutputFormat) -> Self {
        Self {
            state: Mutex::new(PrintState {
                next: 0,
                stop: None,
            }),
            ready: Condvar::new(),
            format,
        }
    }

    /// Prints one result when its index is next. Reports `Stop` when the run
    /// must stop, either because a Lock failed or because the reader closed
    /// the pipe.
    fn publish(&self, index: usize, result: Result<Arc<str>>) -> Published {
        let mut state = self
            .state
            .lock()
            .expect("the ordered lock stream mutex is not poisoned");

        while state.next != index && state.stop.is_none() {
            state = self
                .ready
                .wait(state)
                .expect("the ordered lock stream mutex is not poisoned");
        }

        if state.stop.is_some() {
            return Published::Stop;
        }

        let published = match result {
            Ok(lock) => match print_lock(&lock, self.format) {
                Ok(()) => {
                    state.next += 1;

                    Published::Printed
                }
                Err(error) if is_broken_pipe(&error) => {
                    state.stop = Some(StopReason::ClosedPipe);

                    Published::Stop
                }
                Err(error) => {
                    state.stop = Some(StopReason::Failure(error));

                    Published::Stop
                }
            },
            Err(error) => {
                state.stop = Some(StopReason::Failure(error));

                Published::Stop
            }
        };

        self.ready.notify_all();

        published
    }

    /// Reports the first failure after every worker has stopped.
    fn finish(self) -> Result<()> {
        let state = self
            .state
            .into_inner()
            .expect("the ordered lock stream mutex is not poisoned");

        match state.stop {
            Some(StopReason::Failure(error)) => Err(error),
            Some(StopReason::ClosedPipe) | None => Ok(()),
        }
    }
}

/// Prints one lock in the requested form and flushes it, so a pipe reader sees
/// each Lock before the next compile starts.
fn print_lock(lock: &str, format: OutputFormat) -> Result<()> {
    let stdout = std::io::stdout();
    let mut out = stdout.lock();

    match format.form {
        OutputForm::Pretty => write!(out, "{lock}")?,
        OutputForm::Compact => {
            let value: Value = serde_json::from_str(lock)?;
            write!(out, "{}", serde_json::to_string(&value)?)?;
        }
    }

    match format.terminator {
        Terminator::Newline => out.write_all(b"\n")?,
        Terminator::Nul => out.write_all(b"\0")?,
    }
    out.flush()?;

    Ok(())
}

/// A reader that stops early closes the pipe, and that is not a failure.
fn is_broken_pipe(error: &anyhow::Error) -> bool {
    error.chain().any(|cause| {
        cause
            .downcast_ref::<std::io::Error>()
            .is_some_and(|io| io.kind() == std::io::ErrorKind::BrokenPipe)
    })
}

/// Keeps a root when its directory overlaps `path` in either direction, so a
/// target inside a root and a target above it both match.
fn overlapping_roots<'a>(
    state: &'a MediaState,
    path: &Path,
    media_type: Option<&str>,
) -> Vec<&'a DiscoveredRoot> {
    state
        .roots
        .iter()
        .filter(|root| media_type.is_none_or(|mt| root.media_type == mt))
        .filter(|root| {
            root.dir == path || root.dir.starts_with(path) || path.starts_with(&root.dir)
        })
        .collect()
}
