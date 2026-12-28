use std::collections::{BTreeMap, HashSet};
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use serde::Deserialize;

use crate::lua_vm::MediaVm;

/// Static schema for one nested node definition.
#[derive(Debug, Clone, Default, Deserialize)]
pub struct MediaNodeSchema {
    #[serde(default)]
    pub(crate) has_select: bool,
    /// Lua type name of a declared `sort`; absent when the node has none.
    #[serde(default)]
    pub(crate) sort_kind: Option<String>,
    #[serde(default)]
    pub(crate) nodes: BTreeMap<String, Self>,
}

/// Static schema for one Media root.
#[derive(Debug, Clone, Default, Deserialize)]
pub struct MediaRootSchema {
    #[serde(default)]
    pub(crate) init: Option<String>,
    #[serde(default)]
    pub(crate) has_select: bool,
    #[serde(default)]
    pub(crate) has_id: bool,
    #[serde(default)]
    pub(crate) nodes: BTreeMap<String, MediaNodeSchema>,
}

#[derive(Debug, Clone, Default, Deserialize)]
pub struct MediaManifest {
    #[serde(default)]
    pub(crate) roots_order: Vec<String>,
    #[serde(default)]
    pub(crate) roots: BTreeMap<String, MediaRootSchema>,
    /// Every `d.node` name, whether or not a media root lists it.
    #[serde(default)]
    pub(crate) declared_nodes: Vec<String>,
}

#[derive(Debug, Clone)]
pub struct DiscoveredRoot {
    pub media_type: String,
    pub init: PathBuf,
    pub dir: PathBuf,
}

fn collect_node_names(
    nodes: &BTreeMap<String, MediaNodeSchema>,
    attached: &mut HashSet<String>,
) {
    for (name, node) in nodes {
        attached.insert(name.clone());
        collect_node_names(&node.nodes, attached);
    }
}

fn validate_nodes(
    media_type: &str,
    prefix: &str,
    nodes: &BTreeMap<String, MediaNodeSchema>,
) -> Result<()> {
    for (name, node) in nodes {
        if !valid_name(name) {
            bail!(
                "d.media '{media_type}' node '{prefix}{name}' must match [a-z0-9_]+ and must not be all digits"
            );
        }
        if !node.has_select {
            bail!(
                "d.media '{media_type}' node '{prefix}{name}' is missing a select function"
            );
        }
        if let Some(kind) = node.sort_kind.as_deref()
            && kind != "function"
        {
            bail!(
                "d.media '{media_type}' node '{prefix}{name}' sort must be a function, got {kind}"
            );
        }
        validate_nodes(media_type, &format!("{prefix}{name}."), &node.nodes)?;
    }
    Ok(())
}

/// A declaration name is a lowercase identifier and never all digits. A dot
/// path splits on `.` and a segment of digits reads as an array index, so an
/// all-digit name would never resolve.
fn valid_name(name: &str) -> bool {
    !name.is_empty()
        && name
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_')
        && name.chars().any(|c| c.is_ascii_lowercase() || c == '_')
}

/// Phase 0: validates the DSL before any `init` directory is touched.
pub fn validate_media_schema(manifest: &MediaManifest) -> Result<()> {
    let mut seen = HashSet::new();
    for name in &manifest.roots_order {
        if !valid_name(name) {
            bail!("d.media '{name}' must match [a-z0-9_]+ and must not be all digits");
        }
        if !seen.insert(name.clone()) {
            bail!("d.media '{name}' is declared twice");
        }

        let Some(root) = manifest.roots.get(name) else {
            bail!("d.media '{name}' is missing from the registry");
        };

        if root.init.as_deref().is_none_or(str::is_empty) {
            bail!("d.media '{name}' has an empty or missing 'init' path");
        }
        if !root.has_select {
            bail!("d.media '{name}' is missing a select function");
        }
        if !root.has_id {
            bail!("d.media '{name}' is missing an id function");
        }
        validate_nodes(name, "", &root.nodes)?;
    }

    // A node no media root lists can never compile, so a dead declaration is
    // a config error rather than a silently unused table.
    let mut attached = HashSet::new();
    for root in manifest.roots.values() {
        collect_node_names(&root.nodes, &mut attached);
    }
    for name in &manifest.declared_nodes {
        if !attached.contains(name) {
            bail!("d.node '{name}' is not attached to any d.media");
        }
    }

    Ok(())
}

/// Everything one discovery run produced. A media root that fails on its own is
/// listed in `failures` instead of aborting the whole pass.
#[derive(Debug, Default)]
pub struct Discovery {
    pub roots: Vec<DiscoveredRoot>,
    pub(crate) failures: Vec<(String, anyhow::Error)>,
}

/// Phase 1: discovers every root directory and enforces the per-media-type
/// no-nesting rule.
///
/// One directory may be claimed by any number of distinct media types; only
/// nesting inside one media type is forbidden.
pub fn discover_roots(engine: &MediaVm, manifest: &MediaManifest) -> Result<Discovery> {
    let mut discovery = Discovery::default();

    for media_type in &manifest.roots_order {
        let Some(root) = manifest.roots.get(media_type) else {
            continue;
        };
        let Some(init) = root.init.as_deref() else {
            continue;
        };

        match select_media_roots(engine, media_type, init) {
            Ok((init_path, dirs)) => {
                for dir in dirs {
                    discovery.roots.push(DiscoveredRoot {
                        media_type: media_type.clone(),
                        init: init_path.clone(),
                        dir,
                    });
                }
            }
            Err(error) => discovery.failures.push((media_type.clone(), error)),
        }
    }

    reject_nesting(&discovery.roots)?;

    Ok(discovery)
}

/// Expands a leading tilde in one output path and requires an absolute path.
fn admit_absolute(raw: &str, owner: &str, field: &str) -> Result<PathBuf> {
    let expanded = datamile_fs::expand_path(raw);
    if !expanded.is_absolute() {
        bail!("{owner} {field} must be an absolute path: {raw}");
    }

    Ok(expanded)
}

/// Canonicalizes one admitted path, reporting `missing` when it vanished.
fn canonical_existing(expanded: &Path, missing: &str) -> Result<PathBuf> {
    expanded.canonicalize().map_err(|error| {
        if error.kind() == std::io::ErrorKind::NotFound {
            anyhow::anyhow!("{missing}")
        } else {
            anyhow::Error::new(error).context(missing.to_string())
        }
    })
}

/// Admits one media root `init` path: expand a leading tilde, require an
/// absolute existing directory, and canonicalize it.
pub(crate) fn admit_init(media_type: &str, init: &str) -> Result<PathBuf> {
    let owner = format!("d.media '{media_type}'");
    let expanded = admit_absolute(init, &owner, "init")?;
    let not_dir = format!("{owner} init is not a directory: {init}");
    let canonical = canonical_existing(&expanded, &not_dir)?;
    if !canonical.is_dir() {
        bail!("{not_dir}");
    }

    Ok(canonical)
}

/// Admits one path returned by media root `select`: expand a leading tilde,
/// require an absolute existing directory, and canonicalize it.
pub(crate) fn admit_selected_root(media_type: &str, raw: &str) -> Result<PathBuf> {
    let owner = format!("d.media '{media_type}'");
    let expanded = admit_absolute(raw, &owner, "select")?;
    let vanished = format!("selected root vanished: {raw}");
    let canonical = canonical_existing(&expanded, &vanished)?;
    if !canonical.is_dir() {
        bail!("{owner} selected a non-directory: {}", canonical.display());
    }

    Ok(canonical)
}

/// Canonical `init` directory of every Media root that declares one.
pub(crate) fn media_inits(manifest: &MediaManifest) -> Result<Vec<(String, PathBuf)>> {
    let mut inits = Vec::new();
    for media_type in &manifest.roots_order {
        let Some(init) = manifest
            .roots
            .get(media_type)
            .and_then(|root| root.init.as_deref())
        else {
            continue;
        };
        inits.push((media_type.clone(), admit_init(media_type, init)?));
    }

    Ok(inits)
}

fn select_media_roots(
    engine: &MediaVm,
    media_type: &str,
    init: &str,
) -> Result<(PathBuf, Vec<PathBuf>)> {
    let init_path = admit_init(media_type, init)?;

    let selected = engine.select_media_roots(media_type, &init_path, &init_path)?;

    let mut seen: HashSet<PathBuf> = HashSet::new();
    let mut dirs = Vec::new();
    for raw in selected {
        let dir = admit_selected_root(media_type, &raw)?;
        if seen.insert(dir.clone()) {
            dirs.push(dir);
        }
    }

    Ok((init_path, dirs))
}

/// Root entities of one media type may not nest, so every file belongs to at
/// most one root entity of that type.
///
/// Nesting across media types stays allowed: a film entity may contain its
/// soundtrack album entity.
fn reject_nesting(roots: &[DiscoveredRoot]) -> Result<()> {
    let mut sorted: Vec<&DiscoveredRoot> = roots.iter().collect();
    sorted.sort_by(|a, b| (&a.media_type, &a.dir).cmp(&(&b.media_type, &b.dir)));

    for pair in sorted.windows(2) {
        let [parent, child] = pair else {
            continue;
        };

        // Different media types may nest; only same-type nesting is an error.
        if parent.media_type != child.media_type {
            continue;
        }

        if child.dir.starts_with(&parent.dir) {
            bail!(
                "root entities of media type '{}' may not nest: {} is inside {}",
                parent.media_type,
                child.dir.display(),
                parent.dir.display()
            );
        }
    }

    Ok(())
}

/// Reads the data-only schema out of the Lua VM.
pub fn read_media_manifest(engine: &MediaVm) -> Result<MediaManifest> {
    engine
        .call_global("__DATAMILE_GET_MEDIA_MANIFEST")
        .context("Failed to read the media manifest")
}
