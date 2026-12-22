use std::cmp::Ordering;
use std::collections::HashMap;

use roaring::RoaringBitmap;

use crate::engine::{EntityRecord, LogicEngine};
use crate::order::{OrderInput, sort_order};
use crate::query::GrouperBucket;
use crate::{SortKey, applies_to};

/// One flat grouper bucket: the value is both the key and the label.
struct FlatBucket {
    pub value: String,
    pub count: u64,
}

impl LogicEngine {
    pub fn build_cache(&mut self) {
        for bitmap in self.media_bitmaps.values_mut() {
            bitmap.clear();
        }
        for (&uid, record) in &self.entities {
            self.media_bitmaps
                .entry(record.media_type.clone())
                .or_default()
                .insert(uid);
        }

        self.rebuild_identity_order();
        self.populate_eval_caches();
        self.populate_groupers_cache();
        self.populate_shelves_cache();
        self.populate_orders_cache();
    }

    /// Flat grouper nodes for `grouper_id` intersected with `view_mask`.
    pub(crate) fn build_grouper_items(
        &self,
        grouper_id: &str,
        view_mask: &RoaringBitmap,
    ) -> Vec<GrouperBucket> {
        let def = self.manifest.groupers.get(grouper_id);
        let reverse = def.is_some_and(|g| g.reverse);
        let ranks: HashMap<&str, usize> = match def {
            Some(g) => g
                .groups
                .iter()
                .enumerate()
                .map(|(rank, name)| (name.as_str(), rank))
                .collect(),
            None => HashMap::new(),
        };

        let Some(groups) = self.groupers_cache.get(grouper_id) else {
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
                    count: intersection.len(),
                })
            })
            .collect();

        buckets.sort_by(|a, b| {
            match (ranks.get(a.value.as_str()), ranks.get(b.value.as_str())) {
                (Some(a_rank), Some(b_rank)) => a_rank.cmp(b_rank),
                (Some(_), None) => Ordering::Less,
                (None, Some(_)) => Ordering::Greater,
                (None, None) => alphanumeric_sort::compare_str(&a.value, &b.value),
            }
        });
        if reverse {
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

    fn populate_eval_caches(&mut self) {
        self.libraries_cache.clear();
        self.filters_cache.clear();
        self.shelves_cache.clear();

        for (&uid, eval_res) in &self.evaluated_logic {
            let Some(media_type) = self
                .entities
                .get(&uid)
                .map(|record| record.media_type.clone())
            else {
                continue;
            };

            for lib_id in &eval_res.libraries {
                if self
                    .manifest
                    .libraries
                    .get(lib_id)
                    .is_some_and(|def| applies_to(&def.media, &media_type))
                {
                    self.libraries_cache
                        .entry(lib_id.clone())
                        .or_default()
                        .insert(uid);
                }
            }

            for filter_id in &eval_res.filters {
                if self
                    .manifest
                    .filters
                    .get(filter_id)
                    .is_some_and(|def| applies_to(&def.media, &media_type))
                {
                    self.filters_cache
                        .entry(filter_id.clone())
                        .or_default()
                        .insert(uid);
                }
            }

            for shelf_id in &eval_res.shelves {
                if self
                    .manifest
                    .shelves
                    .get(shelf_id)
                    .is_some_and(|def| applies_to(&def.media, &media_type))
                {
                    self.shelves_cache
                        .entry(shelf_id.clone())
                        .or_default()
                        .push(uid);
                }
            }
        }
    }

    fn populate_groupers_cache(&mut self) {
        self.groupers_cache.clear();

        for (&uid, eval_res) in &self.evaluated_logic {
            for (grouper_id, names) in &eval_res.groupers {
                let entry = self.groupers_cache.entry(grouper_id.clone()).or_default();

                for name in names {
                    if !name.is_empty() {
                        entry.entry(name.clone()).or_default().insert(uid);
                    }
                }
            }
        }
    }

    fn populate_shelves_cache(&mut self) {
        let native = std::mem::take(&mut self.shelves_cache);
        let mut sorted = HashMap::new();

        for (shelf_key, def) in &self.manifest.shelves {
            let Some(uids) = native.get(shelf_key) else {
                continue;
            };

            let mut pairs: Vec<(u32, SortKey)> = uids
                .iter()
                .map(|&uid| (uid, self.shelf_sort_key(uid, shelf_key)))
                .collect();

            sort_by_key_then_id(&mut pairs, &self.entities);
            if def.reverse {
                pairs.reverse();
            }

            sorted.insert(
                shelf_key.clone(),
                pairs.into_iter().map(|(uid, _)| uid).collect(),
            );
        }

        self.shelves_cache = sorted;
    }

    fn rebuild_identity_order(&mut self) {
        let mut order: Vec<u32> = self.entities.keys().copied().collect();
        order.sort_by(|&a, &b| {
            let (a_media, a_id) = entity_media_and_id(&self.entities, a);
            let (b_media, b_id) = entity_media_and_id(&self.entities, b);
            alphanumeric_sort::compare_str(a_media, b_media)
                .then_with(|| alphanumeric_sort::compare_str(a_id, b_id))
        });

        self.identity_rank = vec![0; self.next_uid as usize];
        for (rank, &uid) in order.iter().enumerate() {
            self.identity_rank[uid as usize] = rank as u32;
        }
        self.identity_order = order;
    }

    fn populate_orders_cache(&mut self) {
        let mut orders = HashMap::new();
        let mut order_sets = HashMap::new();

        for (order_id, def) in &self.manifest.orders {
            let inputs: Vec<OrderInput<'_>> = self
                .identity_order
                .iter()
                .map(|&uid| OrderInput {
                    uid,
                    identity_rank: self.identity_rank[uid as usize],
                    key: self.order_key_for(uid, order_id, &def.media),
                })
                .collect();

            let (mut sequence, set) = sort_order(&inputs);
            if def.reverse {
                sequence.reverse();
            }

            orders.insert(order_id.clone(), sequence);
            order_sets.insert(order_id.clone(), set);
        }

        self.orders_cache = orders;
        self.order_sets_cache = order_sets;
    }

    fn order_key_for<'a>(
        &'a self,
        uid: u32,
        order_id: &str,
        media: &[String],
    ) -> Option<&'a SortKey> {
        let record = self.entities.get(&uid)?;
        if !applies_to(media, &record.media_type) {
            return None;
        }

        let eval = self.evaluated_logic.get(&uid)?;
        eval.orders.get(order_id)
    }

    fn shelf_sort_key(&self, uid: u32, key: &str) -> SortKey {
        let Some(eval) = self.evaluated_logic.get(&uid) else {
            return SortKey::Null;
        };

        eval.shelf_sorts.get(key).cloned().unwrap_or(SortKey::Null)
    }
}

/// Ascending sort key first; equal keys break by the natural entity identity.
fn sort_by_key_then_id(
    entries: &mut [(u32, SortKey)],
    entities: &HashMap<u32, EntityRecord>,
) {
    entries.sort_by(|a, b| {
        a.1.cmp(&b.1).then_with(|| {
            let (a_media, a_id) = entity_media_and_id(entities, a.0);
            let (b_media, b_id) = entity_media_and_id(entities, b.0);
            alphanumeric_sort::compare_str(a_media, b_media)
                .then_with(|| alphanumeric_sort::compare_str(a_id, b_id))
        })
    });
}

/// Ties on a sort key break by the entity media type and id, so a recompiled
/// entity keeps its slot even though its uid changes. A stale uid has no
/// record; an empty pair keeps the comparison total instead of panicking.
fn entity_media_and_id(entities: &HashMap<u32, EntityRecord>, uid: u32) -> (&str, &str) {
    entities.get(&uid).map_or(("", ""), |record| {
        (record.media_type.as_str(), record.id.as_str())
    })
}
