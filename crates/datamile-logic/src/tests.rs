use std::cmp::Ordering;
use std::collections::{BTreeSet, HashMap};
use std::path::PathBuf;
use std::sync::Arc;

use datamile_lock::{EntityKey, Step};
use serde_json::value::RawValue;
use serde_json::{Value, json};

use crate::engine::{
    CachedImageLookup, EntityRecord, EvaluatedEntity, ImageEditMeta, ImageSpecMeta,
    ImageUpsert, LocationOwner, LogicEngine,
};
use crate::{
    LogicManifest, PresetDef, Sequence, SetExpr, SortKey, SortOrder, ViewParams,
    ViewRequest,
};

const ALBUM: &str = "album";
const BOOK: &str = "book";

fn manifest() -> LogicManifest {
    let mut manifest: LogicManifest = serde_json::from_value(json!({
        "filters": { "owned": { "media": "album", "label": "Owned" } },
        "groupers": { "genre": { "media": "album", "label": "Genre" } },
        "orders": { "alpha": { "media": "album", "label": "A-Z" } },
        "libraries": { "all": { "media": "album", "label": "All" } },
        "shelves": { "recent": { "media": "album", "label": "Recent" } },
        "cabinets": {}
    }))
    .expect("manifest fixture parses");
    manifest.normalize();
    manifest
}

fn record(media_type: &str, id: &str, path: &str) -> EntityRecord {
    let lock = json!({
        media_type: {
            "id": id,
            "location": { "kind": "dir", "path": path },
        }
    });
    let dict = json!({ "id": id, "tags": {}, "objects": {}, "images": {} });

    EntityRecord {
        media_type: media_type.to_string(),
        id: id.to_string(),
        path: PathBuf::from(path),
        raw_json: Arc::from(lock.to_string()),
        dict_raw: RawValue::from_string(dict.to_string()).expect("raw value"),
        search_texts: vec![id.to_lowercase()],
        locations: vec![LocationOwner {
            path: PathBuf::from(path),
            steps: Vec::new(),
            is_file: false,
        }],
        image_namespaces: vec![("main".to_string(), format!("{id}-img"))],
    }
}

fn eval(
    library: &str,
    filter: &str,
    shelf: &str,
    genre: &str,
    title: &str,
) -> EvaluatedEntity {
    EvaluatedEntity {
        libraries: BTreeSet::from([library.to_string()]),
        filters: BTreeSet::from([filter.to_string()]),
        shelves: BTreeSet::from([shelf.to_string()]),
        groupers: HashMap::from([("genre".to_string(), vec![genre.to_string()])]),
        orders: HashMap::from([(
            "alpha".to_string(),
            SortKey::String(title.to_string()),
        )]),
        shelf_sorts: HashMap::from([(
            shelf.to_string(),
            SortKey::String(title.to_string()),
        )]),
    }
}

/// The default view request for one media type, library and sort key.
fn view_params<'a>(
    media_type: &'a str,
    library: &'a str,
    sort: &'a str,
) -> ViewParams<'a> {
    ViewParams {
        media_type,
        library,
        library_filter: None,
        sort,
        filter: None,
        order: SortOrder::Forward,
    }
}

/// A record whose own image namespaces point at one content address.
fn record_with_image(
    media_type: &str,
    id: &str,
    path: &str,
    address: &str,
) -> EntityRecord {
    EntityRecord {
        image_namespaces: vec![("main".to_string(), address.to_string())],
        ..record(media_type, id, path)
    }
}

fn spec() -> ImageSpecMeta {
    ImageSpecMeta {
        edit: Some(ImageEditMeta {
            fit: "inside".to_string(),
            filter: "catmullrom".to_string(),
            width: 1080,
            height: 1080,
        }),
    }
}

/// One image upsert: address, rendering spec, and the absolute source path.
fn image(address: &str, source: &str) -> ImageUpsert {
    ImageUpsert {
        address: address.to_string(),
        spec: spec(),
        source: PathBuf::from(source),
    }
}

fn engine_with_two_entities() -> LogicEngine {
    let mut engine = LogicEngine::new(PathBuf::from("/config/init.lua"), manifest());
    engine.set_declared_media(&[ALBUM.to_string()]);

    engine
        .upsert_entity(
            record(ALBUM, "a", "/library/a"),
            vec![image("a-img", "/library/a/cover.jpg")],
            eval("all", "owned", "recent", "Rock", "Beta"),
        )
        .expect("first entity ingests");
    engine
        .upsert_entity(
            record(ALBUM, "b", "/library/b"),
            vec![image("b-img", "/library/b/cover.jpg")],
            eval("all", "owned", "recent", "Jazz", "Alpha"),
        )
        .expect("second entity ingests");
    engine.build_cache();

    engine
}

/// A reload reads each entity's stored text and media type without parsing
/// the lock.
///
/// This catches an input builder that re-serializes a typed lock or loses the
/// media type.
#[test]
fn evaluation_inputs_hand_out_the_stored_json() {
    let engine = engine_with_two_entities();
    let mut uids = BTreeSet::new();
    let mut ids = Vec::new();

    for input in engine.evaluation_inputs() {
        assert_eq!(&*input.media_type, ALBUM);
        uids.insert(input.uid);

        let lock: Value = serde_json::from_str(&input.raw_json).expect("stored json");
        let id = lock[ALBUM]["id"].as_str().expect("entity id");
        ids.push(id.to_string());
    }

    ids.sort();
    assert_eq!(ids, vec!["a".to_string(), "b".to_string()]);
    assert_eq!(uids.len(), 2, "every entity has its own uid");
}

/// An entity keeps its uid when an evaluation pass swaps the manifest.
/// This catches a reload that rebuilds the index and renumbers every entity.
#[test]
fn an_entity_keeps_one_uid_across_a_reload() {
    let mut engine = engine_with_two_entities();
    let before = entity_uids(&engine);

    let results: HashMap<u32, EvaluatedEntity> = engine
        .evaluation_inputs()
        .iter()
        .map(|input| (input.uid, eval("all", "owned", "recent", "Rock", "Beta")))
        .collect();
    engine.apply_evaluations(&PathBuf::from("/config/init.lua"), manifest(), results);

    assert_eq!(before, entity_uids(&engine));
}

/// Maps each entity identity to its uid.
fn entity_uids(engine: &LogicEngine) -> HashMap<(String, String), u32> {
    engine
        .evaluation_inputs()
        .iter()
        .map(|input| {
            let lock: Value = serde_json::from_str(&input.raw_json).expect("stored json");
            let media = input.media_type.to_string();
            let id = lock[media.as_str()]["id"]
                .as_str()
                .expect("entity id")
                .to_string();
            ((media, id), input.uid)
        })
        .collect()
}

/// Applying a pass swaps the manifest and rebuilds the views. An entity with
/// no result loses its old evaluation.
///
/// This catches a reload that keeps serving the previous library membership
/// for an entity whose hook failed.
#[test]
fn apply_evaluations_drops_stale_results() {
    let mut engine = engine_with_two_entities();
    let mut results = HashMap::new();

    for input in engine.evaluation_inputs() {
        let lock: Value = serde_json::from_str(&input.raw_json).expect("stored json");
        if lock[ALBUM]["id"] == json!("a") {
            results.insert(input.uid, eval("all", "owned", "recent", "Rock", "Beta"));
        }
    }

    engine.apply_evaluations(&PathBuf::from("/config/next.lua"), manifest(), results);

    assert_eq!(
        engine.request_view(view_params(ALBUM, "all", "alpha")),
        vec!["a".to_string()],
        "only the evaluated entity stays in the view"
    );
    assert_eq!(engine.config_path, PathBuf::from("/config/next.lua"));
}

/// One entity's failed evaluation does not drop its siblings.
///
/// The caller turns a hook failure into an empty result, so the entity stays
/// indexed and unfiltered while the valid entities keep their evaluations.
#[test]
fn apply_evaluations_isolates_one_failed_entity() {
    let mut engine = engine_with_two_entities();
    let mut results = HashMap::new();

    for input in engine.evaluation_inputs() {
        let lock: Value = serde_json::from_str(&input.raw_json).expect("stored json");
        let evaluation = if lock[ALBUM]["id"] == json!("a") {
            eval("all", "owned", "recent", "Rock", "Beta")
        } else {
            EvaluatedEntity::default()
        };

        results.insert(input.uid, evaluation);
    }

    engine.apply_evaluations(&PathBuf::from("/config/init.lua"), manifest(), results);

    assert_eq!(
        engine.request_view(view_params(ALBUM, "all", "alpha")),
        vec!["a".to_string()],
        "the failed entity stays indexed but out of the library"
    );
    assert_eq!(engine.entity_count(), 2, "the failed entity is not dropped");
}

/// Tied order keys fall back to the entity id, so the view is stable even when
/// an entity is removed and re-upserted with a fresh uid. Covers both an
/// all-`nil` order and identical present keys.
#[test]
fn order_ties_break_by_entity_id_across_uid_churn() {
    let expected = vec!["a".to_string(), "b".to_string(), "c".to_string()];

    for key in [SortKey::Null, SortKey::Number(1)] {
        let (before, after) = tied_order_views(&key);

        assert_eq!(before, expected, "key {key:?} before churn");
        assert_eq!(after, expected, "key {key:?} after churn");
    }
}

fn tied_order_views(key: &SortKey) -> (Vec<String>, Vec<String>) {
    let mut engine = LogicEngine::new(PathBuf::from("/config/init.lua"), manifest());
    let payload = EvaluatedEntity {
        libraries: BTreeSet::from(["all".to_string()]),
        orders: HashMap::from([("alpha".to_string(), key.clone())]),
        ..EvaluatedEntity::default()
    };

    for id in ["b", "c", "a"] {
        engine
            .upsert_entity(
                record(ALBUM, id, &format!("/library/{id}")),
                vec![],
                payload.clone(),
            )
            .expect("entity ingests");
    }
    engine.build_cache();

    let before = engine.request_view(view_params(ALBUM, "all", "alpha"));

    engine.remove_entity_by_id(ALBUM, "a");
    engine
        .upsert_entity(record(ALBUM, "a", "/library/a"), vec![], payload)
        .expect("entity re-ingests");
    engine.build_cache();

    let after = engine.request_view(view_params(ALBUM, "all", "alpha"));

    (before, after)
}

/// One entity and its optional Order key for a cache test.
#[derive(Clone)]
struct OrderCase {
    media: String,
    id: String,
    key: Option<SortKey>,
}

impl OrderCase {
    fn new(media: &str, id: impl Into<String>, key: Option<SortKey>) -> Self {
        Self {
            media: media.to_string(),
            id: id.into(),
            key,
        }
    }
}

/// Builds an engine with one key per entity and order `alpha`.
fn engine_with_order_keys(manifest: LogicManifest, entries: &[OrderCase]) -> LogicEngine {
    let mut engine = LogicEngine::new(PathBuf::from("/config/init.lua"), manifest);
    let mut media: Vec<String> =
        entries.iter().map(|entry| entry.media.clone()).collect();
    media.sort();
    media.dedup();
    engine.set_declared_media(&media);
    for entry in entries {
        let payload = EvaluatedEntity {
            orders: entry
                .key
                .clone()
                .map(|key| ("alpha".to_string(), key))
                .into_iter()
                .collect(),
            ..EvaluatedEntity::default()
        };
        engine
            .upsert_entity(
                record(
                    &entry.media,
                    &entry.id,
                    &format!("/library/{}/{}", entry.media, entry.id),
                ),
                Vec::new(),
                payload,
            )
            .expect("entity ingests");
    }
    engine.build_cache();
    engine
}

/// The Order sequence as `(media type, id)` pairs.
fn ordered_identities(engine: &LogicEngine) -> Vec<(String, String)> {
    engine.orders_cache["alpha"]
        .iter()
        .map(|uid| {
            let record = &engine.entities[uid];
            (record.media_type.clone(), record.id.clone())
        })
        .collect()
}

/// The keyed ids in Order sequence order.
fn keyed_ids(engine: &LogicEngine) -> Vec<String> {
    let set = &engine.order_sets_cache["alpha"];
    engine.orders_cache["alpha"]
        .iter()
        .filter(|uid| set.contains(**uid))
        .map(|uid| engine.entities[uid].id.clone())
        .collect()
}

/// Equal hook keys break by `(media type, id)` in natural order.
/// This checks that the order stays stable when a recompile changes uids.
#[test]
fn order_equal_keys_break_by_identity_across_uid_churn() {
    let entries = vec![
        OrderCase::new(BOOK, "a", Some(SortKey::String("same".to_string()))),
        OrderCase::new(ALBUM, "b", Some(SortKey::String("same".to_string()))),
        OrderCase::new(ALBUM, "a", Some(SortKey::String("same".to_string()))),
    ];
    let first = engine_with_order_keys(multi_media_manifest(), &entries);

    let mut reversed = entries.clone();
    reversed.reverse();
    let second = engine_with_order_keys(multi_media_manifest(), &reversed);

    let expected = vec![
        (ALBUM.to_string(), "a".to_string()),
        (ALBUM.to_string(), "b".to_string()),
        (BOOK.to_string(), "a".to_string()),
    ];
    assert_eq!(ordered_identities(&first), expected);
    assert_eq!(ordered_identities(&second), expected);
    assert_ne!(first.id_to_uid, second.id_to_uid);
}

/// Keyless and uncovered entities form the tail in identity order.
/// This checks that zero, all-nil, missing, and uncovered keys sort last.
#[test]
fn order_keyless_and_uncovered_entities_form_the_tail() {
    let entries = vec![
        OrderCase::new(ALBUM, "keyed", Some(SortKey::String("A".to_string()))),
        OrderCase::new(ALBUM, "nil", Some(SortKey::Null)),
        OrderCase::new(ALBUM, "zero", Some(SortKey::Tuple(Vec::new()))),
        OrderCase::new(
            ALBUM,
            "all_nil",
            Some(SortKey::Tuple(vec![SortKey::Null, SortKey::Null])),
        ),
        OrderCase::new(BOOK, "book", Some(SortKey::String("A".to_string()))),
    ];
    let engine = engine_with_order_keys(manifest(), &entries);

    assert_eq!(
        ordered_identities(&engine),
        vec![
            (ALBUM.to_string(), "keyed".to_string()),
            (ALBUM.to_string(), "all_nil".to_string()),
            (ALBUM.to_string(), "nil".to_string()),
            (ALBUM.to_string(), "zero".to_string()),
            (BOOK.to_string(), "book".to_string()),
        ]
    );
    assert_eq!(keyed_ids(&engine), vec!["keyed".to_string()]);
}

/// Tuple keys compare slot by slot with missing, number, string, and nil order.
/// This checks prefix, trailing nil, middle nil, and empty string slots.
#[test]
fn order_tuples_compare_slots_with_nil_and_empty_string() {
    let key = |slots: Vec<SortKey>| Some(SortKey::Tuple(slots));
    let entries = vec![
        OrderCase::new(
            ALBUM,
            "a_nil",
            key(vec![SortKey::String("a".to_string()), SortKey::Null]),
        ),
        OrderCase::new(
            ALBUM,
            "a_b",
            key(vec![
                SortKey::String("a".to_string()),
                SortKey::String("b".to_string()),
            ]),
        ),
        OrderCase::new(ALBUM, "a", key(vec![SortKey::String("a".to_string())])),
        OrderCase::new(
            ALBUM,
            "multi",
            key(vec![
                SortKey::String("a".to_string()),
                SortKey::Number(2),
                SortKey::String("c".to_string()),
            ]),
        ),
        OrderCase::new(ALBUM, "empty", key(vec![SortKey::String(String::new())])),
        OrderCase::new(
            ALBUM,
            "nil_first",
            key(vec![SortKey::Null, SortKey::String("a".to_string())]),
        ),
        OrderCase::new(
            ALBUM,
            "middle_nil",
            key(vec![
                SortKey::String("a".to_string()),
                SortKey::Null,
                SortKey::String("z".to_string()),
            ]),
        ),
    ];
    let engine = engine_with_order_keys(manifest(), &entries);

    assert_eq!(
        ordered_identities(&engine)
            .into_iter()
            .map(|(_, id)| id)
            .collect::<Vec<_>>(),
        vec![
            "empty",
            "a",
            "multi",
            "a_b",
            "a_nil",
            "middle_nil",
            "nil_first"
        ]
    );
}

/// Mixed number and string slots follow the spec kind order.
/// This checks numeric comparison, natural strings, and nil last.
#[test]
fn order_mixed_number_and_string_slots_sort_by_spec() {
    let key = |slot: SortKey| Some(SortKey::Tuple(vec![slot]));
    let entries = vec![
        OrderCase::new(ALBUM, "ten", key(SortKey::Number(10))),
        OrderCase::new(ALBUM, "two", key(SortKey::Number(2))),
        OrderCase::new(
            ALBUM,
            "track10",
            key(SortKey::String("track 10".to_string())),
        ),
        OrderCase::new(ALBUM, "track2", key(SortKey::String("track 2".to_string()))),
        OrderCase::new(ALBUM, "nil", key(SortKey::Null)),
    ];
    let engine = engine_with_order_keys(manifest(), &entries);

    assert_eq!(
        ordered_identities(&engine)
            .into_iter()
            .map(|(_, id)| id)
            .collect::<Vec<_>>(),
        vec!["two", "ten", "track2", "track10", "nil"]
    );
}

/// Integer Order keys keep their exact value above 2^53.
/// This checks that two close large integers do not collapse to one float.
#[test]
fn order_integer_keys_keep_precision_above_2_53() {
    let base = 9_007_199_254_740_992_i64;
    let key = |number: i64| Some(SortKey::Tuple(vec![SortKey::Number(number)]));
    let entries = vec![
        OrderCase::new(ALBUM, "a", key(base + 1)),
        OrderCase::new(ALBUM, "b", key(base)),
    ];
    let engine = engine_with_order_keys(manifest(), &entries);

    assert_eq!(
        ordered_identities(&engine)
            .into_iter()
            .map(|(_, id)| id)
            .collect::<Vec<_>>(),
        vec!["b", "a"]
    );
}

/// Order tuples work at lengths zero, one, two, five, six, eight, and sixteen.
/// This checks the inline slots and the spill list together.
#[test]
fn order_tuples_work_at_every_tested_length() {
    let key = |len: usize| {
        Some(SortKey::Tuple(
            (1..=len)
                .map(|value| {
                    SortKey::Number(i64::try_from(value).expect("length fits in i64"))
                })
                .collect(),
        ))
    };
    let lengths = [0usize, 1, 2, 5, 6, 8, 16];
    let entries: Vec<OrderCase> = lengths
        .iter()
        .map(|&len| OrderCase::new(ALBUM, format!("len{len}"), key(len)))
        .collect();
    let engine = engine_with_order_keys(manifest(), &entries);

    let expected = vec!["len1", "len2", "len5", "len6", "len8", "len16", "len0"];
    assert_eq!(
        ordered_identities(&engine)
            .into_iter()
            .map(|(_, id)| id)
            .collect::<Vec<_>>(),
        expected
    );
    assert_eq!(
        keyed_ids(&engine),
        vec![
            "len1".to_string(),
            "len2".to_string(),
            "len5".to_string(),
            "len6".to_string(),
            "len8".to_string(),
            "len16".to_string(),
        ]
    );
}

/// A string slot with more than the rank limit unique values uses the direct
/// path.
/// This checks that direct strings compare in natural order.
#[test]
fn order_direct_string_slots_compare_beyond_the_rank_limit() {
    let count = crate::order::RANK_LIMIT + 6;
    let entries: Vec<OrderCase> = (0..count)
        .map(|index| {
            OrderCase::new(
                ALBUM,
                format!("id{index:04}"),
                Some(SortKey::Tuple(vec![SortKey::String(format!(
                    "Track {index}"
                ))])),
            )
        })
        .collect();
    let engine = engine_with_order_keys(manifest(), &entries);

    let ordered: Vec<String> = ordered_identities(&engine)
        .into_iter()
        .map(|(_, id)| id)
        .collect();
    let expected: Vec<String> = (0..count).map(|index| format!("id{index:04}")).collect();
    assert_eq!(ordered, expected);
}

/// A number slot in the spill list with more than the rank limit unique values
/// uses the direct path.
/// This checks that direct numbers compare numerically and the spill list is
/// read for long tuples.
#[test]
fn order_direct_number_slots_compare_beyond_the_rank_limit() {
    let count = crate::order::RANK_LIMIT + 6;
    let entries: Vec<OrderCase> = (0..count)
        .map(|index| {
            let number = i64::try_from(index).expect("index fits in i64");
            OrderCase::new(
                ALBUM,
                format!("id{index:04}"),
                Some(SortKey::Tuple(vec![
                    SortKey::String("same".to_string()),
                    SortKey::Number(1),
                    SortKey::Number(2),
                    SortKey::Number(3),
                    SortKey::Number(4),
                    SortKey::Number(number),
                ])),
            )
        })
        .collect();
    let engine = engine_with_order_keys(manifest(), &entries);

    let ordered: Vec<String> = ordered_identities(&engine)
        .into_iter()
        .map(|(_, id)| id)
        .collect();
    let expected: Vec<String> = (0..count).map(|index| format!("id{index:04}")).collect();
    assert_eq!(ordered, expected);
}

/// The Order set form holds keyed entities and the sequence holds all entities.
/// This checks that both forms are rebuilt from the same sort.
#[test]
fn order_set_form_and_sequence_form_match_the_spec() {
    let entries = vec![
        OrderCase::new(ALBUM, "keyed", Some(SortKey::String("A".to_string()))),
        OrderCase::new(ALBUM, "keyless", None),
        OrderCase::new(BOOK, "uncovered", Some(SortKey::String("A".to_string()))),
    ];
    let engine = engine_with_order_keys(manifest(), &entries);

    let keyed_uid = engine.id_to_uid[&(ALBUM.to_string(), "keyed".to_string())];
    let keyless_uid = engine.id_to_uid[&(ALBUM.to_string(), "keyless".to_string())];
    let uncovered_uid = engine.id_to_uid[&(BOOK.to_string(), "uncovered".to_string())];
    let set = &engine.order_sets_cache["alpha"];

    assert!(set.contains(keyed_uid));
    assert!(!set.contains(keyless_uid));
    assert!(!set.contains(uncovered_uid));
    assert_eq!(
        engine.orders_cache["alpha"],
        vec![keyed_uid, keyless_uid, uncovered_uid]
    );
}

/// Missing and nil sort keys sink below present values (`NULLS LAST`).
#[test]
fn order_places_null_keys_last() {
    let mut engine = LogicEngine::new(PathBuf::from("/config/init.lua"), manifest());

    for (id, key) in [
        ("a", SortKey::Null),
        ("b", SortKey::String("x".to_string())),
    ] {
        let payload = EvaluatedEntity {
            libraries: BTreeSet::from(["all".to_string()]),
            orders: HashMap::from([("alpha".to_string(), key)]),
            ..EvaluatedEntity::default()
        };
        engine
            .upsert_entity(
                record(ALBUM, id, &format!("/library/{id}")),
                vec![],
                payload,
            )
            .expect("entity ingests");
    }
    engine.build_cache();

    assert_eq!(
        engine.request_view(view_params(ALBUM, "all", "alpha")),
        vec!["b".to_string(), "a".to_string()]
    );
}

/// Shelf ties break by entity id for both `nil` and identical keys, and
/// `reverse` simply flips the sorted list.
#[test]
fn shelf_ties_break_by_entity_id_and_reverse_flips_the_list() {
    for key in [SortKey::Null, SortKey::Number(1)] {
        let mut engine = LogicEngine::new(PathBuf::from("/config/init.lua"), manifest());
        let payload = EvaluatedEntity {
            shelves: BTreeSet::from(["recent".to_string()]),
            shelf_sorts: HashMap::from([("recent".to_string(), key.clone())]),
            ..EvaluatedEntity::default()
        };

        for id in ["b", "c", "a"] {
            engine
                .upsert_entity(
                    record(ALBUM, id, &format!("/library/{id}")),
                    vec![],
                    payload.clone(),
                )
                .expect("entity ingests");
        }
        engine.build_cache();

        assert_eq!(
            engine.request_shelf_view(ALBUM, "recent", None, SortOrder::Forward),
            vec!["a".to_string(), "b".to_string(), "c".to_string()],
            "key {key:?} forward"
        );
        assert_eq!(
            engine.request_shelf_view(ALBUM, "recent", None, SortOrder::Reverse),
            vec!["c".to_string(), "b".to_string(), "a".to_string()],
            "key {key:?} reverse"
        );
    }
}

/// Ingestion registers the entity path owner and image addresses so lookups
/// resolve.
#[test]
fn upsert_entity_registers_lookups() {
    let engine = engine_with_two_entities();

    assert!(engine.entity_record(ALBUM, "a").is_some());
    assert_eq!(
        engine.entity_id_by_path(ALBUM, &PathBuf::from("/library/a")),
        Some("a")
    );
    assert!(
        engine
            .path_owners
            .contains_key(&PathBuf::from("/library/a"))
    );
    assert!(engine.image_lookup.contains_key("a-img"));

    let dict = engine.entity_dict(ALBUM, "a").expect("dict exists");
    let parsed: Value = serde_json::from_str(dict.get()).expect("dict parses");
    assert_eq!(parsed["id"], json!("a"));
}

/// A view is the intersection of library, filter and search, then ordered.
#[test]
fn request_view_filters_sorts_and_reverses() {
    let engine = engine_with_two_entities();

    assert_eq!(
        engine.request_view(view_params(ALBUM, "all", "alpha")),
        vec!["b".to_string(), "a".to_string()]
    );
    assert_eq!(
        engine.request_view(ViewParams {
            order: SortOrder::Reverse,
            ..view_params(ALBUM, "all", "alpha")
        }),
        vec!["a".to_string(), "b".to_string()]
    );
    assert_eq!(
        engine.request_view(ViewParams {
            filter: Some(("search", "a")),
            ..view_params(ALBUM, "all", "alpha")
        }),
        vec!["a".to_string()]
    );
    assert_eq!(
        engine.request_view(ViewParams {
            filter: Some(("genre", "Jazz")),
            ..view_params(ALBUM, "all", "alpha")
        }),
        vec!["b".to_string()]
    );
}

/// Search matches any indexed text, not only the id.
#[test]
fn search_uses_indexed_texts() {
    let mut engine = engine_with_two_entities();
    if let Some(uid) = engine
        .id_to_uid
        .get(&(ALBUM.to_string(), "a".to_string()))
        .copied()
        && let Some(record) = engine.entities.get_mut(&uid)
    {
        record.search_texts = vec!["beta artist".to_string()];
    }

    assert_eq!(
        engine.request_view(ViewParams {
            filter: Some(("search", "artist")),
            ..view_params(ALBUM, "all", "alpha")
        }),
        vec!["a".to_string()]
    );
}

/// Shelves keep their native order unless a named order is applied.
#[test]
fn request_shelf_view_honours_named_order() {
    let engine = engine_with_two_entities();

    assert_eq!(
        engine.request_shelf_view(ALBUM, "recent", None, SortOrder::Forward),
        vec!["b".to_string(), "a".to_string()]
    );
    assert_eq!(
        engine.request_shelf_view(ALBUM, "recent", Some("alpha"), SortOrder::Forward),
        vec!["b".to_string(), "a".to_string()]
    );
    assert_eq!(
        engine.request_shelf_view(ALBUM, "recent", None, SortOrder::Reverse),
        vec!["a".to_string(), "b".to_string()]
    );
}

/// Groupers are flat buckets: `{ value, label, count, children: [] }`, sorted
/// by the group key and reversed on demand.
#[test]
fn request_group_is_flat_and_sorted() {
    let engine = engine_with_two_entities();

    let result = engine.request_group(ALBUM, "all", None, "genre");

    assert_eq!(result.len(), 2);
    assert_eq!(result[0].value, "Jazz");
    assert_eq!(result[0].label, "Jazz");
    assert_eq!(result[0].count, 1);
    assert_eq!(result[0].children, Vec::new());

    let mut reversed_manifest = manifest();
    reversed_manifest
        .groupers
        .get_mut("genre")
        .expect("grouper")
        .reverse = true;
    let mut reversed = engine_with_two_entities();
    reversed.manifest = reversed_manifest;
    reversed.build_cache();

    let reversed_result = reversed.request_group(ALBUM, "all", None, "genre");
    assert_eq!(reversed_result[0].value, "Rock");
}

/// Observed group names are unique and in natural string order.
/// This catches a hook input that repeats a group or arrives unsorted.
#[test]
fn observed_groups_are_natural_and_unique() {
    let engine = engine_with_two_entities();

    let observed = engine.observed_groups();

    assert_eq!(
        observed["genre"],
        vec!["Jazz".to_string(), "Rock".to_string()]
    );
}

/// The stored group order drives View buckets and the manifest wire.
/// This catches View output and wire that disagree with the stored order.
#[test]
fn set_grouper_groups_orders_view_buckets_and_wire() {
    let mut engine = engine_with_two_entities();
    let groups = vec!["Rock".to_string(), "Jazz".to_string()];

    assert!(
        engine
            .set_grouper_groups(HashMap::from([("genre".to_string(), groups.clone(),)]))
    );
    let result = engine.request_group(ALBUM, "all", None, "genre");
    let values: Vec<&str> = result.iter().map(|bucket| bucket.value.as_str()).collect();
    assert_eq!(values, vec!["Rock", "Jazz"]);

    let wire = serde_json::to_value(&engine.manifest).expect("manifest json");
    assert_eq!(wire["groupers"]["genre"]["groups"], json!(groups));
    assert!(!engine.set_grouper_groups(HashMap::from([("genre".to_string(), groups,)])));
}

/// Removing by type and path also drops the owner and image lookups.
#[test]
fn removal_clears_lookups() {
    let mut engine = engine_with_two_entities();

    assert_eq!(
        engine.remove_entity_by_type_and_path(ALBUM, &PathBuf::from("/library/a")),
        Some("a".to_string())
    );
    assert!(
        !engine
            .path_owners
            .contains_key(&PathBuf::from("/library/a"))
    );
    assert!(!engine.image_lookup.contains_key("a-img"));

    engine.remove_entity_by_id(ALBUM, "b");
    assert!(engine.entity_record(ALBUM, "b").is_none());
    assert!(
        !engine
            .path_owners
            .contains_key(&PathBuf::from("/library/b"))
    );
}

/// Two media types may compile the same directory; removing one leaves the
/// other indexed.
#[test]
fn removal_by_type_and_path_keeps_the_sibling_media_type() {
    let mut engine = LogicEngine::new(PathBuf::from("/config/init.lua"), manifest());

    engine
        .upsert_entity(
            record(ALBUM, "shared", "/library/shared"),
            Vec::new(),
            eval("all", "owned", "recent", "Rock", "Shared"),
        )
        .expect("album ingests");
    engine
        .upsert_entity(
            record(BOOK, "shared", "/library/shared"),
            Vec::new(),
            EvaluatedEntity {
                libraries: BTreeSet::from(["all".to_string()]),
                ..EvaluatedEntity::default()
            },
        )
        .expect("book ingests");

    assert_eq!(
        engine.remove_entity_by_type_and_path(ALBUM, &PathBuf::from("/library/shared")),
        Some("shared".to_string())
    );
    assert!(engine.entity_record(ALBUM, "shared").is_none());
    assert!(engine.entity_record(BOOK, "shared").is_some());
}

/// One path can be owned by several media types; every owner is kept in
/// (media, id, steps) order and only removal of the last owner drops the path.
#[test]
fn path_owners_keeps_every_owning_media_type() {
    let mut engine = LogicEngine::new(PathBuf::from("/config/init.lua"), manifest());
    let path = PathBuf::from("/library/shared");

    engine
        .upsert_entity(
            record(ALBUM, "shared", "/library/shared"),
            Vec::new(),
            eval("all", "owned", "recent", "Rock", "Shared"),
        )
        .expect("album ingests");
    engine
        .upsert_entity(
            record("vinyl", "shared", "/library/shared"),
            Vec::new(),
            EvaluatedEntity::default(),
        )
        .expect("vinyl ingests");

    let owners: Vec<String> = engine.path_owners[&path]
        .iter()
        .map(|item| item.media.clone())
        .collect();
    assert_eq!(owners, vec!["album".to_string(), "vinyl".to_string()]);

    engine.remove_entity_by_type_and_path(ALBUM, &path);
    let owners: Vec<String> = engine.path_owners[&path]
        .iter()
        .map(|item| item.media.clone())
        .collect();
    assert_eq!(owners, vec!["vinyl".to_string()]);

    engine.remove_entity_by_type_and_path("vinyl", &path);
    assert!(!engine.path_owners.contains_key(&path));
}

/// Re-ingesting one entity replaces its own owner in place instead of adding
/// a duplicate beside another media type's owner.
#[test]
fn path_owners_replaces_one_owner_without_duplicates() {
    let mut engine = engine_with_two_entities();
    let path = PathBuf::from("/library/a");

    engine
        .upsert_entity(
            record(ALBUM, "a", "/library/a"),
            Vec::new(),
            eval("all", "owned", "recent", "Rock", "Beta"),
        )
        .expect("re-ingest");

    assert_eq!(engine.path_owners[&path].len(), 1);
}

/// A duplicate node path in one media type fails with both Targets named, and
/// the rejected entity never enters the index.
#[test]
fn upsert_rejects_a_duplicate_node_path_in_one_media_type() {
    let mut engine = LogicEngine::new(PathBuf::from("/config/init.lua"), manifest());
    let shared = PathBuf::from("/library/shared.flac");
    let steps = vec![
        Step::Key("nodes".to_string()),
        Step::Key("track".to_string()),
        Step::Index(1),
    ];

    let mut first = record(ALBUM, "a", "/library/a");
    first.locations = vec![LocationOwner {
        path: shared.clone(),
        steps: steps.clone(),
        is_file: true,
    }];
    engine
        .upsert_entity(first, Vec::new(), EvaluatedEntity::default())
        .expect("first entity");

    let mut second = record(ALBUM, "b", "/library/b");
    second.locations = vec![LocationOwner {
        path: shared.clone(),
        steps,
        is_file: true,
    }];
    let error = engine
        .upsert_entity(second, Vec::new(), EvaluatedEntity::default())
        .expect_err("duplicate path must fail");
    assert!(error.downcast_ref::<crate::PathConflict>().is_some());
    let error = error.to_string();

    assert!(error.contains("album"), "{error}");
    assert!(error.contains("/library/shared.flac"), "{error}");
    assert!(error.contains("'a'"), "{error}");
    assert!(error.contains("'b'"), "{error}");
    assert!(engine.entity_record(ALBUM, "a").is_some());
    assert!(engine.entity_record(ALBUM, "b").is_none());
}

/// A node path that equals an entity root in the same media type is refused,
/// so the one-owner rule covers roots and nodes together.
#[test]
fn upsert_rejects_a_node_path_equal_to_an_entity_root() {
    let mut engine = LogicEngine::new(PathBuf::from("/config/init.lua"), manifest());
    engine
        .upsert_entity(
            record(ALBUM, "a", "/library/a"),
            Vec::new(),
            EvaluatedEntity::default(),
        )
        .expect("root entity");

    let mut second = record(ALBUM, "b", "/library/b");
    second.locations = vec![LocationOwner {
        path: PathBuf::from("/library/a"),
        steps: Vec::new(),
        is_file: false,
    }];
    assert!(
        engine
            .upsert_entity(second, Vec::new(), EvaluatedEntity::default())
            .is_err()
    );
}

/// An owner Target with no steps omits the `steps` key on the wire, while a
/// Node owner keeps its steps list.
#[test]
fn owner_target_omits_empty_steps() {
    let root = crate::OwnerTarget {
        media: ALBUM.to_string(),
        id: "a".to_string(),
        steps: Vec::new(),
    };
    let root_json = serde_json::to_value(&root).expect("serialize");
    assert!(root_json.get("steps").is_none(), "{root_json}");

    let node = crate::OwnerTarget {
        media: ALBUM.to_string(),
        id: "a".to_string(),
        steps: vec![Step::Key("nodes".to_string()), Step::Index(1)],
    };
    let node_json = serde_json::to_value(&node).expect("serialize");
    assert_eq!(node_json["steps"], json!(["nodes", 1]));
}

/// The path lookup has no entry for an unknown path, so a caller gets an empty
/// owner list instead of a fake owner.
#[test]
fn path_owners_has_no_entry_for_an_unknown_path() {
    let engine = engine_with_two_entities();

    assert!(
        !engine
            .path_owners
            .contains_key(&PathBuf::from("/library/missing.flac"))
    );
}

/// Every owner of one image address shares a single spec and source list, and
/// a cold-cache read can fall back to any owner that still has the file.
#[test]
fn image_lookup_shares_one_address_between_owners() {
    let mut engine = LogicEngine::new(PathBuf::from("/config/init.lua"), manifest());
    let address = "shared-img";

    engine
        .upsert_entity(
            record_with_image(ALBUM, "a", "/library/a", address),
            vec![image(address, "/library/a/cover.jpg")],
            eval("all", "owned", "recent", "Rock", "Beta"),
        )
        .expect("first owner ingests");
    engine
        .upsert_entity(
            record_with_image(BOOK, "a", "/library/a", address),
            vec![image(address, "/library/a/other.jpg")],
            EvaluatedEntity::default(),
        )
        .expect("second owner ingests");

    let sources: Vec<EntityKey> = engine.image_lookup[address]
        .sources
        .iter()
        .map(|(key, _)| key.clone())
        .collect();
    assert_eq!(
        sources,
        vec![
            EntityKey {
                media_type: ALBUM.to_string(),
                dir: PathBuf::from("/library/a"),
            },
            EntityKey {
                media_type: BOOK.to_string(),
                dir: PathBuf::from("/library/a"),
            },
        ]
    );

    engine.remove_entity_by_type_and_path(BOOK, &PathBuf::from("/library/a"));
    let surviving: &CachedImageLookup = &engine.image_lookup[address];
    assert_eq!(surviving.sources.len(), 1, "one owner remains");
    assert_eq!(surviving.spec, spec());

    engine.remove_entity_by_type_and_path(ALBUM, &PathBuf::from("/library/a"));
    assert!(!engine.image_lookup.contains_key(address));
}

/// Re-ingesting an owner updates its source path without adding a second
/// entry for the same entity key.
#[test]
fn image_lookup_replaces_one_owner_path_in_place() {
    let mut engine = LogicEngine::new(PathBuf::from("/config/init.lua"), manifest());
    let address = "a-img";

    engine
        .upsert_entity(
            record_with_image(ALBUM, "a", "/library/a", address),
            vec![image(address, "/library/a/cover.jpg")],
            eval("all", "owned", "recent", "Rock", "Beta"),
        )
        .expect("first ingest");
    engine
        .upsert_entity(
            record_with_image(ALBUM, "a", "/library/a", address),
            vec![image(address, "/library/a/scan.jpg")],
            eval("all", "owned", "recent", "Rock", "Beta"),
        )
        .expect("second ingest");

    let sources = &engine.image_lookup[address].sources;
    assert_eq!(sources.len(), 1);
    assert_eq!(sources[0].1, PathBuf::from("/library/a/scan.jpg"));
}

/// Two media types may share an id, path lookup and removal stay isolated, and
/// one type's logic never sees the other's entities.
#[test]
fn media_types_are_partitioned() {
    let mut engine = LogicEngine::new(PathBuf::from("/config/init.lua"), manifest());

    engine
        .upsert_entity(
            record(ALBUM, "Dune", "/library/Dune"),
            Vec::new(),
            eval("all", "owned", "recent", "Rock", "Dune"),
        )
        .expect("album ingests");
    engine
        .upsert_entity(
            record(BOOK, "Dune", "/books/Dune"),
            Vec::new(),
            EvaluatedEntity {
                libraries: BTreeSet::from(["all".to_string()]),
                ..EvaluatedEntity::default()
            },
        )
        .expect("book ingests");
    engine.build_cache();

    assert_eq!(
        engine.entity_record(ALBUM, "Dune").expect("album").path,
        PathBuf::from("/library/Dune")
    );
    assert_eq!(
        engine.entity_record(BOOK, "Dune").expect("book").path,
        PathBuf::from("/books/Dune")
    );

    assert_eq!(
        engine.entity_id_by_path(BOOK, &PathBuf::from("/books/Dune")),
        Some("Dune")
    );
    assert_eq!(
        engine.request_view(view_params(BOOK, "all", "alpha")),
        Vec::<String>::new()
    );

    engine.remove_entity_by_id(BOOK, "Dune");
    assert!(engine.entity_record(BOOK, "Dune").is_none());
    assert!(engine.entity_record(ALBUM, "Dune").is_some());
}

/// Library caches only accept entities of the library's own media type.
#[test]
fn libraries_do_not_leak_across_types() {
    let mut engine = LogicEngine::new(PathBuf::from("/config/init.lua"), manifest());

    engine
        .upsert_entity(
            record(BOOK, "b1", "/books/b1"),
            Vec::new(),
            EvaluatedEntity {
                libraries: BTreeSet::from(["all".to_string()]),
                filters: BTreeSet::from(["owned".to_string()]),
                ..EvaluatedEntity::default()
            },
        )
        .expect("book ingests");
    engine.build_cache();

    assert!(
        engine
            .request_view(view_params(BOOK, "all", "alpha"))
            .is_empty(),
        "an album library must not match a book"
    );
    assert_eq!(
        engine.request_view(view_params(BOOK, "library", "alpha")),
        vec!["b1".to_string()],
        "the fallback library only contains the requested type"
    );
}

/// `find_ids` is scoped by media type as well.
#[test]
fn find_ids_is_scoped() {
    let mut engine = engine_with_two_entities();
    engine
        .upsert_entity(
            record(BOOK, "a", "/books/a"),
            Vec::new(),
            EvaluatedEntity::default(),
        )
        .expect("book ingests");

    assert_eq!(engine.find_ids(ALBUM, "a"), vec!["a".to_string()]);
    assert_eq!(engine.find_ids(BOOK, "a"), vec!["a".to_string()]);
    assert_eq!(
        engine.media_types(),
        vec![(ALBUM.to_string(), 2), (BOOK.to_string(), 1)]
    );
}

/// The Lua DSL accepts `media = "album"` and `media = { "album", "book" }`;
/// both land in one list so every consumer reads the same shape.
#[test]
fn media_accepts_one_string_or_a_list() {
    let manifest: LogicManifest = serde_json::from_value(json!({
        "filters": {
            "one": { "media": "album", "label": "One" },
            "two": { "media": ["album", "book"], "label": "Two" }
        }
    }))
    .expect("manifest parses");

    assert_eq!(manifest.filters["one"].media, vec!["album"]);
    assert_eq!(manifest.filters["two"].media, vec!["album", "book"]);
}

/// A unit declared for two media types indexes under both, and each type sees
/// only its own entities.
#[test]
fn multi_media_units_index_under_every_declared_type() {
    let mut engine =
        LogicEngine::new(PathBuf::from("/config/init.lua"), multi_media_manifest());

    engine
        .upsert_entity(
            record(ALBUM, "a", "/library/a"),
            Vec::new(),
            eval("shared", "owned", "recent", "Rock", "Beta"),
        )
        .expect("album ingests");
    engine
        .upsert_entity(
            record(BOOK, "b", "/books/b"),
            Vec::new(),
            eval("shared", "owned", "recent", "Jazz", "Alpha"),
        )
        .expect("book ingests");
    engine.build_cache();

    assert_eq!(
        engine.request_view(ViewParams {
            library_filter: Some("owned"),
            ..view_params(ALBUM, "shared", "alpha")
        }),
        vec!["a".to_string()]
    );
    assert_eq!(
        engine.request_view(ViewParams {
            library_filter: Some("owned"),
            ..view_params(BOOK, "shared", "alpha")
        }),
        vec!["b".to_string()]
    );
    assert_eq!(
        engine.request_shelf_view(ALBUM, "recent", None, SortOrder::Forward),
        vec!["a".to_string()]
    );
    assert_eq!(
        engine.request_shelf_view(BOOK, "recent", None, SortOrder::Forward),
        vec!["b".to_string()]
    );
}

/// A unit declared for one media type never indexes another type's entities,
/// even when that type's evaluated logic claims the unit.
#[test]
fn single_media_units_stay_out_of_other_type_caches() {
    let mut manifest = multi_media_manifest();
    manifest.filters["owned"].media = vec![ALBUM.to_string()];
    manifest.shelves["recent"].media = vec![ALBUM.to_string()];

    let mut engine = LogicEngine::new(PathBuf::from("/config/init.lua"), manifest);
    engine
        .upsert_entity(
            record(BOOK, "b", "/books/b"),
            Vec::new(),
            eval("shared", "owned", "recent", "Jazz", "Alpha"),
        )
        .expect("book ingests");
    engine.build_cache();

    let book_uid = engine.id_to_uid[&(BOOK.to_string(), "b".to_string())];
    assert!(
        !engine
            .filters_cache
            .get("owned")
            .is_some_and(|bitmap| bitmap.contains(book_uid)),
        "an album-only filter must not index a book"
    );
    assert!(
        !engine
            .shelves_cache
            .get("recent")
            .is_some_and(|uids| uids.contains(&book_uid)),
        "an album-only shelf must not index a book"
    );
}

/// Removing the last entity keeps its media type in the type list with a zero
/// count.
/// This catches `/api/media` losing a type key when the last entity is removed.
#[test]
fn media_types_keeps_a_type_after_its_last_entity_is_removed() {
    let mut engine = engine_with_two_entities();

    engine.remove_entity_by_type_and_path(ALBUM, &PathBuf::from("/library/a"));
    engine.remove_entity_by_type_and_path(ALBUM, &PathBuf::from("/library/b"));
    engine.build_cache();

    assert_eq!(engine.media_types(), vec![(ALBUM.to_string(), 0)]);
}

/// An entity with no stored evaluation joins the keyless tail of an Order view.
/// This checks that the Order sequence contains the full universe.
#[test]
fn an_entity_without_an_evaluation_joins_the_keyless_tail() {
    let mut manifest = manifest();
    manifest.libraries.clear();
    let mut engine =
        LogicEngine::new(PathBuf::from("/config/init.lua"), manifest.clone());

    for id in ["a", "b"] {
        engine
            .upsert_entity(
                record(ALBUM, id, &format!("/library/{id}")),
                Vec::new(),
                eval("all", "owned", "recent", "Rock", "Beta"),
            )
            .expect("entity ingests");
    }
    engine.build_cache();

    let mut results = HashMap::new();
    for input in engine.evaluation_inputs() {
        let lock: Value = serde_json::from_str(&input.raw_json).expect("stored json");
        if lock[ALBUM]["id"] == json!("a") {
            results.insert(input.uid, eval("all", "owned", "recent", "Rock", "Beta"));
        }
    }
    engine.apply_evaluations(&PathBuf::from("/config/init.lua"), manifest, results);

    assert_eq!(
        engine.request_view(view_params(ALBUM, "library", "alpha")),
        vec!["a".to_string(), "b".to_string()]
    );
}

/// A Filter bitmap over one media type has no bits for another media type.
/// This catches a cache that indexes a unit across every media type.
#[test]
fn filter_bitmap_stays_in_its_media_type() {
    let mut engine = LogicEngine::new(PathBuf::from("/config/init.lua"), manifest());
    engine
        .upsert_entity(
            record(ALBUM, "a", "/library/a"),
            Vec::new(),
            EvaluatedEntity {
                filters: BTreeSet::from(["owned".to_string()]),
                ..EvaluatedEntity::default()
            },
        )
        .expect("album ingests");
    engine
        .upsert_entity(
            record(BOOK, "b", "/books/b"),
            Vec::new(),
            EvaluatedEntity {
                filters: BTreeSet::from(["owned".to_string()]),
                ..EvaluatedEntity::default()
            },
        )
        .expect("book ingests");
    engine.build_cache();

    let album_uid = engine.id_to_uid[&(ALBUM.to_string(), "a".to_string())];
    let book_uid = engine.id_to_uid[&(BOOK.to_string(), "b".to_string())];
    let bitmap = &engine.filters_cache["owned"];

    assert!(bitmap.contains(album_uid));
    assert!(!bitmap.contains(book_uid));
    assert!(engine.media_bitmaps[ALBUM].contains(album_uid));
    assert!(!engine.media_bitmaps[ALBUM].contains(book_uid));
    assert!(engine.media_bitmaps[BOOK].contains(book_uid));
}

/// An Order over two media types orders both types in one sequence.
/// This catches an order cache that splits the sequence by media type.
#[test]
fn an_order_over_two_media_types_orders_them_together() {
    let mut engine =
        LogicEngine::new(PathBuf::from("/config/init.lua"), multi_media_manifest());
    engine
        .upsert_entity(
            record(ALBUM, "a", "/library/a"),
            Vec::new(),
            eval("shared", "owned", "recent", "Rock", "Beta"),
        )
        .expect("album ingests");
    engine
        .upsert_entity(
            record(BOOK, "b", "/books/b"),
            Vec::new(),
            eval("shared", "owned", "recent", "Jazz", "Alpha"),
        )
        .expect("book ingests");
    engine.build_cache();

    let album_uid = engine.id_to_uid[&(ALBUM.to_string(), "a".to_string())];
    let book_uid = engine.id_to_uid[&(BOOK.to_string(), "b".to_string())];

    assert_eq!(engine.orders_cache["alpha"], vec![book_uid, album_uid]);
    assert!(engine.order_sets_cache["alpha"].contains(book_uid));
    assert!(engine.order_sets_cache["alpha"].contains(album_uid));
}

/// A target that covers every media type of its owner passes validation.
#[test]
fn validate_targets_accepts_a_covering_target() {
    let manifest: LogicManifest = serde_json::from_value(json!({
        "filters": { "owned": { "media": ["album", "book"], "label": "Owned" } },
        "libraries": {
            "all": { "media": "album", "label": "All", "filters": ["owned"] }
        }
    }))
    .expect("manifest parses");

    assert!(manifest.validate_targets().is_ok());
}

/// A target name that does not exist is a config bug, not a silent drop from
/// the web app's allowed list.
#[test]
fn validate_targets_rejects_an_unknown_target() {
    let manifest: LogicManifest = serde_json::from_value(json!({
        "libraries": {
            "all": { "media": "album", "label": "All", "filters": ["nope"] }
        }
    }))
    .expect("manifest parses");

    let error = manifest
        .validate_targets()
        .expect_err("unknown target must fail")
        .to_string();
    assert!(error.contains("unknown filter 'nope'"), "{error}");
}

/// A target whose media types do not cover the owner's types is rejected, for
/// both a library and a cabinet.
#[test]
fn validate_targets_rejects_a_cross_media_target() {
    let library: LogicManifest = serde_json::from_value(json!({
        "filters": { "owned": { "media": "album", "label": "Owned" } },
        "libraries": {
            "all": {
                "media": ["album", "book"],
                "label": "All",
                "filters": ["owned"]
            }
        }
    }))
    .expect("manifest parses");
    let error = library
        .validate_targets()
        .expect_err("cross-media target must fail")
        .to_string();
    assert!(error.contains("does not declare media: book"), "{error}");

    let cabinet: LogicManifest = serde_json::from_value(json!({
        "shelves": { "recent": { "media": "album", "label": "Recent" } },
        "cabinets": {
            "shelf": {
                "media": "book",
                "label": "Shelf",
                "shelves": ["recent"]
            }
        }
    }))
    .expect("manifest parses");
    let error = cabinet
        .validate_targets()
        .expect_err("cross-media cabinet shelf must fail")
        .to_string();
    assert!(error.contains("does not declare media: book"), "{error}");
}

/// Sort keys order by kind, numbers compare across integer and float, strings
/// compare naturally, tuples lexicographically with shorter prefixes first, and
/// `Null` always lands last.
#[test]
fn sort_keys_order_by_kind_and_value() {
    assert!(SortKey::Number(2) < SortKey::Number(10));
    assert!(SortKey::Number(1) < SortKey::Float(1.5));
    assert!(SortKey::Float(1.5) < SortKey::Number(2));
    assert!(SortKey::Bool(false) < SortKey::Bool(true));
    assert!(
        SortKey::String("track 2".to_string()) < SortKey::String("track 10".to_string())
    );
    assert!(SortKey::Number(1) < SortKey::String("a".to_string()));
    assert!(
        SortKey::String("a".to_string())
            < SortKey::Tuple(vec![SortKey::String("a".to_string())])
    );
    assert!(
        SortKey::Tuple(vec![SortKey::Number(1)])
            < SortKey::Tuple(vec![SortKey::Number(1), SortKey::Number(1)])
    );
    assert!(
        SortKey::Tuple(vec![SortKey::Number(1), SortKey::Number(2)])
            < SortKey::Tuple(vec![SortKey::Number(2)])
    );

    for present in [
        SortKey::Bool(false),
        SortKey::Number(0),
        SortKey::String(String::new()),
        SortKey::Tuple(Vec::new()),
        SortKey::Tuple(vec![SortKey::Null, SortKey::Number(1)]),
    ] {
        assert!(present < SortKey::Null, "{present:?} must sort before null");
    }
}

/// A Lua `0/0` arrives as NaN and still gets a place in the order instead of
/// comparing equal to every other number.
#[test]
fn a_nan_sort_key_still_has_an_order() {
    let nan = SortKey::Float(f64::NAN);

    assert!(SortKey::Float(1.0) < nan);
    assert!(nan > SortKey::Float(1.0));
    assert_eq!(nan.cmp(&nan), Ordering::Equal);
}

/// Normalization keeps declaration order, fills the grouper defaults and keeps
/// only the known target names in the web app's allowed lists.
#[test]
fn normalize_keeps_declaration_order_and_allowed_targets() {
    let mut manifest: LogicManifest = serde_json::from_value(json!({
        "filters": { "b": { "label": "B" }, "a": { "label": "A" } },
        "groupers": { "g": { "label": "G" } },
        "orders": { "z": { "label": "Z" }, "y": { "label": "Y" } },
        "libraries": {
            "lib": {
                "label": "Lib",
                "filters": ["a", "missing"],
                "groupers": ["g"],
                "orders": ["y"]
            }
        }
    }))
    .expect("manifest parses");
    manifest.normalize();

    assert_eq!(manifest.filters_order, vec!["b", "a"]);
    assert_eq!(manifest.orders_order, vec!["z", "y"]);

    let grouper = &manifest.groupers["g"];
    assert_eq!(grouper.index, Some(false));
    assert_eq!(grouper.count, Some(true));

    let library = &manifest.libraries["lib"];
    assert_eq!(library.allowed_filters, vec!["a"]);
    assert_eq!(library.allowed_groupers, vec!["g"]);
    assert_eq!(library.allowed_orders, vec!["y"]);
}

/// A declared unit resolves to one media type only when it names exactly one.
#[test]
fn manifest_resolves_a_single_media_unit() {
    let manifest: LogicManifest = serde_json::from_value(json!({
        "libraries": {
            "one": { "media": "album", "label": "One" },
            "many": { "media": ["album", "book"], "label": "Many" }
        },
        "shelves": {
            "one": { "media": "album", "label": "One" },
            "many": { "media": ["album", "book"], "label": "Many" }
        }
    }))
    .expect("manifest parses");

    assert_eq!(manifest.library_media("one"), Some("album"));
    assert_eq!(manifest.library_media("many"), None);
    assert_eq!(manifest.library_media("missing"), None);
    assert_eq!(manifest.shelf_media("one"), Some("album"));
    assert_eq!(manifest.shelf_media("many"), None);
    assert_eq!(manifest.shelf_media("missing"), None);
}

fn parse_set(value: Value) -> SetExpr {
    serde_json::from_value(value).expect("set expression parses")
}

fn parse_sequence(value: Value) -> Sequence {
    serde_json::from_value(value).expect("sequence parses")
}

fn identities(items: &[(&str, &str)]) -> Vec<(String, String)> {
    items
        .iter()
        .map(|(media, id)| ((*media).to_string(), (*id).to_string()))
        .collect()
}

fn set_identities(engine: &LogicEngine, expr: &SetExpr) -> Vec<(String, String)> {
    let mut values: Vec<(String, String)> = engine
        .evaluate_set(expr)
        .expect("set evaluates")
        .iter()
        .map(|uid| {
            let record = &engine.entities[&uid];
            (record.media_type.clone(), record.id.clone())
        })
        .collect();
    values.sort();
    values
}

fn sequence_identities(
    engine: &LogicEngine,
    sequence: &Sequence,
) -> Vec<(String, String)> {
    engine
        .sequence(sequence)
        .expect("sequence walks")
        .into_iter()
        .map(|uid| {
            let record = &engine.entities[&uid];
            (record.media_type.clone(), record.id.clone())
        })
        .collect()
}

/// Every set leaf selects the right entities.
/// This catches a leaf that reads the wrong cache or ignores its name.
#[test]
fn set_leaves_select_the_right_entities() {
    let engine = engine_with_two_entities();

    assert_eq!(
        set_identities(&engine, &parse_set(json!({ "media": "album" }))),
        identities(&[(ALBUM, "a"), (ALBUM, "b")])
    );
    assert_eq!(
        set_identities(&engine, &parse_set(json!({ "media": "album", "id": "a" }))),
        identities(&[(ALBUM, "a")])
    );
    assert_eq!(
        set_identities(&engine, &parse_set(json!({ "filter": "owned" }))),
        identities(&[(ALBUM, "a"), (ALBUM, "b")])
    );
    assert_eq!(
        set_identities(&engine, &parse_set(json!({ "grouper": "genre" }))),
        identities(&[(ALBUM, "a"), (ALBUM, "b")])
    );
    assert_eq!(
        set_identities(
            &engine,
            &parse_set(json!({ "grouper": "genre", "group": "Jazz" }))
        ),
        identities(&[(ALBUM, "b")])
    );
    assert_eq!(
        set_identities(&engine, &parse_set(json!({ "order": "alpha" }))),
        identities(&[(ALBUM, "a"), (ALBUM, "b")])
    );
}

/// Empty `and`, empty `or`, and `not` follow the one universe `U`.
/// This catches a complement that ignores media types or empty combinators.
#[test]
fn set_combinators_use_the_universe() {
    let mut engine = LogicEngine::new(PathBuf::from("/config/init.lua"), manifest());
    engine.set_declared_media(&[ALBUM.to_string(), BOOK.to_string()]);
    engine
        .upsert_entity(
            record(ALBUM, "a", "/library/a"),
            Vec::new(),
            EvaluatedEntity {
                filters: BTreeSet::from(["owned".to_string()]),
                ..EvaluatedEntity::default()
            },
        )
        .expect("album ingests");
    engine
        .upsert_entity(
            record(BOOK, "b", "/books/b"),
            Vec::new(),
            EvaluatedEntity::default(),
        )
        .expect("book ingests");
    engine.build_cache();

    assert_eq!(
        set_identities(&engine, &parse_set(json!({ "and": [] }))),
        identities(&[(ALBUM, "a"), (BOOK, "b")])
    );
    assert_eq!(
        set_identities(&engine, &parse_set(json!({ "or": [] }))),
        Vec::<(String, String)>::new()
    );
    assert_eq!(
        set_identities(&engine, &parse_set(json!({ "not": { "filter": "owned" } }))),
        identities(&[(BOOK, "b")])
    );
    assert_eq!(
        set_identities(&engine, &parse_set(json!({ "not": true }))),
        Vec::<(String, String)>::new()
    );
}

/// Unknown set names fail validation, while a known media type with a missing
/// id selects nothing.
/// This catches a validator that guesses a default or rejects an absent id.
#[test]
fn set_names_validate_and_absent_ids_select_nothing() {
    let mut engine = engine_with_two_entities();
    engine.set_declared_media(&[ALBUM.to_string(), "film".to_string()]);

    for (value, expected) in [
        (json!({ "filter": "missing" }), "unknown filter 'missing'"),
        (json!({ "grouper": "missing" }), "unknown grouper 'missing'"),
        (
            json!({ "grouper": "genre", "group": "Missing" }),
            "unknown grouper group 'Missing'",
        ),
        (json!({ "order": "missing" }), "unknown order 'missing'"),
        (
            json!({ "media": "missing" }),
            "unknown media type 'missing'",
        ),
    ] {
        let expr = parse_set(value);
        let err = engine
            .evaluate_set(&expr)
            .expect_err("an unknown name must fail");
        assert!(
            format!("{err:#}").contains(expected),
            "expected '{expected}' in {err:#}"
        );
    }

    assert_eq!(
        set_identities(
            &engine,
            &parse_set(json!({ "media": "album", "id": "missing" }))
        ),
        Vec::<(String, String)>::new()
    );
    assert_eq!(
        set_identities(&engine, &parse_set(json!({ "media": "film" }))),
        Vec::<(String, String)>::new()
    );
}

/// The Order set form holds keyed entities only and its sequence holds the
/// full universe with a keyless tail.
/// This catches a set form that includes keyless entities or a sequence that
/// drops them.
#[test]
fn order_set_and_sequence_forms_match_the_spec() {
    let entries = vec![
        OrderCase::new(ALBUM, "b", Some(SortKey::String("A".to_string()))),
        OrderCase::new(ALBUM, "a", None),
        OrderCase::new(BOOK, "c", None),
    ];
    let engine = engine_with_order_keys(multi_media_manifest(), &entries);

    assert_eq!(
        set_identities(&engine, &parse_set(json!({ "order": "alpha" }))),
        identities(&[(ALBUM, "b")])
    );
    assert_eq!(
        sequence_identities(&engine, &parse_sequence(json!({ "order": "alpha" }))),
        identities(&[(ALBUM, "b"), (ALBUM, "a"), (BOOK, "c")])
    );
    assert_eq!(
        sequence_identities(
            &engine,
            &parse_sequence(json!({ "order": "alpha", "reverse": true }))
        ),
        identities(&[(BOOK, "c"), (ALBUM, "a"), (ALBUM, "b")])
    );
}

/// An omitted sequence uses the builtin identity sequence, and `reverse`
/// reverses the full sequence.
/// This catches a default that uses uid order or drops the reverse flag.
#[test]
fn sequence_defaults_to_identity_and_reverses_the_full_universe() {
    let entries = vec![
        OrderCase::new(ALBUM, "b", None),
        OrderCase::new(ALBUM, "a", None),
        OrderCase::new(BOOK, "c", None),
    ];
    let engine = engine_with_order_keys(multi_media_manifest(), &entries);

    let identity = identities(&[(ALBUM, "a"), (ALBUM, "b"), (BOOK, "c")]);
    assert_eq!(sequence_identities(&engine, &Sequence::default()), identity);
    assert_eq!(
        sequence_identities(&engine, &parse_sequence(json!({ "reverse": false }))),
        identity
    );
    assert_eq!(
        sequence_identities(&engine, &parse_sequence(json!({ "reverse": true }))),
        identities(&[(BOOK, "c"), (ALBUM, "b"), (ALBUM, "a")])
    );
}

/// Bad set and sequence shapes name the field and its path.
/// This catches a parser that drops unknown keys or reports a vague shape
/// error.
#[test]
fn set_and_sequence_shape_errors_name_the_field_and_path() {
    for (value, expected) in [
        (json!({}), "must carry one form"),
        (json!({ "unknown": "x" }), "unknown field 'unknown'"),
        (
            json!({ "filter": ["owned"] }),
            "set expression at 'filter': expected a string, got array",
        ),
        (
            json!({ "and": [{ "order": 3 }] }),
            "set expression at 'and[0].order': expected a string, got number",
        ),
        (
            json!({ "media": "album", "filter": "owned" }),
            "field 'filter' is not allowed with 'media'",
        ),
        (
            json!({ "and": [{ "filter": "missing" }] }),
            "set expression at 'and[0]': unknown filter 'missing'",
        ),
    ] {
        if let Ok(expr) = serde_json::from_value::<SetExpr>(value.clone()) {
            let err = engine_with_two_entities()
                .evaluate_set(&expr)
                .expect_err("bad expression must fail");
            assert!(
                format!("{err:#}").contains(expected),
                "expected '{expected}' in {err:#}"
            );
        } else {
            let err = serde_json::from_value::<SetExpr>(value.clone())
                .expect_err("bad expression must fail to parse");
            assert!(
                err.to_string().contains(expected),
                "expected '{expected}' in {err}"
            );
        }
    }

    for (value, expected) in [
        (json!({}), "must carry 'order' or 'reverse'"),
        (
            json!({ "reverse": "yes" }),
            "sequence at 'reverse': expected a boolean, got string",
        ),
        (json!({ "other": true }), "unknown field 'other'"),
    ] {
        let err = serde_json::from_value::<Sequence>(value.clone())
            .expect_err("bad sequence must fail to parse");
        assert!(
            err.to_string().contains(expected),
            "expected '{expected}' in {err}"
        );
    }

    let missing_order = parse_sequence(json!({ "order": "missing" }));
    let err = engine_with_two_entities()
        .sequence(&missing_order)
        .expect_err("an unknown order must fail");
    assert!(format!("{err:#}").contains("unknown order 'missing'"));
}

/// A manifest whose logic units are shared by two media types.
fn multi_media_manifest() -> LogicManifest {
    let mut manifest: LogicManifest = serde_json::from_value(json!({
        "filters": { "owned": { "media": ["album", "book"], "label": "Owned" } },
        "groupers": { "genre": { "media": ["album", "book"], "label": "Genre" } },
        "orders": { "alpha": { "media": ["album", "book"], "label": "A-Z" } },
        "libraries": { "shared": { "media": ["album", "book"], "label": "Shared" } },
        "shelves": { "recent": { "media": ["album", "book"], "label": "Recent" } },
        "cabinets": {}
    }))
    .expect("multi-media manifest parses");
    manifest.normalize();
    manifest
}

fn parse_view(value: Value) -> ViewRequest {
    serde_json::from_value(value).expect("view request parses")
}

fn row_identities(response: &crate::ViewResponse) -> Vec<(String, String)> {
    response
        .targets
        .iter()
        .map(|row| (row.media.clone(), row.id.clone()))
        .collect()
}

/// One entity whose stored Lock carries the given entity object.
fn record_from_lock(
    media_type: &str,
    id: &str,
    path: &str,
    entity: &Value,
) -> EntityRecord {
    let lock = json!({ media_type: entity });
    let dict = json!({ "id": id, "tags": {}, "objects": {}, "images": {} });

    EntityRecord {
        media_type: media_type.to_string(),
        id: id.to_string(),
        path: PathBuf::from(path),
        raw_json: Arc::from(lock.to_string()),
        dict_raw: RawValue::from_string(dict.to_string()).expect("raw value"),
        search_texts: vec![id.to_lowercase()],
        locations: vec![LocationOwner {
            path: PathBuf::from(path),
            steps: Vec::new(),
            is_file: false,
        }],
        image_namespaces: Vec::new(),
    }
}

/// An engine with one album and one book, each carrying a Lock with tags,
/// images, objects, and nodes for branch projection.
fn engine_with_trees() -> LogicEngine {
    let mut manifest: LogicManifest = serde_json::from_value(json!({
        "filters": { "owned": { "media": ["album", "book"] } },
        "groupers": {
            "genre": { "media": ["album", "book"], "groups": ["Jazz", "Rock"] },
            "mood": { "media": ["album", "book"], "groups": ["Calm", "Loud"] }
        },
        "orders": { "alpha": { "media": ["album", "book"] } }
    }))
    .expect("manifest parses");
    manifest.normalize();

    let mut engine = LogicEngine::new(PathBuf::from("/config/init.lua"), manifest);
    engine.set_declared_media(&[ALBUM.to_string(), BOOK.to_string()]);

    let album = json!({
        "id": "a",
        "location": { "kind": "dir", "path": "/library/a" },
        "tags": { "album": "Alpha", "albumartist": "Artist", "genre": "Rock" },
        "objects": { "list": [] },
        "images": { "main": [ { "address": "one" }, { "address": "two" } ] },
        "nodes": { "track": [ { "tags": { "title": "One" } }, { "tags": { "title": "Two" } } ] }
    });
    let book = json!({
        "id": "b",
        "location": { "kind": "dir", "path": "/library/b" },
        "tags": { "title": "Book" }
    });

    engine
        .upsert_entity(
            record_from_lock(ALBUM, "a", "/library/a", &album),
            Vec::new(),
            EvaluatedEntity {
                filters: BTreeSet::from(["owned".to_string()]),
                groupers: HashMap::from([
                    (
                        "genre".to_string(),
                        vec!["Rock".to_string(), "Jazz".to_string()],
                    ),
                    ("mood".to_string(), vec!["Loud".to_string()]),
                ]),
                ..EvaluatedEntity::default()
            },
        )
        .expect("album ingests");
    engine
        .upsert_entity(
            record_from_lock(BOOK, "b", "/library/b", &book),
            Vec::new(),
            EvaluatedEntity {
                filters: BTreeSet::from(["owned".to_string()]),
                groupers: HashMap::from([
                    ("genre".to_string(), vec!["Jazz".to_string()]),
                    ("mood".to_string(), vec!["Calm".to_string()]),
                ]),
                ..EvaluatedEntity::default()
            },
        )
        .expect("book ingests");
    engine.build_cache();
    engine
}

/// A View returns the rows in sequence order, keeps the set, and applies
/// reverse to the full sequence.
/// This catches a View that ignores the set, uses uid order, or drops the
/// keyless tail.
#[test]
fn view_returns_ordered_rows_from_set_and_sequence() {
    let entries = vec![
        OrderCase::new(ALBUM, "b", Some(SortKey::String("A".to_string()))),
        OrderCase::new(ALBUM, "a", Some(SortKey::String("B".to_string()))),
        OrderCase::new(BOOK, "c", None),
    ];
    let engine = engine_with_order_keys(multi_media_manifest(), &entries);

    assert_eq!(
        row_identities(&engine.view(&parse_view(json!({}))).expect("view")),
        identities(&[(ALBUM, "a"), (ALBUM, "b"), (BOOK, "c")])
    );
    assert_eq!(
        row_identities(
            &engine
                .view(&parse_view(json!({
                    "set": { "media": "album" },
                    "sequence": { "order": "alpha" }
                })))
                .expect("view")
        ),
        identities(&[(ALBUM, "b"), (ALBUM, "a")])
    );
    assert_eq!(
        row_identities(
            &engine
                .view(&parse_view(json!({ "sequence": { "reverse": false } })))
                .expect("view")
        ),
        identities(&[(ALBUM, "a"), (ALBUM, "b"), (BOOK, "c")])
    );
    assert_eq!(
        row_identities(
            &engine
                .view(&parse_view(json!({ "sequence": { "reverse": true } })))
                .expect("view")
        ),
        identities(&[(BOOK, "c"), (ALBUM, "b"), (ALBUM, "a")])
    );
    assert_eq!(
        row_identities(
            &engine
                .view(&parse_view(
                    json!({ "set": { "media": "album", "id": "missing" } })
                ))
                .expect("view")
        ),
        Vec::<(String, String)>::new()
    );
}

/// Bad View names and shapes fail with the field named, and branches reject a
/// malformed path or an undeclared Media type key.
/// This catches a View that guesses a default or reports a vague error.
#[test]
fn view_errors_name_the_field() {
    let engine = engine_with_two_entities();

    for (value, expected) in [
        (json!({ "sequence": {} }), "must carry 'order' or 'reverse'"),
        (json!({ "unknown": true }), "unknown field `unknown`"),
        (
            json!({ "set": { "filter": "missing" } }),
            "unknown filter 'missing'",
        ),
        (
            json!({ "set": { "grouper": "genre", "group": "Missing" } }),
            "unknown grouper group 'Missing'",
        ),
        (
            json!({ "set": { "media": "film" } }),
            "unknown media type 'film'",
        ),
        (
            json!({ "set": { "order": "missing" } }),
            "unknown order 'missing'",
        ),
        (
            json!({ "sequence": { "order": "missing" } }),
            "unknown order 'missing'",
        ),
        (
            json!({ "groupers": ["missing"] }),
            "groupers[0]: unknown grouper 'missing'",
        ),
        (
            json!({ "branches": { "film": [] } }),
            "branches: unknown media type 'film'",
        ),
        (json!({ "branches": [[""]] }), "an empty key step"),
        (json!({ "branches": [[0]] }), "index 0; indexes start at 1"),
        (
            json!({ "branches": [[1]] }),
            "a branch must start with a key",
        ),
        (
            json!({ "set": { "and": [{ "order": 3 }] } }),
            "and[0].order",
        ),
    ] {
        let outcome = serde_json::from_value::<ViewRequest>(value)
            .map_err(|error| error.to_string())
            .and_then(|request| {
                engine
                    .view(&request)
                    .map(|_| ())
                    .map_err(|error| error.to_string())
            });

        let error = outcome.expect_err("a bad View request must fail");
        assert!(error.contains(expected), "expected '{expected}' in {error}");
    }
}

/// `branches` projects one tree per row: prefixes combine, a prefix wins, a
/// missing key stays absent, arrays keep their source length with null gaps,
/// and the empty forms return the full envelope or whole entity.
/// This catches a projection that invents keys or drops array positions.
#[test]
fn view_branches_project_the_entity_tree() {
    let engine = engine_with_trees();

    let full = engine
        .view(&parse_view(json!({ "branches": [] })))
        .expect("view");
    let envelope = full.targets[0].tree.clone().expect("tree");
    assert_eq!(envelope["album"]["id"], json!("a"));

    let whole = engine
        .view(&parse_view(json!({ "branches": [[]] })))
        .expect("view");
    let entity = whole.targets[0].tree.clone().expect("tree");
    assert_eq!(entity["id"], json!("a"));
    assert_eq!(entity["tags"]["album"], json!("Alpha"));

    let list = engine
        .view(&parse_view(json!({
            "branches": [
                ["tags", "album"],
                ["tags", "albumartist"],
                ["images", "main", 2, "address"],
                ["tags", "missing"]
            ]
        })))
        .expect("view");
    let tree = list.targets[0].tree.clone().expect("tree");
    assert_eq!(
        tree,
        json!({
            "tags": { "album": "Alpha", "albumartist": "Artist" },
            "images": { "main": [ null, { "address": "two" } ] }
        })
    );
    assert!(tree["tags"].get("missing").is_none());
    assert!(tree.get("objects").is_none());

    let prefix = engine
        .view(&parse_view(json!({
            "branches": [["tags"], ["tags", "album"]]
        })))
        .expect("view");
    let tree = prefix.targets[0].tree.clone().expect("tree");
    assert_eq!(tree["tags"]["album"], json!("Alpha"));
    assert_eq!(tree["tags"]["genre"], json!("Rock"));

    let array_end = engine
        .view(&parse_view(json!({ "branches": [["images", "main"]] })))
        .expect("view");
    let tree = array_end.targets[0].tree.clone().expect("tree");
    assert_eq!(tree["images"]["main"].as_array().expect("array").len(), 2);
    assert_eq!(tree["images"]["main"][0]["address"], json!("one"));

    let empty = engine
        .view(&parse_view(json!({ "branches": [["objects", "list", 1]] })))
        .expect("view");
    let tree = empty.targets[0].tree.clone().expect("tree");
    assert_eq!(tree["objects"]["list"], json!([]));

    let map = engine
        .view(&parse_view(json!({
            "branches": { "album": [["tags", "album"]] }
        })))
        .expect("view");
    assert_eq!(
        map.targets[0].tree,
        Some(json!({ "tags": { "album": "Alpha" } }))
    );
    assert!(map.targets[1].tree.is_none(), "book has no map entry");
}

/// `groupers` returns positions in the returned rows, in the Grouper order,
/// and a chain nests every level with top-level positions.
/// This catches groups computed from the wrong order or a chain that shifts
/// positions at deeper levels.
#[test]
fn view_groupers_list_positions_and_chain() {
    let engine = engine_with_trees();

    let none = engine.view(&parse_view(json!({}))).expect("view");
    assert!(none.groups.is_none());

    let flat = engine
        .view(&parse_view(json!({ "groupers": ["genre"] })))
        .expect("view");
    let groups = flat.groups.clone().expect("groups");
    assert_eq!(
        groups,
        vec![
            crate::ViewGroup {
                group: "Jazz".to_string(),
                indices: vec![0, 1],
                groups: None,
            },
            crate::ViewGroup {
                group: "Rock".to_string(),
                indices: vec![0],
                groups: None,
            },
        ]
    );

    let chain = engine
        .view(&parse_view(json!({ "groupers": ["genre", "mood"] })))
        .expect("view");
    let groups = chain.groups.clone().expect("groups");
    assert_eq!(groups[0].group, "Jazz");
    assert_eq!(groups[0].indices, vec![0, 1]);
    let jazz_children = groups[0].groups.clone().expect("children");
    assert_eq!(jazz_children[0].group, "Calm");
    assert_eq!(jazz_children[0].indices, vec![1]);
    assert_eq!(jazz_children[1].group, "Loud");
    assert_eq!(jazz_children[1].indices, vec![0]);

    assert_eq!(groups[1].group, "Rock");
    assert_eq!(groups[1].indices, vec![0]);
    let rock_children = groups[1].groups.clone().expect("children");
    assert_eq!(rock_children.len(), 1);
    assert_eq!(rock_children[0].group, "Loud");
    assert_eq!(rock_children[0].indices, vec![0]);
}

/// Preset validation checks references, duplicates, cycles, and the set and
/// sequence grammar, and names the Preset and field.
/// This catches a bad reference or cycle that reaches the client.
#[test]
fn preset_validation_names_the_preset_and_field() {
    let manifest = |presets: Value| -> LogicManifest {
        let mut manifest: LogicManifest = serde_json::from_value(json!({
            "filters": { "owned": { "media": "album" } },
            "groupers": {
                "genre": { "media": "album", "groups": ["Jazz"] },
                "loose": { "media": "album" }
            },
            "orders": { "alpha": { "media": "album" } },
            "presets": presets
        }))
        .expect("manifest parses");
        manifest.normalize();
        manifest
    };
    let declared = vec![ALBUM.to_string()];

    let valid = manifest(json!({
        "shelf": {
            "ambient": {
                "label": "Ambient",
                "set": { "filter": "owned" },
                "sequence": { "order": "alpha" },
                "filters": ["owned"],
                "orders": ["alpha"],
                "groupers": ["genre"]
            }
        }
    }));
    valid.validate_presets(&declared).expect("valid preset");

    let loose = manifest(json!({
        "shelf": { "ambient": { "set": { "grouper": "loose", "group": "Anything" } } }
    }));
    loose
        .validate_presets(&declared)
        .expect("an unobserved grouper accepts any group at config load");

    for (presets, expected) in [
        (
            json!({ "shelf": { "a": { "filters": ["owned", "owned"] } } }),
            "duplicate name 'owned' in 'filters'",
        ),
        (
            json!({ "shelf": { "a": { "filters": ["missing"] } } }),
            "unknown name 'missing' in 'filters'",
        ),
        (
            json!({ "shelf": { "a": { "orders": ["missing"] } } }),
            "unknown name 'missing' in 'orders'",
        ),
        (
            json!({ "shelf": { "a": { "groupers": ["missing"] } } }),
            "unknown name 'missing' in 'groupers'",
        ),
        (
            json!({ "shelf": { "a": { "presets": [["shelf", "missing"]] } } }),
            "unknown preset ['shelf', 'missing'] in 'presets'",
        ),
        (
            json!({
                "shelf": {
                    "a": { "presets": [["shelf", "b"], ["shelf", "b"]] },
                    "b": {}
                }
            }),
            "duplicate preset ['shelf', 'b'] in 'presets'",
        ),
        (
            json!({
                "shelf": { "a": { "presets": [["room", "b"]] } },
                "room": { "b": { "presets": [["shelf", "a"]] } }
            }),
            "preset cycle",
        ),
        (
            json!({ "shelf": { "a": { "set": { "filter": "missing" } } } }),
            "unknown filter 'missing'",
        ),
        (
            json!({ "shelf": { "a": { "set": { "grouper": "genre", "group": "Rock" } } } }),
            "unknown grouper group 'Rock'",
        ),
        (
            json!({ "shelf": { "a": { "sequence": { "order": "missing" } } } }),
            "sequence field 'order': unknown order 'missing'",
        ),
        (
            json!({ "shelf": { "a": { "label": "" } } }),
            "'label' must be a non-empty string",
        ),
    ] {
        let manifest = manifest(presets);
        let error = manifest
            .validate_presets(&declared)
            .expect_err("an invalid preset must fail")
            .to_string();
        assert!(
            error.contains("preset ['"),
            "error must name a preset: {error}"
        );
        assert!(error.contains(expected), "expected '{expected}' in {error}");
    }
}

/// A Preset wire entry carries defaults and keeps declared list order, while
/// absent labels and empty lists stay out of the payload.
/// This catches a serializer that drops defaults or leaks empty keys.
#[test]
fn preset_serialization_applies_defaults_and_omits_empty_lists() {
    let bare: PresetDef = serde_json::from_value(json!({})).expect("bare preset");
    assert_eq!(
        serde_json::to_value(&bare).expect("serialize"),
        json!({ "set": true, "sequence": { "reverse": false } })
    );

    let full: PresetDef = serde_json::from_value(json!({
        "label": "Ambient 50",
        "set": { "and": [{ "filter": "owned" }, { "order": "alpha" }] },
        "sequence": { "order": "alpha", "reverse": true },
        "filters": ["owned", "other"],
        "orders": ["alpha"],
        "groupers": ["genre"],
        "presets": [["shelf", "other"]]
    }))
    .expect("full preset");
    let wire = serde_json::to_value(&full).expect("serialize");
    assert_eq!(
        wire,
        json!({
            "label": "Ambient 50",
            "set": { "and": [{ "filter": "owned" }, { "order": "alpha" }] },
            "sequence": { "order": "alpha", "reverse": true },
            "filters": ["owned", "other"],
            "orders": ["alpha"],
            "groupers": ["genre"],
            "presets": [["shelf", "other"]]
        })
    );

    let expressions = [
        json!(true),
        json!(false),
        json!({ "media": "album" }),
        json!({ "media": "album", "id": "a" }),
        json!({ "filter": "owned" }),
        json!({ "grouper": "genre" }),
        json!({ "grouper": "genre", "group": "Jazz" }),
        json!({ "order": "alpha" }),
        json!({ "and": [] }),
        json!({ "or": [{ "not": { "filter": "owned" } }] }),
    ];
    for value in expressions {
        let expression: SetExpr =
            serde_json::from_value(value.clone()).expect("set parses");
        assert_eq!(serde_json::to_value(&expression).expect("serialize"), value);
    }
}
