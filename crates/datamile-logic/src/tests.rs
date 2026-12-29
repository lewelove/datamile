use std::cmp::Ordering;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::PathBuf;
use std::sync::Arc;

use datamile_lock::{EntityKey, Step};
use serde_json::{Value, json};

use crate::engine::{
    CachedImageLookup, EntityRecord, EvaluatedEntity, ImageEditMeta, ImageSpecMeta,
    ImageUpsert, LocationOwner, LogicEngine,
};
use crate::{
    BytecodeChunk, EntityChunks, LogicManifest, PredicateExpr, PresetDef, Sequence,
    SortKey, ViewBucket, ViewRequest, ViewTarget,
};

const ALBUM: &str = "album";
const BOOK: &str = "book";

fn manifest() -> LogicManifest {
    let mut manifest: LogicManifest = serde_json::from_value(json!({
        "filters": { "owned": { "reads": ["album.tags.genre"] } },
        "facets": { "genre": { "reads": ["album.tags.genre"], "values": ["Jazz", "Rock"] } },
        "orders": { "alpha": { "reads": ["album.tags.genre"] } }
    }))
    .expect("manifest fixture parses");
    manifest.normalize();
    manifest
}

fn test_chunk(label: &str) -> BytecodeChunk {
    BytecodeChunk::from_bytes(label.as_bytes().to_vec())
}

fn test_chunks(reads: &[&str]) -> EntityChunks {
    let reads = reads
        .iter()
        .map(|read| ((*read).to_string(), test_chunk(read)))
        .collect();

    EntityChunks::new(test_chunk("full-lock"), reads)
}

fn record(media_type: &str, id: &str, path: &str) -> EntityRecord {
    let lock = json!({
        media_type: {
            "id": id,
            "location": { "kind": "dir", "path": path },
        }
    });

    EntityRecord {
        media_type: media_type.to_string(),
        id: id.to_string(),
        path: PathBuf::from(path),
        raw_json: Arc::from(lock.to_string()),
        locations: vec![LocationOwner {
            path: PathBuf::from(path),
            steps: Vec::new(),
        }],
        image_namespaces: vec![("main".to_string(), format!("{id}-img"))],
        chunks: test_chunks(&["album.tags.genre"]),
    }
}

fn eval(filter: &str, genre: &str, title: &str) -> EvaluatedEntity {
    EvaluatedEntity {
        filters: BTreeSet::from([filter.to_string()]),
        facets: HashMap::from([("genre".to_string(), vec![genre.to_string()])]),
        orders: HashMap::from([(
            "alpha".to_string(),
            SortKey::String(title.to_string()),
        )]),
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
            eval("owned", "Rock", "Beta"),
        )
        .expect("first entity ingests");
    engine
        .upsert_entity(
            record(ALBUM, "b", "/library/b"),
            vec![image("b-img", "/library/b/cover.jpg")],
            eval("owned", "Jazz", "Alpha"),
        )
        .expect("second entity ingests");
    engine.build_cache();

    engine
}

/// A reload reads each entity's uid, media type, and read chunk handles
/// without parsing the lock.
///
/// This catches an input builder that re-serializes a typed lock, drops the
/// media type, or hands out raw JSON instead of chunk handles.
#[test]
fn evaluation_inputs_hand_out_read_chunk_handles() {
    let engine = engine_with_two_entities();
    let mut uids = BTreeSet::new();

    for input in engine.evaluation_inputs() {
        assert_eq!(&*input.media_type, ALBUM);
        uids.insert(input.uid);
        assert_eq!(
            input.read_chunks["album.tags.genre"].bytes(),
            b"album.tags.genre"
        );
    }

    assert_eq!(uids.len(), 2, "every entity has its own uid");
}

/// Read locators come from every unit's reads across Media types.
///
/// This catches a read set that drops the second Media type in a
/// multi-media read.
#[test]
fn read_locators_cover_every_media_type_from_reads_alone() {
    let manifest: LogicManifest = serde_json::from_value(json!({
        "filters": { "f": { "reads": ["album.tags.genre", "book.tags.title"] } },
        "facets": { "g": { "reads": ["album.tags.genre", "album.nodes.track"] } },
        "orders": { "o": { "reads": ["book.id"] } }
    }))
    .expect("manifest");

    let locators = manifest.read_locators().expect("read locators");
    let album = &locators[ALBUM];
    assert_eq!(
        album.keys().cloned().collect::<Vec<_>>(),
        vec![
            "album.nodes.track".to_string(),
            "album.tags.genre".to_string()
        ]
    );
    assert_eq!(
        album["album.tags.genre"],
        vec![
            Step::Key("tags".to_string()),
            Step::Key("genre".to_string()),
        ]
    );
    let book = &locators[BOOK];
    assert_eq!(
        book.keys().cloned().collect::<Vec<_>>(),
        vec!["book.id".to_string(), "book.tags.title".to_string()]
    );
}

/// A read-set change lists only missing reads, keeps existing chunks, adds new
/// chunks, and drops removed reads.
///
/// This catches a reload that rebuilds every chunk or leaves a removed read
/// behind in the Entity record.
#[test]
fn read_chunk_sync_keeps_adds_and_drops_chunks() {
    let mut engine = engine_with_two_entities();
    let expanded: LogicManifest = serde_json::from_value(json!({
        "filters": {
            "f": { "reads": ["album.tags.genre", "album.tags.styles"] }
        }
    }))
    .expect("manifest");

    let gaps = engine.read_chunk_gaps(&expanded).expect("gaps");
    assert_eq!(gaps.len(), 2, "one job per Entity");
    for job in &gaps {
        assert_eq!(job.reads.len(), 1);
        assert!(job.reads.contains_key("album.tags.styles"));
    }

    let built = gaps
        .iter()
        .map(|job| {
            (
                job.uid,
                BTreeMap::from([("album.tags.styles".to_string(), test_chunk("styles"))]),
            )
        })
        .collect();
    engine.sync_read_chunks(&expanded, &built).expect("sync");

    for record in engine.entities.values() {
        assert_eq!(
            record.chunks.reads["album.tags.genre"].bytes(),
            b"album.tags.genre"
        );
        assert_eq!(record.chunks.reads["album.tags.styles"].bytes(), b"styles");
        assert_eq!(record.chunks.reads.len(), 2);
    }

    let reduced = manifest();
    assert!(engine.read_chunk_gaps(&reduced).expect("gaps").is_empty());
    engine
        .sync_read_chunks(&reduced, &HashMap::new())
        .expect("drop removed reads");
    for record in engine.entities.values() {
        assert_eq!(record.chunks.reads.len(), 1);
        assert!(record.chunks.reads.contains_key("album.tags.genre"));
    }
}

/// A required read chunk with no existing or newly built chunk fails loudly.
///
/// This catches a reload that silently evaluates an Entity with a missing
/// read.
#[test]
fn read_chunk_sync_rejects_a_missing_chunk() {
    let mut engine = engine_with_two_entities();
    let expanded: LogicManifest = serde_json::from_value(json!({
        "filters": { "f": { "reads": ["album.tags.year"] } }
    }))
    .expect("manifest");

    let error = engine
        .sync_read_chunks(&expanded, &HashMap::new())
        .expect_err("missing chunk must fail");
    assert!(error.to_string().contains("missing read chunk"), "{error}");
}

/// A changed Lock replaces the Entity's chunks in the index.
///
/// This catches an upsert that keeps the previous Lock's read chunks.
#[test]
fn upsert_replaces_entity_chunks() {
    let mut engine = engine_with_two_entities();
    let mut changed = record(ALBUM, "a", "/library/a");
    changed.chunks = test_chunks(&["album.tags.year"]);

    engine
        .upsert_entity(changed, Vec::new(), eval("owned", "Rock", "Beta"))
        .expect("replace");

    let record = engine.entity_record(ALBUM, "a").expect("record");
    assert!(record.chunks.reads.contains_key("album.tags.year"));
    assert!(!record.chunks.reads.contains_key("album.tags.genre"));
}

/// An entity keeps its uid when an evaluation pass swaps the manifest.
/// This catches a reload that rebuilds the index and renumbers every entity.
#[test]
fn an_entity_keeps_one_uid_across_a_reload() {
    let mut engine = engine_with_two_entities();
    let before = engine.id_to_uid.clone();

    let results: HashMap<u32, EvaluatedEntity> = engine
        .evaluation_inputs()
        .iter()
        .map(|input| (input.uid, eval("owned", "Rock", "Beta")))
        .collect();
    engine.apply_evaluations(&PathBuf::from("/config/init.lua"), manifest(), results);

    assert_eq!(before, engine.id_to_uid);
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
        if engine.entities[&input.uid].id == "a" {
            results.insert(input.uid, eval("owned", "Rock", "Beta"));
        }
    }

    engine.apply_evaluations(&PathBuf::from("/config/next.lua"), manifest(), results);

    let response = engine
        .view(&parse_view(
            &engine,
            &json!({ "predicate": { "filter": "owned" } }),
        ))
        .expect("view");
    assert_eq!(
        row_identities(&response),
        identities(&[(ALBUM, "a")]),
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
        let evaluation = if engine.entities[&input.uid].id == "a" {
            eval("owned", "Rock", "Beta")
        } else {
            EvaluatedEntity::default()
        };

        results.insert(input.uid, evaluation);
    }

    engine.apply_evaluations(&PathBuf::from("/config/init.lua"), manifest(), results);

    let response = engine
        .view(&parse_view(
            &engine,
            &json!({ "predicate": { "filter": "owned" } }),
        ))
        .expect("view");
    assert_eq!(
        row_identities(&response),
        identities(&[(ALBUM, "a")]),
        "the failed entity stays indexed but out of the filter"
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

    let ordered_ids = |engine: &LogicEngine| -> Vec<String> {
        engine
            .view(&parse_view(
                engine,
                &json!({ "sequence": { "order": "alpha" } }),
            ))
            .expect("view")
            .targets
            .into_iter()
            .map(|row| row.id)
            .collect()
    };

    let before = ordered_ids(&engine);

    engine.remove_entity_by_id(ALBUM, "a");
    engine
        .upsert_entity(record(ALBUM, "a", "/library/a"), vec![], payload)
        .expect("entity re-ingests");
    engine.build_cache();

    let after = ordered_ids(&engine);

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

    let response = engine
        .view(&parse_view(
            &engine,
            &json!({ "sequence": { "order": "alpha" } }),
        ))
        .expect("view");
    assert_eq!(
        response
            .targets
            .into_iter()
            .map(|row| row.id)
            .collect::<Vec<_>>(),
        vec!["b".to_string(), "a".to_string()]
    );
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
}

/// Lookup and removal use the path key as given, so only the canonical root
/// directory finds the indexed Entity.
///
/// This catches a path alias that resolves to the same Entity under two
/// spellings.
#[test]
fn lookup_and_removal_use_the_canonical_root_key() {
    let dir = tempfile::tempdir().expect("temp dir");
    let real = dir.path().join("real");
    std::fs::create_dir(&real).expect("real dir");
    let canonical = real.canonicalize().expect("canonical root");
    let alias = dir.path().join("alias");
    std::os::unix::fs::symlink(&real, &alias).expect("alias symlink");
    let mut engine = LogicEngine::new(PathBuf::from("/config/init.lua"), manifest());
    let path = canonical.to_str().expect("utf8 root path");

    engine
        .upsert_entity(
            record(ALBUM, "a", path),
            Vec::new(),
            eval("owned", "Rock", "A"),
        )
        .expect("album ingests");

    assert_eq!(engine.entity_id_by_path(ALBUM, &canonical), Some("a"));
    assert_eq!(engine.entity_id_by_path(ALBUM, &alias), None);
    assert_eq!(engine.remove_entity_by_type_and_path(ALBUM, &alias), None);
    assert_eq!(
        engine.remove_entity_by_type_and_path(ALBUM, &canonical),
        Some("a".to_string())
    );
}

/// Observed facet values are unique and in natural string order.
/// This catches a hook input that repeats a value or arrives unsorted.
#[test]
fn observed_facet_values_are_natural_and_unique() {
    let engine = engine_with_two_entities();

    let observed = engine.observed_facet_values();

    assert_eq!(
        observed["genre"],
        vec!["Jazz".to_string(), "Rock".to_string()]
    );
}

/// The stored facet value order drives View buckets and the manifest values.
/// This catches View output and manifest that disagree with the stored order.
#[test]
fn set_facet_values_orders_view_buckets_and_manifest() {
    let mut engine = engine_with_two_entities();
    let values = vec!["Rock".to_string(), "Jazz".to_string()];

    assert!(
        engine.set_facet_values(HashMap::from([("genre".to_string(), values.clone(),)]))
    );
    let response = engine
        .view(&parse_view(
            &engine,
            &json!({ "split": [{ "facet": "genre" }] }),
        ))
        .expect("view");
    let buckets = response.buckets.expect("buckets");
    let ordered: Vec<&str> = buckets.iter().map(|bucket| bucket.value.as_str()).collect();
    assert_eq!(ordered, vec!["Rock", "Jazz"]);

    let wire = serde_json::to_value(&engine.manifest).expect("manifest json");
    assert_eq!(wire["facets"]["genre"]["values"], json!(values));
    assert!(!engine.set_facet_values(HashMap::from([("genre".to_string(), values,)])));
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
            eval("owned", "Rock", "Shared"),
        )
        .expect("album ingests");
    engine
        .upsert_entity(
            record(BOOK, "shared", "/library/shared"),
            Vec::new(),
            EvaluatedEntity::default(),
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
            eval("owned", "Rock", "Shared"),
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
            eval("owned", "Rock", "Beta"),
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
    }];
    engine
        .upsert_entity(first, Vec::new(), EvaluatedEntity::default())
        .expect("first entity");

    let mut second = record(ALBUM, "b", "/library/b");
    second.locations = vec![LocationOwner {
        path: shared.clone(),
        steps,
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
            eval("owned", "Rock", "Beta"),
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
            eval("owned", "Rock", "Beta"),
        )
        .expect("first ingest");
    engine
        .upsert_entity(
            record_with_image(ALBUM, "a", "/library/a", address),
            vec![image(address, "/library/a/scan.jpg")],
            eval("owned", "Rock", "Beta"),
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
            eval("owned", "Rock", "Dune"),
        )
        .expect("album ingests");
    engine
        .upsert_entity(
            record(BOOK, "Dune", "/books/Dune"),
            Vec::new(),
            EvaluatedEntity::default(),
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

    engine.remove_entity_by_id(BOOK, "Dune");
    assert!(engine.entity_record(BOOK, "Dune").is_none());
    assert!(engine.entity_record(ALBUM, "Dune").is_some());
}

/// An entity with no stored evaluation joins the keyless tail of an Order view.
/// This checks that the Order sequence contains the full universe.
#[test]
fn an_entity_without_an_evaluation_joins_the_keyless_tail() {
    let manifest = manifest();
    let mut engine =
        LogicEngine::new(PathBuf::from("/config/init.lua"), manifest.clone());

    for id in ["a", "b"] {
        engine
            .upsert_entity(
                record(ALBUM, id, &format!("/library/{id}")),
                Vec::new(),
                eval("owned", "Rock", "Beta"),
            )
            .expect("entity ingests");
    }
    engine.build_cache();

    let mut results = HashMap::new();
    for input in engine.evaluation_inputs() {
        if engine.entities[&input.uid].id == "a" {
            results.insert(input.uid, eval("owned", "Rock", "Beta"));
        }
    }
    engine.apply_evaluations(&PathBuf::from("/config/init.lua"), manifest, results);

    let response = engine
        .view(&parse_view(
            &engine,
            &json!({ "sequence": { "order": "alpha" } }),
        ))
        .expect("view");
    assert_eq!(
        response
            .targets
            .into_iter()
            .map(|row| row.id)
            .collect::<Vec<_>>(),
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
            eval("owned", "Rock", "Beta"),
        )
        .expect("album ingests");
    engine
        .upsert_entity(
            record(BOOK, "b", "/books/b"),
            Vec::new(),
            eval("owned", "Jazz", "Alpha"),
        )
        .expect("book ingests");
    engine.build_cache();

    let album_uid = engine.id_to_uid[&(ALBUM.to_string(), "a".to_string())];
    let book_uid = engine.id_to_uid[&(BOOK.to_string(), "b".to_string())];

    assert_eq!(engine.orders_cache["alpha"], vec![book_uid, album_uid]);
    assert!(engine.order_sets_cache["alpha"].contains(book_uid));
    assert!(engine.order_sets_cache["alpha"].contains(album_uid));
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

/// Normalization keeps declaration order.
#[test]
fn normalize_keeps_declaration_order() {
    let mut manifest: LogicManifest = serde_json::from_value(json!({
        "filters": {
            "b": { "reads": ["album.tags.genre"] },
            "a": { "reads": ["album.tags.genre"] }
        },
        "facets": { "g": { "reads": ["album.tags.genre"] } },
        "orders": {
            "z": { "reads": ["album.tags.genre"] },
            "y": { "reads": ["album.tags.genre"] }
        }
    }))
    .expect("manifest parses");
    manifest.normalize();

    assert_eq!(manifest.filters_order, vec!["b", "a"]);
    assert_eq!(manifest.facets_order, vec!["g"]);
    assert_eq!(manifest.orders_order, vec!["z", "y"]);
}

fn parse_predicate(value: Value) -> PredicateExpr {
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

fn predicate_identities(
    engine: &LogicEngine,
    expr: &PredicateExpr,
) -> Vec<(String, String)> {
    let mut values: Vec<(String, String)> = engine
        .evaluate_predicate(expr)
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

/// Every predicate leaf selects the right entities.
/// This catches a leaf that reads the wrong cache or ignores its name.
#[test]
fn predicate_leaves_select_the_right_entities() {
    let engine = engine_with_two_entities();

    assert_eq!(
        predicate_identities(&engine, &parse_predicate(json!({ "media": "album" }))),
        identities(&[(ALBUM, "a"), (ALBUM, "b")])
    );
    assert_eq!(
        predicate_identities(
            &engine,
            &parse_predicate(json!({ "media": "album", "id": "a" }))
        ),
        identities(&[(ALBUM, "a")])
    );
    assert_eq!(
        predicate_identities(&engine, &parse_predicate(json!({ "filter": "owned" }))),
        identities(&[(ALBUM, "a"), (ALBUM, "b")])
    );
    assert_eq!(
        predicate_identities(&engine, &parse_predicate(json!({ "facet": "genre" }))),
        identities(&[(ALBUM, "a"), (ALBUM, "b")])
    );
    assert_eq!(
        predicate_identities(
            &engine,
            &parse_predicate(json!({ "facet": "genre", "value": "Jazz" }))
        ),
        identities(&[(ALBUM, "b")])
    );
    assert_eq!(
        predicate_identities(&engine, &parse_predicate(json!({ "order": "alpha" }))),
        identities(&[(ALBUM, "a"), (ALBUM, "b")])
    );
}

/// Empty `and`, empty `or`, and `not` follow the one universe `U`.
/// This catches a complement that ignores media types or empty combinators.
#[test]
fn predicate_combinators_use_the_universe() {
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
        predicate_identities(&engine, &parse_predicate(json!({ "and": [] }))),
        identities(&[(ALBUM, "a"), (BOOK, "b")])
    );
    assert_eq!(
        predicate_identities(&engine, &parse_predicate(json!({ "or": [] }))),
        Vec::<(String, String)>::new()
    );
    assert_eq!(
        predicate_identities(
            &engine,
            &parse_predicate(json!({ "not": { "filter": "owned" } }))
        ),
        identities(&[(BOOK, "b")])
    );
    assert_eq!(
        predicate_identities(&engine, &parse_predicate(json!({ "not": true }))),
        Vec::<(String, String)>::new()
    );
}

/// Unknown set names fail validation, while a known media type with a missing
/// id selects nothing.
/// This catches a validator that guesses a default or rejects an absent id.
#[test]
fn predicate_names_validate_and_absent_ids_select_nothing() {
    let mut engine = engine_with_two_entities();
    engine.set_declared_media(&[ALBUM.to_string(), "film".to_string()]);

    for (value, expected) in [
        (json!({ "filter": "missing" }), "unknown filter 'missing'"),
        (json!({ "facet": "missing" }), "unknown facet 'missing'"),
        (
            json!({ "facet": "genre", "value": "Missing" }),
            "unknown facet value 'Missing' for facet 'genre'",
        ),
        (json!({ "order": "missing" }), "unknown order 'missing'"),
        (
            json!({ "media": "missing" }),
            "unknown media type 'missing'",
        ),
    ] {
        let expr = parse_predicate(value);
        let err = engine
            .evaluate_predicate(&expr)
            .expect_err("an unknown name must fail");
        assert!(
            format!("{err:#}").contains(expected),
            "expected '{expected}' in {err:#}"
        );
    }

    assert_eq!(
        predicate_identities(
            &engine,
            &parse_predicate(json!({ "media": "album", "id": "missing" }))
        ),
        Vec::<(String, String)>::new()
    );
    assert_eq!(
        predicate_identities(&engine, &parse_predicate(json!({ "media": "film" }))),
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
        predicate_identities(&engine, &parse_predicate(json!({ "order": "alpha" }))),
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
fn predicate_and_sequence_shape_errors_name_the_field_and_path() {
    for (value, expected) in [
        (json!({}), "must carry one form"),
        (json!({ "unknown": "x" }), "unknown field 'unknown'"),
        (
            json!({ "filter": ["owned"] }),
            "predicate at 'filter': expected a string, got array",
        ),
        (
            json!({ "and": [{ "order": 3 }] }),
            "predicate at 'and[0].order': expected a string, got number",
        ),
        (
            json!({ "media": "album", "filter": "owned" }),
            "field 'filter' is not allowed with 'media'",
        ),
        (
            json!({ "and": [{ "filter": "missing" }] }),
            "predicate at 'and[0]': unknown filter 'missing'",
        ),
    ] {
        if let Ok(expr) = serde_json::from_value::<PredicateExpr>(value.clone()) {
            let err = engine_with_two_entities()
                .evaluate_predicate(&expr)
                .expect_err("bad expression must fail");
            assert!(
                format!("{err:#}").contains(expected),
                "expected '{expected}' in {err:#}"
            );
        } else {
            let err = serde_json::from_value::<PredicateExpr>(value.clone())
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
        "filters": { "owned": { "reads": ["album.tags.genre", "book.tags.genre"] } },
        "facets": { "genre": { "reads": ["album.tags.genre", "book.tags.genre"], "values": ["Jazz", "Rock"] } },
        "orders": { "alpha": { "reads": ["album.tags.genre", "book.tags.genre"] } }
    }))
    .expect("multi-media manifest parses");
    manifest.normalize();
    manifest
}

fn parse_view(engine: &LogicEngine, value: &Value) -> ViewRequest {
    engine
        .parse_view_request(value)
        .expect("view request parses")
}

fn row_identities(response: &crate::ViewResponse) -> Vec<(String, String)> {
    response
        .targets
        .iter()
        .map(|row| (row.media.clone(), row.id.clone()))
        .collect()
}

fn target_tree<'a>(
    response: &'a crate::ViewResponse,
    media: &str,
    id: &str,
) -> Option<&'a Value> {
    response.trees.as_ref()?.get(media)?.get(id)
}

/// One entity whose stored Lock carries the given entity object.
fn record_from_lock(
    media_type: &str,
    id: &str,
    path: &str,
    entity: &Value,
) -> EntityRecord {
    let lock = json!({ media_type: entity });

    EntityRecord {
        media_type: media_type.to_string(),
        id: id.to_string(),
        path: PathBuf::from(path),
        raw_json: Arc::from(lock.to_string()),
        locations: vec![LocationOwner {
            path: PathBuf::from(path),
            steps: Vec::new(),
        }],
        image_namespaces: Vec::new(),
        chunks: test_chunks(&["album.tags.genre"]),
    }
}

/// An engine with one album and one book, each carrying a Lock with tags,
/// images, objects, and nodes for branch projection.
fn engine_with_trees() -> LogicEngine {
    let mut manifest: LogicManifest = serde_json::from_value(json!({
        "filters": { "owned": { "reads": ["album.tags.album", "book.tags.title"] } },
        "facets": {
            "genre": { "reads": ["album.tags.genre", "book.tags.genre"], "values": ["Jazz", "Rock"] },
            "mood": { "reads": ["album.tags.genre", "book.tags.genre"], "values": ["Calm", "Loud"] }
        },
        "orders": { "alpha": { "reads": ["album.tags.album", "book.tags.title"] } }
    }))
    .expect("manifest parses");
    manifest.normalize();

    let mut engine = LogicEngine::new(PathBuf::from("/config/init.lua"), manifest);
    engine.set_declared_media(&[ALBUM.to_string(), BOOK.to_string()]);

    let album = json!({
        "id": "a",
        "location": { "kind": "dir", "path": "/library/a" },
        "tags": { "album": "Alpha", "albumartist": "Artist", "genre": "Rock" },
        "objects": { "list": [], "meta": { "none": null, "value": 1 } },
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
                facets: HashMap::from([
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
                facets: HashMap::from([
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

/// A View returns the rows in sequence order and applies the predicate.
/// This catches a View that ignores the predicate, uses uid order, or drops
/// the keyless tail.
#[test]
fn view_returns_ordered_rows_from_predicate_and_sequence() {
    let entries = vec![
        OrderCase::new(ALBUM, "b", Some(SortKey::String("A".to_string()))),
        OrderCase::new(ALBUM, "a", Some(SortKey::String("B".to_string()))),
        OrderCase::new(BOOK, "c", None),
    ];
    let engine = engine_with_order_keys(multi_media_manifest(), &entries);

    assert_eq!(
        row_identities(&engine.view(&parse_view(&engine, &json!({}))).expect("view")),
        identities(&[(ALBUM, "a"), (ALBUM, "b"), (BOOK, "c")])
    );
    assert_eq!(
        row_identities(
            &engine
                .view(&parse_view(
                    &engine,
                    &json!({
                        "predicate": { "media": "album" },
                        "sequence": { "order": "alpha" }
                    })
                ))
                .expect("view")
        ),
        identities(&[(ALBUM, "b"), (ALBUM, "a")])
    );
    assert_eq!(
        row_identities(
            &engine
                .view(&parse_view(
                    &engine,
                    &json!({ "sequence": { "reverse": false } })
                ))
                .expect("view")
        ),
        identities(&[(ALBUM, "a"), (ALBUM, "b"), (BOOK, "c")])
    );
    assert_eq!(
        row_identities(
            &engine
                .view(&parse_view(
                    &engine,
                    &json!({ "sequence": { "reverse": true } })
                ))
                .expect("view")
        ),
        identities(&[(BOOK, "c"), (ALBUM, "b"), (ALBUM, "a")])
    );
    assert_eq!(
        row_identities(
            &engine
                .view(&parse_view(
                    &engine,
                    &json!({ "predicate": { "media": "album", "id": "missing" } })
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
            json!({ "predicate": { "filter": "missing" } }),
            "unknown filter 'missing'",
        ),
        (
            json!({ "predicate": { "facet": "genre", "value": "Missing" } }),
            "unknown facet value 'Missing' for facet 'genre'",
        ),
        (
            json!({ "predicate": { "media": "film" } }),
            "unknown media type 'film'",
        ),
        (
            json!({ "predicate": { "order": "missing" } }),
            "unknown order 'missing'",
        ),
        (
            json!({ "sequence": { "order": "missing" } }),
            "unknown order 'missing'",
        ),
        (json!({ "split": [] }), "split: must be a non-empty list"),
        (
            json!({ "split": [{ "facet": "missing" }] }),
            "split[0]: unknown facet 'missing'",
        ),
        (
            json!({ "split": [{ "facet": "genre" }, { "facet": "genre" }] }),
            "duplicate facet 'genre'",
        ),
        (
            json!({ "branches": { "film": [] } }),
            "branches: unknown media type 'film'",
        ),
        (
            json!({ "branches": [["tags"]] }),
            "branches: expected an object",
        ),
        (
            json!({ "branches": { "album": "tags" } }),
            "branches.album: expected a list of steps lists",
        ),
        (
            json!({ "branches": { "album": [[""]] } }),
            "an empty key step",
        ),
        (
            json!({ "branches": { "album": [[0]] } }),
            "index 0; indexes start at 1",
        ),
        (
            json!({ "branches": { "album": [[1]] } }),
            "a branch must start with a key",
        ),
        (
            json!({ "predicate": { "and": [{ "order": 3 }] } }),
            "and[0].order",
        ),
        (
            json!({ "set": { "filter": "owned" } }),
            "unknown field `set`",
        ),
    ] {
        let outcome = engine
            .parse_view_request(&value)
            .map(|_| ())
            .map_err(|error| error.to_string());

        let error = outcome.expect_err("a bad View request must fail");
        assert!(error.contains(expected), "expected '{expected}' in {error}");
    }
}

/// A full envelope branch, a whole entity branch, and a zero step branch
/// return the documented tree roots.
/// This catches a projection that treats a zero step path as a narrower path.
#[test]
fn view_branches_project_the_two_roots() {
    let engine = engine_with_trees();

    let full = engine
        .view(&parse_view(
            &engine,
            &json!({ "branches": { "album": [] } }),
        ))
        .expect("view");
    let envelope = target_tree(&full, ALBUM, "a").expect("tree");
    assert_eq!(envelope["album"]["id"], json!("a"));

    let whole = engine
        .view(&parse_view(
            &engine,
            &json!({ "branches": { "album": [[]] } }),
        ))
        .expect("view");
    let entity = target_tree(&whole, ALBUM, "a").expect("tree");
    assert_eq!(entity["id"], json!("a"));
    assert_eq!(entity["tags"]["album"], json!("Alpha"));

    let zero_step_wins = engine
        .view(&parse_view(
            &engine,
            &json!({
                "branches": { "album": [[], ["tags", "album"]] }
            }),
        ))
        .expect("view");
    assert_eq!(
        target_tree(&zero_step_wins, ALBUM, "a"),
        Some(&json!({
            "id": "a",
            "location": { "kind": "dir", "path": "/library/a" },
            "tags": { "album": "Alpha", "albumartist": "Artist", "genre": "Rock" },
            "objects": { "list": [], "meta": { "none": null, "value": 1 } },
            "images": { "main": [ { "address": "one" }, { "address": "two" } ] },
            "nodes": { "track": [ { "tags": { "title": "One" } }, { "tags": { "title": "Two" } } ] }
        }))
    );
}

/// Branch paths overlay by prefix, keep missing keys absent, and keep arrays
/// at source length with null gaps.
/// This catches a projection that invents keys or drops array positions.
#[test]
fn view_branches_overlay_paths_and_keep_array_gaps() {
    let engine = engine_with_trees();

    let list = engine
        .view(&parse_view(
            &engine,
            &json!({
                "branches": { "album": [
                    ["tags", "album"],
                    ["tags", "albumartist"],
                    ["images", "main", 2, "address"],
                    ["tags", "missing"]
                ] }
            }),
        ))
        .expect("view");
    let tree = target_tree(&list, ALBUM, "a").expect("tree");
    assert_eq!(
        tree,
        &json!({
            "tags": { "album": "Alpha", "albumartist": "Artist" },
            "images": { "main": [ null, { "address": "two" } ] }
        })
    );
    assert!(tree["tags"].get("missing").is_none());
    assert!(tree.get("objects").is_none());

    let prefix = engine
        .view(&parse_view(
            &engine,
            &json!({
                "branches": { "album": [["tags"], ["tags", "album"]] }
            }),
        ))
        .expect("view");
    let tree = target_tree(&prefix, ALBUM, "a").expect("tree");
    assert_eq!(tree["tags"]["album"], json!("Alpha"));
    assert_eq!(tree["tags"]["genre"], json!("Rock"));

    let array_end = engine
        .view(&parse_view(
            &engine,
            &json!({ "branches": { "album": [["images", "main"]] } }),
        ))
        .expect("view");
    let tree = target_tree(&array_end, ALBUM, "a").expect("tree");
    assert_eq!(tree["images"]["main"].as_array().expect("array").len(), 2);
    assert_eq!(tree["images"]["main"][0]["address"], json!("one"));

    let empty = engine
        .view(&parse_view(
            &engine,
            &json!({ "branches": { "album": [["objects", "list", 1]] } }),
        ))
        .expect("view");
    let tree = target_tree(&empty, ALBUM, "a").expect("tree");
    assert_eq!(tree["objects"]["list"], json!([]));
}

/// An absent Media key gets no tree, an empty map returns empty trees, and an
/// omitted branches field returns no trees section.
/// This catches a projection that always writes a trees section.
#[test]
fn view_branches_trees_presence_follows_the_map() {
    let engine = engine_with_trees();

    let map = engine
        .view(&parse_view(
            &engine,
            &json!({
                "branches": { "album": [["tags", "album"]] }
            }),
        ))
        .expect("view");
    assert_eq!(
        target_tree(&map, ALBUM, "a"),
        Some(&json!({ "tags": { "album": "Alpha" } }))
    );
    assert!(
        target_tree(&map, BOOK, "b").is_none(),
        "book has no map entry"
    );

    let empty_map = engine
        .view(&parse_view(&engine, &json!({ "branches": {} })))
        .expect("view");
    assert_eq!(empty_map.trees, Some(BTreeMap::new()));

    let no_branches = engine.view(&parse_view(&engine, &json!({}))).expect("view");
    assert!(no_branches.trees.is_none());
}

/// A View request validates body shape, top-level keys, predicate, sequence,
/// split, and branches in that fixed order, and branch keys in byte order
/// check the declared Media type before the branch list.
/// This catches a request whose first reported error depends on JSON key
/// order or on branch value order.
#[test]
fn view_validation_order_is_fixed() {
    let engine = engine_with_trees();

    let error = engine
        .parse_view_request(&json!([]))
        .expect_err("array body must fail");
    assert!(error.to_string().contains("expected an object"), "{error}");

    let error = engine
        .parse_view_request(&json!({ "zzz": true, "predicate": 5 }))
        .expect_err("unknown key must win");
    assert!(error.to_string().contains("unknown field `zzz`"), "{error}");

    let error = engine
        .parse_view_request(&json!({
            "predicate": { "filter": "missing" },
            "sequence": {}
        }))
        .expect_err("predicate must win");
    assert!(
        error.to_string().contains("unknown filter 'missing'"),
        "{error}"
    );

    let error = engine
        .parse_view_request(&json!({
            "sequence": { "order": "missing" },
            "split": 5
        }))
        .expect_err("sequence must win");
    assert!(
        error.to_string().contains("unknown order 'missing'"),
        "{error}"
    );

    let error = engine
        .parse_view_request(&json!({
            "split": [{ "facet": "missing" }],
            "branches": 5
        }))
        .expect_err("split must win");
    assert!(
        error.to_string().contains("unknown facet 'missing'"),
        "{error}"
    );

    let error = engine
        .parse_view_request(&json!({ "branches": { "film": 5 } }))
        .expect_err("unknown branch key must win over its value");
    assert!(
        error.to_string().contains("unknown media type 'film'"),
        "{error}"
    );

    let error = engine
        .parse_view_request(&json!({
            "branches": { "book": 5, "album": 5 }
        }))
        .expect_err("branch keys must check in byte order");
    assert!(
        error
            .to_string()
            .contains("branches.album: expected a list"),
        "{error}"
    );
}

/// A View tree keeps stored object null values unchanged.
///
/// This catches a projection that drops nulls while walking branches.
#[test]
fn view_tree_preserves_stored_object_nulls() {
    let engine = engine_with_trees();

    let whole = engine
        .view(&parse_view(
            &engine,
            &json!({ "branches": { "album": [[]] } }),
        ))
        .expect("view");
    let entity = target_tree(&whole, ALBUM, "a").expect("tree");
    assert_eq!(entity["objects"]["meta"]["none"], Value::Null);

    let projected = engine
        .view(&parse_view(
            &engine,
            &json!({ "branches": { "album": [["objects", "meta"]] } }),
        ))
        .expect("view");
    let tree = target_tree(&projected, ALBUM, "a").expect("tree");
    assert_eq!(tree["objects"]["meta"]["none"], Value::Null);
}

/// `split` nests buckets in facet value order, uses canonical target identity
/// order for bucket membership, and places a multi-valued target in each
/// matching bucket.
/// This catches buckets computed from View order or a single-value facet.
#[test]
fn view_split_buckets_order_and_overlap() {
    let engine = engine_with_trees();

    let none = engine.view(&parse_view(&engine, &json!({}))).expect("view");
    assert!(none.buckets.is_none());

    let flat = engine
        .view(&parse_view(
            &engine,
            &json!({ "split": [{ "facet": "genre" }] }),
        ))
        .expect("view");
    assert_eq!(
        flat.buckets.clone().expect("buckets"),
        vec![
            crate::ViewBucket {
                facet: "genre".to_string(),
                value: "Jazz".to_string(),
                targets: vec![
                    ViewTarget {
                        media: ALBUM.to_string(),
                        id: "a".to_string(),
                    },
                    ViewTarget {
                        media: BOOK.to_string(),
                        id: "b".to_string(),
                    },
                ],
                buckets: None,
            },
            crate::ViewBucket {
                facet: "genre".to_string(),
                value: "Rock".to_string(),
                targets: vec![ViewTarget {
                    media: ALBUM.to_string(),
                    id: "a".to_string(),
                }],
                buckets: None,
            },
        ]
    );

    let reversed = engine
        .view(&parse_view(
            &engine,
            &json!({
                "predicate": { "media": "album" },
                "sequence": { "reverse": true },
                "split": [{ "facet": "genre" }]
            }),
        ))
        .expect("view");
    assert_eq!(
        reversed.buckets.expect("buckets")[0].targets,
        vec![ViewTarget {
            media: ALBUM.to_string(),
            id: "a".to_string(),
        }]
    );

    let chain = engine
        .view(&parse_view(
            &engine,
            &json!({
                "split": [{ "facet": "genre" }, { "facet": "mood" }]
            }),
        ))
        .expect("view");
    let buckets = chain.buckets.clone().expect("buckets");
    assert_eq!(buckets[0].facet, "genre");
    assert_eq!(buckets[0].value, "Jazz");
    let jazz_children = buckets[0].buckets.clone().expect("children");
    assert_eq!(
        jazz_children,
        vec![
            ViewBucket {
                facet: "mood".to_string(),
                value: "Calm".to_string(),
                targets: vec![ViewTarget {
                    media: BOOK.to_string(),
                    id: "b".to_string(),
                }],
                buckets: None,
            },
            ViewBucket {
                facet: "mood".to_string(),
                value: "Loud".to_string(),
                targets: vec![ViewTarget {
                    media: ALBUM.to_string(),
                    id: "a".to_string(),
                }],
                buckets: None,
            },
        ]
    );
    let rock_children = buckets[1].buckets.clone().expect("children");
    assert_eq!(rock_children.len(), 1);
    assert_eq!(rock_children[0].value, "Loud");
}

/// A target with no value for a nested facet stays in its parent bucket's
/// `targets` and creates no child bucket.
/// This catches a nested split that drops a member from the parent.
#[test]
fn nested_bucket_keeps_a_target_without_a_child_value() {
    let mut engine = engine_with_trees();
    let book_uid = engine.id_to_uid[&(BOOK.to_string(), "b".to_string())];
    engine
        .evaluated_logic
        .get_mut(&book_uid)
        .expect("book eval")
        .facets
        .remove("mood");
    engine.build_cache();

    let response = engine
        .view(&parse_view(
            &engine,
            &json!({
                "split": [{ "facet": "genre" }, { "facet": "mood" }]
            }),
        ))
        .expect("view");
    let jazz = &response.buckets.expect("buckets")[0];
    assert!(
        jazz.targets
            .iter()
            .any(|target| target.media == BOOK && target.id == "b")
    );
    let children = jazz.buckets.clone().expect("children");
    assert_eq!(children.len(), 1);
    assert_eq!(children[0].value, "Loud");
}

fn preset_manifest(presets: &Value) -> LogicManifest {
    let mut manifest: LogicManifest = serde_json::from_value(json!({
        "filters": { "owned": { "reads": "album.tags.genre" } },
        "facets": {
            "genre": {
                "reads": "album.tags.genre",
                "values": ["Jazz", "Rock"]
            },
            "loose": { "reads": "album.tags.genre" }
        },
        "orders": { "alpha": { "reads": "album.tags.genre" } },
        "presets": presets
    }))
    .expect("manifest parses");
    manifest.normalize();
    manifest
}

fn assert_preset_fails(cases: &[(Value, &str)]) {
    let declared = vec![ALBUM.to_string()];
    let actions = vec!["play".to_string()];
    for (presets, expected) in cases {
        let manifest = preset_manifest(presets);
        let error = manifest
            .validate_presets(&declared, &actions)
            .expect_err("an invalid preset must fail")
            .to_string();
        assert!(
            error.contains("preset [") || error.contains("preset role"),
            "error must name a preset: {error}"
        );
        assert!(error.contains(expected), "expected '{expected}' in {error}");
    }
}

/// A valid Preset loads, and an unresolved Facet accepts any value at config
/// load.
/// This catches valid Preset fields that the validator rejects.
#[test]
fn preset_validation_accepts_valid_presets() {
    let declared = vec![ALBUM.to_string()];
    let actions = vec!["play".to_string()];
    let valid = preset_manifest(&json!({
        "action": { "play": { "label": "Play", "action": "play" } },
        "shelf": {
            "ambient": {
                "label": "Ambient",
                "description": "Quiet albums",
                "predicate": { "filter": "owned" },
                "sequence": { "order": "alpha" },
                "split": [{ "facet": "genre" }],
                "presets": [["action", "play"]]
            }
        }
    }));
    valid
        .validate_presets(&declared, &actions)
        .expect("valid preset");

    let loose = preset_manifest(&json!({
        "shelf": {
            "ambient": {
                "predicate": { "facet": "loose", "value": "Anything" }
            }
        }
    }));
    loose
        .validate_presets(&declared, &actions)
        .expect("an unresolved facet accepts any value at config load");
}

/// Preset references, duplicates, and cycles fail with the Preset named.
/// This catches a reference graph that would leave a client invalid.
#[test]
fn preset_validation_rejects_references_and_cycles() {
    assert_preset_fails(&[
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
    ]);
}

/// Preset query, action, split, text, and identity errors name the field.
/// This catches malformed Preset data that reaches the client.
#[test]
fn preset_validation_rejects_query_and_text_errors() {
    assert_preset_fails(&[
        (
            json!({ "shelf": { "a": { "predicate": { "filter": "missing" } } } }),
            "unknown filter 'missing'",
        ),
        (
            json!({ "shelf": { "a": { "predicate": { "facet": "genre", "value": "Missing" } } } }),
            "unknown facet value 'Missing' for facet 'genre'",
        ),
        (
            json!({ "shelf": { "a": { "sequence": { "order": "missing" } } } }),
            "sequence field 'order': unknown order 'missing'",
        ),
        (
            json!({ "shelf": { "a": { "action": "missing" } } }),
            "unknown action 'missing' in 'action'",
        ),
        (
            json!({ "shelf": { "a": { "split": [{ "facet": "missing" }] } } }),
            "split[0]: unknown facet 'missing'",
        ),
        (
            json!({ "shelf": { "a": { "label": "" } } }),
            "'label' must be a non-empty string",
        ),
        (
            json!({ "shelf": { "a": { "description": "" } } }),
            "'description' must be a non-empty string",
        ),
        (
            json!({ "shelf": { "a": { "action": "" } } }),
            "'action' must be a non-empty string",
        ),
        (
            json!({ "Shelf": { "a": {} } }),
            "preset role 'Shelf' must match [a-z0-9_]+ and contain a non-digit",
        ),
    ]);
}

/// A Preset wire entry carries only declared fields verbatim, with no resolved
/// predicate or sequence defaults, and a bare Preset emits an empty object.
/// This catches a serializer that invents fields or drops declared ones.
#[test]
fn preset_serialization_is_verbatim() {
    let bare: PresetDef = serde_json::from_value(json!({})).expect("bare preset");
    assert_eq!(serde_json::to_value(&bare).expect("serialize"), json!({}));

    let full: PresetDef = serde_json::from_value(json!({
        "label": "Ambient 50",
        "description": "Quiet albums",
        "action": "play",
        "predicate": { "and": [{ "filter": "owned" }, { "facet": "genre", "value": "Jazz" }] },
        "sequence": { "order": "alpha" },
        "split": [{ "facet": "genre" }],
        "presets": [["shelf", "other"]]
    }))
    .expect("full preset");
    let wire = serde_json::to_value(&full).expect("serialize");
    assert_eq!(
        wire,
        json!({
            "label": "Ambient 50",
            "description": "Quiet albums",
            "action": "play",
            "predicate": { "and": [{ "filter": "owned" }, { "facet": "genre", "value": "Jazz" }] },
            "sequence": { "order": "alpha" },
            "split": [{ "facet": "genre" }],
            "presets": [["shelf", "other"]]
        })
    );

    let expressions = [
        json!(true),
        json!(false),
        json!({ "media": "album" }),
        json!({ "media": "album", "id": "a" }),
        json!({ "filter": "owned" }),
        json!({ "facet": "genre" }),
        json!({ "facet": "genre", "value": "Jazz" }),
        json!({ "order": "alpha" }),
        json!({ "and": [] }),
        json!({ "or": [{ "not": { "filter": "owned" } }] }),
    ];
    for value in expressions {
        let expression: PredicateExpr =
            serde_json::from_value(value.clone()).expect("predicate parses");
        assert_eq!(serde_json::to_value(&expression).expect("serialize"), value);
    }
}
