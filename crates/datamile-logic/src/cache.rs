use std::collections::HashMap;

use crate::engine::{EntityRecord, LogicEngine};
use crate::order::{OrderInput, sort_order};
use crate::{SortKey, applies_to};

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

            let (sequence, set) = sort_order(&inputs);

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
}

/// The media type and id of one entity, or empty text for a stale uid.
fn entity_media_and_id(entities: &HashMap<u32, EntityRecord>, uid: u32) -> (&str, &str) {
    entities.get(&uid).map_or(("", ""), |record| {
        (record.media_type.as_str(), record.id.as_str())
    })
}
