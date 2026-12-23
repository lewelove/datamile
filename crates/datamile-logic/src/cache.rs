use std::collections::HashMap;

use datamile_lock::{Locator, expand_locator};

use crate::SortKey;
use crate::engine::{EntityRecord, LogicEngine};
use crate::order::{OrderInput, sort_order};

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
        self.populate_facets_cache();
        self.populate_orders_cache();
    }

    fn populate_eval_caches(&mut self) {
        self.filters_cache.clear();

        for (&uid, eval_res) in &self.evaluated_logic {
            let Some(media_type) = self
                .entities
                .get(&uid)
                .map(|record| record.media_type.clone())
            else {
                continue;
            };
            for filter_id in &eval_res.filters {
                let covered = self
                    .manifest
                    .filters
                    .get(filter_id)
                    .is_some_and(|def| reads_cover(&def.reads, &media_type));
                if covered {
                    self.filters_cache
                        .entry(filter_id.clone())
                        .or_default()
                        .insert(uid);
                }
            }
        }
    }

    fn populate_facets_cache(&mut self) {
        self.facets_cache.clear();

        for (&uid, eval_res) in &self.evaluated_logic {
            let Some(media_type) = self
                .entities
                .get(&uid)
                .map(|record| record.media_type.clone())
            else {
                continue;
            };
            for (facet_id, values) in &eval_res.facets {
                let covered = self
                    .manifest
                    .facets
                    .get(facet_id)
                    .is_some_and(|def| reads_cover(&def.reads, &media_type));
                if !covered {
                    continue;
                }
                let entry = self.facets_cache.entry(facet_id.clone()).or_default();
                for value in values {
                    if !value.is_empty() {
                        entry.entry(value.clone()).or_default().insert(uid);
                    }
                }
            }
        }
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

        for order_id in self.manifest.orders.keys() {
            let inputs: Vec<OrderInput<'_>> = self
                .identity_order
                .iter()
                .map(|&uid| OrderInput {
                    uid,
                    identity_rank: self.identity_rank[uid as usize],
                    key: self.order_key_for(uid, order_id),
                })
                .collect();

            let (sequence, set) = sort_order(&inputs);

            orders.insert(order_id.clone(), sequence);
            order_sets.insert(order_id.clone(), set);
        }

        self.orders_cache = orders;
        self.order_sets_cache = order_sets;
    }

    fn order_key_for(&self, uid: u32, order_id: &str) -> Option<&SortKey> {
        let record = self.entities.get(&uid)?;
        let def = self.manifest.orders.get(order_id)?;
        if !reads_cover(&def.reads, &record.media_type) {
            return None;
        }
        let eval = self.evaluated_logic.get(&uid)?;
        eval.orders.get(order_id)
    }
}

/// Whether any read names the Media type in its first step.
fn reads_cover(reads: &[String], media_type: &str) -> bool {
    reads.iter().any(|read| {
        expand_locator(Locator::from(read.as_str()))
            .is_ok_and(|expanded| expanded.media == media_type)
    })
}

/// The media type and id of one entity, or empty text for a stale uid.
fn entity_media_and_id(entities: &HashMap<u32, EntityRecord>, uid: u32) -> (&str, &str) {
    entities.get(&uid).map_or(("", ""), |record| {
        (record.media_type.as_str(), record.id.as_str())
    })
}
