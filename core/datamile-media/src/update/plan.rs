//! The worklist decision: which roots the pass compiles and which state entries
//! it drops.

use std::collections::HashSet;
use std::path::{Path, PathBuf};

use datamile_cache::{EntityKey, root_is_dirty, walk_files};

use super::{ForceMode, MediaRootPlan};
use crate::deps::UpdateScope;
use crate::schema::DiscoveredRoot;

fn in_scope(root: &DiscoveredRoot, scope: &UpdateScope) -> bool {
    let covers_type = |media_type: &Option<String>| {
        media_type
            .as_ref()
            .is_none_or(|name| name == &root.media_type)
    };

    match scope {
        UpdateScope::All { media_type } => covers_type(media_type),
        UpdateScope::Paths { paths, media_type } => {
            covers_type(media_type)
                && paths
                    .iter()
                    .any(|path| root.dir.starts_with(path) || path.starts_with(&root.dir))
        }
        UpdateScope::Entities(entities) => entities
            .iter()
            .any(|key| key.media_type == root.media_type && key.dir == root.dir),
    }
}

/// What the pass will compile and what it must drop.
pub(super) struct Planned {
    pub(super) dirty: Vec<DiscoveredRoot>,
    pub(super) removals: Vec<EntityKey>,
    /// Root entities that had a state entry before this pass.
    pub(super) known: HashSet<EntityKey>,
    /// Root entities in scope, which is what `Started` reports.
    pub(super) scoped: usize,
}

pub(super) fn plan_work(
    plans: &[MediaRootPlan],
    roots: &[DiscoveredRoot],
    scope: &UpdateScope,
    force: ForceMode,
) -> Planned {
    let mut planned = Planned {
        dirty: Vec::new(),
        removals: Vec::new(),
        known: HashSet::new(),
        scoped: 0,
    };

    for plan in plans {
        let found: Vec<&DiscoveredRoot> = roots
            .iter()
            .filter(|root| root.media_type == plan.media_type)
            .collect();

        for dir in plan.states.keys() {
            // The key set is the list of root entities that existed at the end
            // of the last pass.
            planned.known.insert(EntityKey {
                media_type: plan.media_type.clone(),
                dir: PathBuf::from(dir),
            });

            if !found.iter().any(|root| root.dir == Path::new(dir)) {
                planned.removals.push(EntityKey {
                    media_type: plan.media_type.clone(),
                    dir: PathBuf::from(dir),
                });
            }
        }

        for root in found {
            if !in_scope(root, scope) {
                continue;
            }
            planned.scoped += 1;

            // A forced pass compiles every root, so the walk would be wasted.
            if force == ForceMode::Force {
                planned.dirty.push(root.clone());
                continue;
            }

            let entry = plan.states.get(&root.dir.to_string_lossy().to_string());
            let walked = walk_files(&root.dir);
            if root_is_dirty(&root.dir, &root.media_type, &walked, entry) {
                planned.dirty.push(root.clone());
            }
        }
    }

    planned
}
