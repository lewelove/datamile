use roaring::RoaringBitmap;

use crate::engine::{LogicEngine, TypeIndex};
use crate::query::GrouperBucket;
use crate::{LogicManifest, SortKey, SortOrder, SortSection, applies_to};

/// One flat grouper bucket: the value is both the key and the label.
struct FlatBucket {
    pub value: String,
    pub sort_key: SortKey,
    pub count: u64,
}

impl LogicEngine {
    pub fn build_cache(&mut self) {
        for index in self.types.values_mut() {
            populate_eval_caches(index, &self.manifest);
            populate_groupers_cache(index);
            populate_shelves_cache(index, &self.manifest);
            populate_orders_cache(index, &self.manifest);
        }
    }

    /// Flat grouper nodes for `grouper_id` intersected with `view_mask`.
    pub(crate) fn build_grouper_items(
        &self,
        index: &TypeIndex,
        grouper_id: &str,
        view_mask: &RoaringBitmap,
    ) -> Vec<GrouperBucket> {
        let order = if self
            .manifest
            .groupers
            .get(grouper_id)
            .is_some_and(|g| g.reverse)
        {
            SortOrder::Reverse
        } else {
            SortOrder::Forward
        };

        let Some(groups) = index.groupers_cache.get(grouper_id) else {
            return Vec::new();
        };

        let mut buckets: Vec<FlatBucket> = groups
            .iter()
            .filter_map(|(value, bitmap)| {
                let intersection = bitmap & view_mask;
                if intersection.is_empty() {
                    return None;
                }
                Some(FlatBucket {
                    value: value.clone(),
                    sort_key: SortKey::String(value.clone()),
                    count: intersection.len(),
                })
            })
            .collect();

        buckets.sort_by(|a, b| {
            a.sort_key
                .cmp(&b.sort_key)
                .then_with(|| alphanumeric_sort::compare_str(&a.value, &b.value))
        });
        if order == SortOrder::Reverse {
            buckets.reverse();
        }

        buckets
            .into_iter()
            .map(|bucket| GrouperBucket {
                label: bucket.value.clone(),
                value: bucket.value,
                count: bucket.count,
                children: Vec::new(),
            })
            .collect()
    }
}

fn populate_eval_caches(index: &mut TypeIndex, manifest: &LogicManifest) {
    let media_type = index.media_type.clone();
    index.libraries_cache.clear();
    index.filters_cache.clear();
    index.shelves_cache.clear();

    for (&uid, eval_res) in &index.evaluated_logic {
        for lib_id in &eval_res.libraries {
            if manifest
                .libraries
                .get(lib_id)
                .is_some_and(|def| applies_to(&def.media, &media_type))
            {
                index
                    .libraries_cache
                    .entry(lib_id.clone())
                    .or_default()
                    .insert(uid);
            }
        }

        for filter_id in &eval_res.filters {
            if manifest
                .filters
                .get(filter_id)
                .is_some_and(|def| applies_to(&def.media, &media_type))
            {
                index
                    .filters_cache
                    .entry(filter_id.clone())
                    .or_default()
                    .insert(uid);
            }
        }

        for shelf_id in &eval_res.shelves {
            if manifest
                .shelves
                .get(shelf_id)
                .is_some_and(|def| applies_to(&def.media, &media_type))
            {
                index
                    .shelves_cache
                    .entry(shelf_id.clone())
                    .or_default()
                    .push(uid);
            }
        }
    }
}

fn populate_groupers_cache(index: &mut TypeIndex) {
    index.groupers_cache.clear();

    for (&uid, eval_res) in &index.evaluated_logic {
        for (grouper_id, names) in &eval_res.groupers {
            let entry = index.groupers_cache.entry(grouper_id.clone()).or_default();

            for name in names {
                if !name.is_empty() {
                    entry.entry(name.clone()).or_default().insert(uid);
                }
            }
        }
    }
}

fn populate_shelves_cache(index: &mut TypeIndex, manifest: &LogicManifest) {
    let shelves: Vec<(String, bool)> = manifest
        .shelves
        .iter()
        .filter(|(_, def)| applies_to(&def.media, &index.media_type))
        .map(|(key, def)| (key.clone(), def.reverse))
        .collect();

    for (shelf_key, reverse) in shelves {
        let Some(native) = index.shelves_cache.get(&shelf_key) else {
            continue;
        };

        let mut pairs: Vec<(u32, SortKey)> = native
            .iter()
            .map(|&uid| {
                (
                    uid,
                    sort_key_for(index, uid, SortSection::ShelfSorts, &shelf_key),
                )
            })
            .collect();

        sort_by_key_then_id(&mut pairs, index);
        if reverse {
            pairs.reverse();
        }

        index
            .shelves_cache
            .insert(shelf_key, pairs.into_iter().map(|(uid, _)| uid).collect());
    }
}

fn populate_orders_cache(index: &mut TypeIndex, manifest: &LogicManifest) {
    let orders: Vec<(String, bool)> = manifest
        .orders
        .iter()
        .filter(|(_, def)| applies_to(&def.media, &index.media_type))
        .map(|(key, def)| (key.clone(), def.reverse))
        .collect();

    for (order_id, reverse) in orders {
        let mut order_pairs: Vec<(u32, SortKey)> = index
            .evaluated_logic
            .keys()
            .map(|&uid| {
                (
                    uid,
                    sort_key_for(index, uid, SortSection::Orders, &order_id),
                )
            })
            .collect();

        sort_by_key_then_id(&mut order_pairs, index);
        if reverse {
            order_pairs.reverse();
        }

        let sorted_uids: Vec<u32> = order_pairs.into_iter().map(|(uid, _)| uid).collect();
        index.orders_cache.insert(order_id, sorted_uids);
    }
}

fn sort_key_for(index: &TypeIndex, uid: u32, section: SortSection, key: &str) -> SortKey {
    let Some(eval) = index.evaluated_logic.get(&uid) else {
        return SortKey::Null;
    };

    let raw_key = match section {
        SortSection::Orders => eval.orders.get(key),
        SortSection::ShelfSorts => eval.shelf_sorts.get(key),
    };

    raw_key.cloned().unwrap_or(SortKey::Null)
}

/// Ascending sort key first; equal keys break by natural entity id.
fn sort_by_key_then_id(entries: &mut [(u32, SortKey)], index: &TypeIndex) {
    entries.sort_by(|a, b| {
        a.1.cmp(&b.1).then_with(|| {
            alphanumeric_sort::compare_str(entity_id(index, a.0), entity_id(index, b.0))
        })
    });
}

/// Ties on a sort key break by entity id, so a recompiled entity keeps its slot
/// even though its uid changes. A stale uid has no record; an empty id keeps
/// the comparison total instead of panicking.
fn entity_id(index: &TypeIndex, uid: u32) -> &str {
    index
        .entities
        .get(&uid)
        .map_or("", |record| record.id.as_str())
}
