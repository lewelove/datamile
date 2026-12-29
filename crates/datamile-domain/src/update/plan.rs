//! The worklist decision: which roots the pass compiles and which state entries
//! it drops.

use std::collections::{HashMap, HashSet};

use anyhow::Result;
use datamile_lock::EntityKey;

use super::{ForceMode, MediaRootPlan};
use crate::deps::UpdateScope;
use crate::schema::DiscoveredRoot;
use crate::stat::{root_is_dirty, walk_files};

fn in_scope(root: &DiscoveredRoot, scope: &UpdateScope) -> bool {
    match scope {
        UpdateScope::All => true,
        UpdateScope::Removal { paths } => paths
            .iter()
            .any(|path| root.dir.starts_with(path) || path.starts_with(&root.dir)),
        UpdateScope::Entities(entities) => entities
            .iter()
            .any(|key| key.media_type == root.media_type && key.dir == root.dir),
    }
}

/// Whether a root in scope compiles or only reports its clean outcome.
pub(super) enum RootWork {
    Compile,
    ReportClean,
}

/// One root in the pass scope and the work the pass does for it.
pub(super) struct ScopedRoot {
    pub(super) root: DiscoveredRoot,
    pub(super) work: RootWork,
}

/// What the pass will compile and what it must drop.
pub(super) struct Planned {
    /// Roots in the pass scope, in discovery order.
    pub(super) scoped_roots: Vec<ScopedRoot>,
    /// Dirty roots in discovery order.
    pub(super) dirty: Vec<DiscoveredRoot>,
    /// State entries whose root is gone, ordered by media type then dir.
    pub(super) removals: Vec<EntityKey>,
    /// Root entities that had a state entry before this pass.
    pub(super) known: HashSet<EntityKey>,
}

pub(super) fn plan_work(
    plans: &[MediaRootPlan],
    roots: &[DiscoveredRoot],
    scope: &UpdateScope,
    force: ForceMode,
) -> Result<Planned> {
    let plans_by_type: HashMap<&str, &crate::stat::RootStates> = plans
        .iter()
        .map(|plan| (plan.media_type.as_str(), &plan.states))
        .collect();

    let mut known = HashSet::new();
    let mut removals = Vec::new();

    for plan in plans {
        for dir in plan.states.keys() {
            // The key set is the list of root entities that existed at the end
            // of the last pass.
            let key = EntityKey {
                media_type: plan.media_type.clone(),
                dir: dir.clone(),
            };

            let present = roots
                .iter()
                .any(|root| root.media_type == plan.media_type && root.dir == *dir);
            if !present {
                removals.push(key.clone());
            }
            known.insert(key);
        }
    }
    removals.sort();

    let mut scoped_roots = Vec::new();
    let mut dirty = Vec::new();

    for root in roots {
        let Some(states) = plans_by_type.get(root.media_type.as_str()) else {
            continue;
        };
        if !in_scope(root, scope) {
            continue;
        }

        // A forced pass compiles every root, so the walk would be wasted.
        let is_dirty = if force == ForceMode::Force {
            true
        } else {
            let entry = states.get(&root.dir);
            let walked = walk_files(&root.dir)?;
            root_is_dirty(&root.dir, &root.media_type, &walked, entry)
        };

        let work = if is_dirty {
            dirty.push(root.clone());
            RootWork::Compile
        } else {
            RootWork::ReportClean
        };
        scoped_roots.push(ScopedRoot {
            root: root.clone(),
            work,
        });
    }

    Ok(Planned {
        scoped_roots,
        dirty,
        removals,
        known,
    })
}
