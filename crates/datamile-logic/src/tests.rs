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
use crate::{LogicManifest, SortKey, SortOrder, ViewParams};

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
    if let Some(index) = engine.types.get_mut(ALBUM)
        && let Some(uid) = index.id_to_uid.get("a").copied()
        && let Some(record) = index.entities.get_mut(&uid)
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

    let book = engine.types.get(BOOK).expect("book index");
    assert!(
        !book.filters_cache.contains_key("owned"),
        "an album-only filter must not index a book"
    );
    assert!(
        !book.shelves_cache.contains_key("recent"),
        "an album-only shelf must not index a book"
    );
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
