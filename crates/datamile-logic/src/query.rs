//! Id search over the one universe.

use crate::engine::{EntityRecord, LogicEngine};

impl LogicEngine {
    /// Resolves a query string to entity ids of one media type.
    ///
    /// An empty query returns every id of the media type. A query that names a
    /// Filter returns that Filter's ids. Any other query is a case-insensitive
    /// substring search over the entity id and its search texts.
    #[must_use]
    pub fn find_ids(&self, media_type: &str, query_str: &str) -> Vec<String> {
        let Some(media_mask) = self.media_bitmaps.get(media_type) else {
            return Vec::new();
        };

        let query = query_str.trim();
        if query.is_empty() {
            return media_mask
                .iter()
                .filter_map(|uid| self.entities.get(&uid).map(|record| record.id.clone()))
                .collect();
        }

        if let Some(uids) = self.filters_cache.get(query) {
            return uids
                .iter()
                .filter(|uid| media_mask.contains(*uid))
                .filter_map(|uid| self.entities.get(&uid).map(|record| record.id.clone()))
                .collect();
        }

        let needle = query.to_lowercase();
        media_mask
            .iter()
            .filter_map(|uid| self.entities.get(&uid))
            .filter(|record| entity_matches(record, &needle))
            .map(|record| record.id.clone())
            .collect()
    }
}

fn entity_matches(record: &EntityRecord, needle: &str) -> bool {
    record.id.to_lowercase().contains(needle)
        || record.search_texts.iter().any(|text| text.contains(needle))
}
