use roaring::RoaringBitmap;
use serde::Serialize;

use crate::engine::{EntityRecord, LogicEngine};
use crate::{SortOrder, applies_to};

/// One library view request: which media, which library, how filtered and
/// sorted.
#[derive(Debug, Clone, Copy)]
pub struct ViewParams<'a> {
    pub media_type: &'a str,
    pub library: &'a str,
    pub library_filter: Option<&'a str>,
    pub sort: &'a str,
    /// The grouper key and value a view filters on. Both are present, or the
    /// filter is absent.
    pub filter: Option<(&'a str, &'a str)>,
    pub order: SortOrder,
}

/// One bucket of a sidebar grouping.
///
/// Buckets are flat today, so `children` is empty. The field keeps the shape
/// the web app already reads and leaves room for nested groupers.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct GrouperBucket {
    pub value: String,
    pub label: String,
    pub count: u64,
    pub children: Vec<GrouperBucket>,
}

impl LogicEngine {
    #[must_use]
    pub fn request_view(&self, params: ViewParams<'_>) -> Vec<String> {
        let Some(media_mask) = self.media_bitmaps.get(params.media_type) else {
            return Vec::new();
        };

        let mut final_mask = self.view_mask(media_mask, params.library);

        if let Some(lf) = params.library_filter
            && let Some(f_mask) = self.filters_cache.get(lf)
        {
            final_mask &= f_mask;
        }

        if let Some((fk, fv)) = params.filter {
            if fk == "search" {
                let needle = fv.to_lowercase();
                let mut searched = RoaringBitmap::new();
                for uid in &final_mask {
                    if let Some(record) = self.entities.get(&uid)
                        && entity_matches(record, &needle)
                    {
                        searched.insert(uid);
                    }
                }
                final_mask = searched;
            } else if let Some(grouper_vals) = self.groupers_cache.get(fk) {
                if let Some(grouper_mask) = grouper_vals.get(fv) {
                    final_mask &= grouper_mask;
                } else {
                    final_mask.clear();
                }
            }
        }

        let mut res: Vec<String> = if let Some(sorted_uids) =
            self.order_uids_for_view(params.media_type, params.sort)
        {
            self.ids_in_mask(sorted_uids.iter().copied(), &final_mask)
        } else {
            self.ids_in_mask(media_mask.iter(), &final_mask)
        };

        if params.order == SortOrder::Reverse {
            res.reverse();
        }
        res
    }

    #[must_use]
    pub fn request_shelf_view(
        &self,
        media_type: &str,
        shelf_key: &str,
        order_key: Option<&str>,
        order: SortOrder,
    ) -> Vec<String> {
        let Some(media_mask) = self.media_bitmaps.get(media_type) else {
            return Vec::new();
        };
        if !self
            .manifest
            .shelves
            .get(shelf_key)
            .is_some_and(|def| applies_to(&def.media, media_type))
        {
            return Vec::new();
        }
        let Some(native_uids) = self.shelves_cache.get(shelf_key) else {
            return Vec::new();
        };

        let mut uids: Vec<u32> = match order_key {
            Some(ok) if ok != "original" && self.order_covers(media_type, ok) => {
                if let Some(sorted_uids) = self.orders_cache.get(ok) {
                    let mut set = RoaringBitmap::new();
                    for &uid in native_uids {
                        if media_mask.contains(uid) {
                            set.insert(uid);
                        }
                    }
                    sorted_uids
                        .iter()
                        .filter(|uid| set.contains(**uid))
                        .copied()
                        .collect()
                } else {
                    native_uids
                        .iter()
                        .copied()
                        .filter(|uid| media_mask.contains(*uid))
                        .collect()
                }
            }
            _ => native_uids
                .iter()
                .copied()
                .filter(|uid| media_mask.contains(*uid))
                .collect(),
        };

        if order == SortOrder::Reverse {
            uids.reverse();
        }

        uids.iter()
            .filter_map(|uid| self.entities.get(uid).map(|record| record.id.clone()))
            .collect()
    }

    #[must_use]
    pub fn request_group(
        &self,
        media_type: &str,
        library: &str,
        library_filter: Option<&str>,
        grouper: &str,
    ) -> Vec<GrouperBucket> {
        let Some(media_mask) = self.media_bitmaps.get(media_type) else {
            return Vec::new();
        };

        let mut view_mask = self.view_mask(media_mask, library);
        if let Some(lf) = library_filter
            && let Some(f_mask) = self.filters_cache.get(lf)
        {
            view_mask &= f_mask;
        }
        if view_mask.is_empty() {
            return Vec::new();
        }

        self.build_grouper_items(grouper, &view_mask)
    }

    #[must_use]
    pub fn find_ids(&self, media_type: &str, query_str: &str) -> Vec<String> {
        let Some(media_mask) = self.media_bitmaps.get(media_type) else {
            return Vec::new();
        };

        let q = query_str.trim();
        if q.is_empty() {
            return media_mask
                .iter()
                .filter_map(|uid| self.entities.get(&uid).map(|record| record.id.clone()))
                .collect();
        }

        if let Some(uids) = self.libraries_cache.get(q) {
            return self.ids_in_mask(uids.iter(), media_mask);
        }
        if let Some(uids) = self.filters_cache.get(q) {
            return self.ids_in_mask(uids.iter(), media_mask);
        }
        if let Some(uids) = self.shelves_cache.get(q) {
            return self.ids_in_mask(uids.iter().copied(), media_mask);
        }

        let needle = q.to_lowercase();
        media_mask
            .iter()
            .filter_map(|uid| self.entities.get(&uid))
            .filter(|record| entity_matches(record, &needle))
            .map(|record| record.id.clone())
            .collect()
    }

    fn ids_in_mask(
        &self,
        uids: impl Iterator<Item = u32>,
        mask: &RoaringBitmap,
    ) -> Vec<String> {
        uids.filter(|uid| mask.contains(*uid))
            .filter_map(|uid| self.entities.get(&uid).map(|record| record.id.clone()))
            .collect()
    }

    fn order_covers(&self, media_type: &str, order_key: &str) -> bool {
        self.manifest
            .orders
            .get(order_key)
            .is_some_and(|def| applies_to(&def.media, media_type))
    }

    fn order_uids_for_view(&self, media_type: &str, sort: &str) -> Option<&[u32]> {
        if !self.order_covers(media_type, sort) {
            return None;
        }

        self.orders_cache.get(sort).map(Vec::as_slice)
    }

    /// Library mask, falling back to every entity of the media type for the
    /// default `library` view when the media type has no library membership.
    fn view_mask(&self, media_mask: &RoaringBitmap, library: &str) -> RoaringBitmap {
        let has_library_for_media = self
            .libraries_cache
            .values()
            .any(|bitmap| !(bitmap & media_mask).is_empty());

        if !has_library_for_media && library == "library" {
            return media_mask.clone();
        }

        let mut mask = self
            .libraries_cache
            .get(library)
            .cloned()
            .unwrap_or_default();
        mask &= media_mask;
        mask
    }
}

fn entity_matches(record: &EntityRecord, needle: &str) -> bool {
    record.id.to_lowercase().contains(needle)
        || record.search_texts.iter().any(|text| text.contains(needle))
}
