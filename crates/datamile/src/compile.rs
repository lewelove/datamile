//! The `compile` subcommand: render one root and print its lock.

use std::path::Path;

use anyhow::{Result, bail};
use clap::Args;
use datamile_domain::{MediaState, load_discovered, preview_root};
use datamile_fs::expand_path;
use serde_json::Value;

#[derive(Args)]
pub(crate) struct CompileArgs {
    #[arg(value_name = "PATH", required = true)]
    path: String,
    #[arg(long = "type", value_name = "MEDIA_TYPE")]
    media_type: Option<String>,
    #[arg(long)]
    pretty: bool,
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

        for root in roots {
            let lock = preview_root(
                &loaded.vm,
                &root.media_type,
                &root.dir,
                &loaded.state.cache_root,
            )?;
            if self.pretty {
                println!("{lock}");
            } else {
                let value: Value = serde_json::from_str(&lock)?;
                println!("{}", serde_json::to_string(&value)?);
            }
        }

        Ok(())
    }
}

/// Keeps a root when its directory overlaps `path` in either direction, so a
/// target inside a root and a target above it both match.
fn overlapping_roots<'a>(
    state: &'a MediaState,
    path: &Path,
    media_type: Option<&str>,
) -> Vec<&'a datamile_domain::DiscoveredRoot> {
    state
        .roots
        .iter()
        .filter(|root| media_type.is_none_or(|mt| root.media_type == mt))
        .filter(|root| {
            root.dir == path || root.dir.starts_with(path) || path.starts_with(&root.dir)
        })
        .collect()
}
