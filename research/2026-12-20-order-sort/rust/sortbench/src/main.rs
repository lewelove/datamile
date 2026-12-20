// Research harness: measures and hill-climbs the Rust sort path for Order keys.
//
// The final Order contract is the one in specs/logic-model/spec.md:
//   - a keyed hook tuple compares slot by slot, number < string < nil
//   - a shorter prefix sorts first
//   - equal hook tuples break by (media_type, id) natural order
//   - keyless entities form a tail after every keyed tuple, in identity order
//
// Every candidate returns the same sequence. The harness checks that against
// the current recursive SortKey path before it times anything.
//
//   cargo run --release --offline -- <library root> [flags]

use std::cmp::Ordering;
use std::collections::{HashMap, HashSet};
use std::hash::{BuildHasherDefault, Hasher};
use std::hint::black_box;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicIsize, AtomicU64, Ordering as AtomicOrdering};
use std::time::Instant;

use alphanumeric_sort::compare_str;
use anyhow::{Context, Result, bail};
use datamile_logic::SortKey;
use rayon::prelude::*;
use smallvec::SmallVec;

// ---------------------------------------------------------------------------
// Allocation counter. Timings include one relaxed atomic load per allocation,
// the same cost for every candidate. Counts and peak bytes are exact.
// ---------------------------------------------------------------------------

struct CountingAlloc;

static TRACK: AtomicBool = AtomicBool::new(false);
static ALLOCS: AtomicU64 = AtomicU64::new(0);
static DEALLOCS: AtomicU64 = AtomicU64::new(0);
static ALLOC_BYTES: AtomicU64 = AtomicU64::new(0);
static CURRENT: AtomicIsize = AtomicIsize::new(0);
static PEAK: AtomicIsize = AtomicIsize::new(0);

unsafe impl std::alloc::GlobalAlloc for CountingAlloc {
    unsafe fn alloc(&self, layout: std::alloc::Layout) -> *mut u8 {
        if TRACK.load(AtomicOrdering::Relaxed) {
            ALLOCS.fetch_add(1, AtomicOrdering::Relaxed);
            ALLOC_BYTES.fetch_add(layout.size() as u64, AtomicOrdering::Relaxed);
            let cur = CURRENT.fetch_add(layout.size() as isize, AtomicOrdering::Relaxed)
                + layout.size() as isize;
            PEAK.fetch_max(cur, AtomicOrdering::Relaxed);
        }
        unsafe { std::alloc::System.alloc(layout) }
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: std::alloc::Layout) {
        if TRACK.load(AtomicOrdering::Relaxed) {
            DEALLOCS.fetch_add(1, AtomicOrdering::Relaxed);
            CURRENT.fetch_sub(layout.size() as isize, AtomicOrdering::Relaxed);
        }
        unsafe { std::alloc::System.dealloc(ptr, layout) }
    }

    unsafe fn realloc(
        &self,
        ptr: *mut u8,
        layout: std::alloc::Layout,
        new_size: usize,
    ) -> *mut u8 {
        if TRACK.load(AtomicOrdering::Relaxed) {
            ALLOCS.fetch_add(1, AtomicOrdering::Relaxed);
            DEALLOCS.fetch_add(1, AtomicOrdering::Relaxed);
            ALLOC_BYTES.fetch_add(new_size as u64, AtomicOrdering::Relaxed);
            let delta = new_size as isize - layout.size() as isize;
            let cur = CURRENT.fetch_add(delta, AtomicOrdering::Relaxed) + delta;
            PEAK.fetch_max(cur, AtomicOrdering::Relaxed);
        }
        unsafe { std::alloc::System.realloc(ptr, layout, new_size) }
    }

    unsafe fn alloc_zeroed(&self, layout: std::alloc::Layout) -> *mut u8 {
        if TRACK.load(AtomicOrdering::Relaxed) {
            ALLOCS.fetch_add(1, AtomicOrdering::Relaxed);
            ALLOC_BYTES.fetch_add(layout.size() as u64, AtomicOrdering::Relaxed);
            let cur = CURRENT.fetch_add(layout.size() as isize, AtomicOrdering::Relaxed)
                + layout.size() as isize;
            PEAK.fetch_max(cur, AtomicOrdering::Relaxed);
        }
        unsafe { std::alloc::System.alloc_zeroed(layout) }
    }
}

#[global_allocator]
static ALLOCATOR: CountingAlloc = CountingAlloc;

// ---------------------------------------------------------------------------
// Fast hasher for candidate maps. The baseline keeps std HashMap.
// ---------------------------------------------------------------------------

#[derive(Default)]
struct FxHasher {
    hash: u64,
}

impl FxHasher {
    fn add(&mut self, word: u64) {
        self.hash = (self.hash.rotate_left(5) ^ word).wrapping_mul(0x517c_c1b7_2722_0a95);
    }
}

impl Hasher for FxHasher {
    fn finish(&self) -> u64 {
        self.hash
    }

    fn write(&mut self, bytes: &[u8]) {
        let mut chunks = bytes.chunks_exact(8);
        for chunk in &mut chunks {
            self.add(u64::from_le_bytes(chunk.try_into().unwrap()));
        }
        let rest = chunks.remainder();
        if !rest.is_empty() {
            let mut buf = [0u8; 8];
            buf[..rest.len()].copy_from_slice(rest);
            self.add(u64::from_le_bytes(buf));
        }
    }

    fn write_u32(&mut self, value: u32) {
        self.add(u64::from(value));
    }

    fn write_u64(&mut self, value: u64) {
        self.add(value);
    }

    fn write_usize(&mut self, value: usize) {
        self.add(value as u64);
    }
}

type FxMap<K, V> = HashMap<K, V, BuildHasherDefault<FxHasher>>;

// Exact alphanumeric_sort::compare_str semantics on ASCII bytes. The byte
// loop avoids the char iterator and skips the Unicode reversal, which cannot
// fire when both strings are ASCII.
fn compare_natural_ascii(a: &[u8], b: &[u8]) -> Ordering {
    let mut i = 0usize;
    let mut j = 0usize;
    let mut pre_answer = Ordering::Equal;
    loop {
        if i == a.len() {
            if j == b.len() {
                return pre_answer;
            }
            return Ordering::Less;
        }
        if j == b.len() {
            return Ordering::Greater;
        }
        let ca = a[i];
        let cb = b[j];
        if ca.is_ascii_digit() && cb.is_ascii_digit() {
            let mut sa = i;
            while sa < a.len() && a[sa] == b'0' {
                sa += 1;
            }
            let mut sb = j;
            while sb < b.len() && b[sb] == b'0' {
                sb += 1;
            }
            let mut ea = sa;
            while ea < a.len() && a[ea].is_ascii_digit() {
                ea += 1;
            }
            let mut eb = sb;
            while eb < b.len() && b[eb].is_ascii_digit() {
                eb += 1;
            }
            let ordering = (ea - sa)
                .cmp(&(eb - sb))
                .then_with(|| a[sa..ea].cmp(&b[sb..eb]));
            if ordering != Ordering::Equal {
                return ordering;
            }
            if pre_answer == Ordering::Equal {
                pre_answer = (sa - i).cmp(&(sb - j));
            }
            i = ea;
            j = eb;
        } else {
            let ordering = ca.cmp(&cb);
            if ordering == Ordering::Equal {
                i += 1;
                j += 1;
            } else {
                return ordering;
            }
        }
    }
}

fn compare_natural(a: &str, b: &str) -> Ordering {
    if a.is_ascii() && b.is_ascii() {
        compare_natural_ascii(a.as_bytes(), b.as_bytes())
    } else {
        compare_str(a, b)
    }
}

// Order-preserving byte key for ASCII strings. Byte compare of two keys equals
// alphanumeric_sort::compare_str for every ASCII pair. Non-ASCII strings stay on
// the compare_str path.
fn append_natural_key_ascii(s: &str, out: &mut Vec<u8>) {
    let bytes = s.as_bytes();
    let mut zeros_list: SmallVec<[u32; 8]> = SmallVec::new();
    let mut i = 0usize;
    while i < bytes.len() {
        let b = bytes[i];
        if b.is_ascii_digit() {
            let start = i;
            while i < bytes.len() && bytes[i] == b'0' {
                i += 1;
            }
            let zeros = (i - start) as u32;
            let sig_start = i;
            while i < bytes.len() && bytes[i].is_ascii_digit() {
                i += 1;
            }
            let sig_len = (i - sig_start) as u32;
            // 49 sits in the gap between non-digit bytes < '0' (+1 = 1..=48)
            // and non-digit bytes > '9' (+1 = 59..=128).
            out.push(49);
            out.extend_from_slice(&sig_len.to_be_bytes());
            out.extend_from_slice(&bytes[sig_start..i]);
            zeros_list.push(zeros);
        } else {
            out.push(b + 1);
            i += 1;
        }
    }
    out.push(0);
    for zeros in zeros_list {
        out.extend_from_slice(&zeros.to_be_bytes());
    }
}

fn natural_key_ascii(s: &str) -> Vec<u8> {
    let mut out = Vec::new();
    append_natural_key_ascii(s, &mut out);
    out
}

// ---------------------------------------------------------------------------
// Deterministic hash and real lock input.
// ---------------------------------------------------------------------------

fn hash64(mut x: u64) -> u64 {
    x = x.wrapping_add(0x9e37_79b9_7f4a_7c15);
    let mut z = x;
    z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
    z ^ (z >> 31)
}

#[derive(Clone, Debug)]
struct RealAlbum {
    id: String,
    title: String,
    artist: String,
    date: String,
    genre: String,
    duration_ms: f64,
    cover: String,
}

fn lock_files(root: &Path, out: &mut Vec<PathBuf>) {
    let Ok(entries) = std::fs::read_dir(root) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            lock_files(&path, out);
        } else if path
            .file_name()
            .is_some_and(|name| name == "album.lock.json")
        {
            out.push(path);
        }
    }
}

fn str_at(v: &serde_json::Value, path: &[&str]) -> Option<String> {
    let mut cur = v;
    for part in path {
        cur = cur.get(*part)?;
    }
    cur.as_str().map(ToString::to_string)
}

fn load_real_albums(root: &Path) -> Result<Vec<RealAlbum>> {
    let mut paths = Vec::new();
    lock_files(root, &mut paths);
    paths.sort();
    let mut albums = Vec::new();
    for path in paths {
        let text = std::fs::read_to_string(&path)
            .with_context(|| format!("read {}", path.display()))?;
        let v: serde_json::Value = serde_json::from_str(&text)
            .with_context(|| format!("parse {}", path.display()))?;
        let album = v.get("album").cloned().unwrap_or(serde_json::Value::Null);
        let id = str_at(&album, &["id"]).unwrap_or_else(|| "unknown".to_string());
        let title = str_at(&album, &["tags", "album"]).unwrap_or_default();
        let artist = str_at(&album, &["tags", "custom_albumartist"])
            .or_else(|| str_at(&album, &["tags", "albumartist"]))
            .unwrap_or_else(|| "Unknown Artist".to_string());
        let date = str_at(&album, &["tags", "date"]).unwrap_or_default();
        let genre = str_at(&album, &["tags", "genre"]).unwrap_or_default();
        let duration_ms = album
            .pointer("/objects/info/duration_milliseconds")
            .and_then(serde_json::Value::as_f64)
            .unwrap_or(0.0);
        let cover = album
            .pointer("/images/main/0/address")
            .and_then(serde_json::Value::as_str)
            .unwrap_or("")
            .to_string();
        albums.push(RealAlbum {
            id,
            title,
            artist,
            date,
            genre,
            duration_ms,
            cover,
        });
    }
    if albums.is_empty() {
        bail!("no album.lock.json found under {}", root.display());
    }
    Ok(albums)
}

fn unique_values(values: impl Iterator<Item = String>) -> Vec<String> {
    let mut set = HashSet::new();
    let mut out = Vec::new();
    for value in values {
        if !value.is_empty() && set.insert(value.clone()) {
            out.push(value);
        }
    }
    out
}

struct Pools {
    albums: Vec<RealAlbum>,
    artists_small: Vec<String>,
    titles_small: Vec<String>,
    dates_small: Vec<String>,
    genres_small: Vec<String>,
    covers_small: Vec<String>,
    artists_all: Vec<String>,
    titles_all: Vec<String>,
    dates_all: Vec<String>,
    genres_all: Vec<String>,
    covers_all: Vec<String>,
}

impl Pools {
    fn new(albums: Vec<RealAlbum>) -> Self {
        let artists_all = unique_values(albums.iter().map(|a| a.artist.clone()));
        let titles_all = unique_values(albums.iter().map(|a| a.title.clone()));
        let dates_all = unique_values(albums.iter().map(|a| a.date.clone()));
        let genres_all = unique_values(albums.iter().map(|a| a.genre.clone()));
        let covers_all = unique_values(albums.iter().map(|a| a.cover.clone()));
        let take = |v: &[String], n: usize| v.iter().take(n).cloned().collect::<Vec<_>>();
        Self {
            artists_small: take(&artists_all, 24),
            titles_small: take(&titles_all, 48),
            dates_small: take(&dates_all, 12),
            genres_small: take(&genres_all, 8),
            covers_small: take(&covers_all, 32),
            artists_all,
            titles_all,
            dates_all,
            genres_all,
            covers_all,
            albums,
        }
    }
}

// ---------------------------------------------------------------------------
// Scenario and dataset.
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum StringMode {
    Repeated,
    Mixed,
    Unique,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum KeylessMode {
    None,
    Half,
    Mostly,
}

#[derive(Clone, Debug)]
struct Scenario {
    name: &'static str,
    n: usize,
    slots: usize,
    orders: usize,
    strings: StringMode,
    keyless: KeylessMode,
}

impl Scenario {
    fn keyless_permille(&self) -> u64 {
        match self.keyless {
            KeylessMode::None => 0,
            KeylessMode::Half => 500,
            KeylessMode::Mostly => 900,
        }
    }
}

fn scenarios() -> Vec<Scenario> {
    vec![
        Scenario {
            name: "1k-3slot",
            n: 1_000,
            slots: 3,
            orders: 12,
            strings: StringMode::Mixed,
            keyless: KeylessMode::None,
        },
        Scenario {
            name: "10k-3slot",
            n: 10_000,
            slots: 3,
            orders: 12,
            strings: StringMode::Mixed,
            keyless: KeylessMode::None,
        },
        Scenario {
            name: "100k-3slot",
            n: 100_000,
            slots: 3,
            orders: 12,
            strings: StringMode::Mixed,
            keyless: KeylessMode::None,
        },
        Scenario {
            name: "100k-1slot",
            n: 100_000,
            slots: 1,
            orders: 12,
            strings: StringMode::Mixed,
            keyless: KeylessMode::None,
        },
        Scenario {
            name: "100k-5slot",
            n: 100_000,
            slots: 5,
            orders: 10,
            strings: StringMode::Mixed,
            keyless: KeylessMode::None,
        },
        Scenario {
            name: "100k-unique",
            n: 100_000,
            slots: 3,
            orders: 12,
            strings: StringMode::Unique,
            keyless: KeylessMode::None,
        },
        Scenario {
            name: "100k-repeated",
            n: 100_000,
            slots: 3,
            orders: 12,
            strings: StringMode::Repeated,
            keyless: KeylessMode::None,
        },
        Scenario {
            name: "100k-half-keyless",
            n: 100_000,
            slots: 3,
            orders: 12,
            strings: StringMode::Mixed,
            keyless: KeylessMode::Half,
        },
        Scenario {
            name: "100k-mostly-keyless",
            n: 100_000,
            slots: 3,
            orders: 12,
            strings: StringMode::Mixed,
            keyless: KeylessMode::Mostly,
        },
        Scenario {
            name: "100k-20orders",
            n: 100_000,
            slots: 3,
            orders: 20,
            strings: StringMode::Mixed,
            keyless: KeylessMode::None,
        },
        Scenario {
            name: "1k-1slot",
            n: 1_000,
            slots: 1,
            orders: 12,
            strings: StringMode::Mixed,
            keyless: KeylessMode::None,
        },
        Scenario {
            name: "10k-1slot",
            n: 10_000,
            slots: 1,
            orders: 12,
            strings: StringMode::Mixed,
            keyless: KeylessMode::None,
        },
        Scenario {
            name: "1k-5slot",
            n: 1_000,
            slots: 5,
            orders: 10,
            strings: StringMode::Mixed,
            keyless: KeylessMode::None,
        },
        Scenario {
            name: "10k-5slot",
            n: 10_000,
            slots: 5,
            orders: 10,
            strings: StringMode::Mixed,
            keyless: KeylessMode::None,
        },
        Scenario {
            name: "10k-unique",
            n: 10_000,
            slots: 3,
            orders: 12,
            strings: StringMode::Unique,
            keyless: KeylessMode::None,
        },
        Scenario {
            name: "10k-repeated",
            n: 10_000,
            slots: 3,
            orders: 12,
            strings: StringMode::Repeated,
            keyless: KeylessMode::None,
        },
        Scenario {
            name: "10k-half-keyless",
            n: 10_000,
            slots: 3,
            orders: 12,
            strings: StringMode::Mixed,
            keyless: KeylessMode::Half,
        },
        Scenario {
            name: "10k-mostly-keyless",
            n: 10_000,
            slots: 3,
            orders: 12,
            strings: StringMode::Mixed,
            keyless: KeylessMode::Mostly,
        },
        Scenario {
            name: "10k-20orders",
            n: 10_000,
            slots: 3,
            orders: 20,
            strings: StringMode::Mixed,
            keyless: KeylessMode::None,
        },
    ]
}

#[derive(Clone, Debug)]
enum RawSlot {
    Num(f64),
    Str(String),
    Nil,
}

#[derive(Clone, Debug)]
struct RawKey {
    slots: Vec<RawSlot>,
}

impl RawKey {
    fn is_keyless(&self) -> bool {
        self.slots.is_empty()
            || self.slots.iter().all(|slot| matches!(slot, RawSlot::Nil))
    }
}

struct Dataset {
    n: usize,
    orders: usize,
    ids: Vec<String>,
    // [order][uid]
    order_keys: Vec<Vec<RawKey>>,
    identity_order: Vec<u32>,
    identity_rank: Vec<u32>,
}

impl Dataset {
    fn generate(pools: &Pools, scenario: &Scenario) -> Self {
        let n = scenario.n;
        let orders = scenario.orders;
        let slots = scenario.slots;

        // IDs carry natural digits so the identity tie-break does real work.
        let mut ids = Vec::with_capacity(n);
        for uid in 0..n {
            let album = &pools.albums
                [(hash64(uid as u64 * 0x51ed) as usize) % pools.albums.len()];
            ids.push(format!("{} [{:05}]", album.id, uid));
        }

        let mut order_keys = Vec::with_capacity(orders);
        for order in 0..orders {
            let mut keys = Vec::with_capacity(n);
            for uid in 0..n {
                let album_idx = (hash64(uid as u64 * 0x9e37 + order as u64 * 0x1234)
                    as usize)
                    % pools.albums.len();
                let album = &pools.albums[album_idx];
                let keyless_roll = hash64(uid as u64 * 31 + order as u64 * 17) % 1000;
                if keyless_roll < scenario.keyless_permille() {
                    let all_nil = hash64(uid as u64 + order as u64 * 99) & 1 == 0;
                    if all_nil {
                        let len =
                            1 + (hash64(uid as u64 * 7 + order as u64) as usize % slots);
                        keys.push(RawKey {
                            slots: vec![RawSlot::Nil; len],
                        });
                    } else {
                        keys.push(RawKey { slots: Vec::new() });
                    }
                    continue;
                }

                let mut len = slots;
                if slots > 1 {
                    let trunc_roll = hash64(uid as u64 * 13 + order as u64 * 5) % 100;
                    if trunc_roll < 12 {
                        len = 1
                            + (hash64(uid as u64 * 3 + order as u64 * 11) as usize
                                % (slots - 1));
                    }
                }

                let mut raw_slots = Vec::with_capacity(len);
                for slot in 0..len {
                    let slot_seed = hash64(
                        uid as u64 * 0xabcd + order as u64 * 0x77 + slot as u64 * 0x13,
                    );
                    // 4% of slots inside the tuple are nil.
                    if slot_seed % 100 < 4 && !(len == 1) {
                        raw_slots.push(RawSlot::Nil);
                        continue;
                    }
                    let kind_sel = (order * 7 + slot * 3) % 5;
                    if kind_sel == 3 {
                        let value = number_value(
                            pools,
                            album,
                            uid,
                            order,
                            slot,
                            scenario.strings,
                        );
                        raw_slots.push(RawSlot::Num(value));
                    } else {
                        let value = string_value(
                            pools,
                            album,
                            uid,
                            order,
                            slot,
                            scenario.strings,
                        );
                        raw_slots.push(RawSlot::Str(value));
                    }
                }
                if raw_slots.iter().all(|s| matches!(s, RawSlot::Nil)) {
                    // Keep the entity keyed.
                    let value =
                        string_value(pools, album, uid, order, 0, scenario.strings);
                    raw_slots[0] = RawSlot::Str(value);
                }
                keys.push(RawKey { slots: raw_slots });
            }
            order_keys.push(keys);
        }

        let mut identity_order: Vec<u32> = (0..n as u32).collect();
        identity_order
            .sort_unstable_by(|&a, &b| compare_str(&ids[a as usize], &ids[b as usize]));
        let mut identity_rank = vec![0u32; n];
        for (rank, &uid) in identity_order.iter().enumerate() {
            identity_rank[uid as usize] = rank as u32;
        }

        Self {
            n,
            orders,
            ids,
            order_keys,
            identity_order,
            identity_rank,
        }
    }
}

fn pick_string<'a>(
    pools: &'a Pools,
    mode: StringMode,
    which: usize,
    seed: u64,
) -> &'a str {
    let (small, all): (&[String], &[String]) = match which % 5 {
        0 => (&pools.artists_small, &pools.artists_all),
        1 => (&pools.titles_small, &pools.titles_all),
        2 => (&pools.dates_small, &pools.dates_all),
        3 => (&pools.genres_small, &pools.genres_all),
        _ => (&pools.covers_small, &pools.covers_all),
    };
    let pool = match mode {
        StringMode::Repeated => small,
        StringMode::Mixed | StringMode::Unique => all,
    };
    if pool.is_empty() {
        return "Unknown";
    }
    &pool[(hash64(seed) as usize) % pool.len()]
}

fn string_value(
    pools: &Pools,
    album: &RealAlbum,
    uid: usize,
    order: usize,
    slot: usize,
    mode: StringMode,
) -> String {
    let seed = hash64(uid as u64 * 0x12345 + order as u64 * 0x678 + slot as u64 * 0x9ab);
    let which = (order + slot) % 5;
    let base = match which {
        0 => album.artist.as_str(),
        1 => album.title.as_str(),
        2 => album.date.as_str(),
        3 => album.genre.as_str(),
        _ => album.cover.as_str(),
    };
    let picked = if mode == StringMode::Repeated {
        pick_string(pools, mode, which, seed)
    } else {
        // Mixed mode keeps the real album fields, so album titles repeat with
        // their base album and artists and years repeat a lot.
        if base.is_empty() {
            pick_string(pools, mode, which, seed)
        } else {
            base
        }
    };
    match mode {
        StringMode::Repeated => picked.to_string(),
        StringMode::Mixed => {
            if which == 1 || which == 4 {
                format!("{picked} #{uid:06}")
            } else {
                picked.to_string()
            }
        }
        StringMode::Unique => format!("{picked} #{uid:06}"),
    }
}

fn number_value(
    _pools: &Pools,
    album: &RealAlbum,
    uid: usize,
    order: usize,
    slot: usize,
    mode: StringMode,
) -> f64 {
    let seed = hash64(uid as u64 * 0x2222 + order as u64 * 0x333 + slot as u64 * 0x444);
    let year = album
        .date
        .get(0..4)
        .and_then(|s| s.parse::<f64>().ok())
        .unwrap_or(1990.0);
    match mode {
        StringMode::Repeated => {
            let vals = [year, (album.duration_ms / 100_000.0).round(), 0.0, 1.0, 2.0];
            vals[(hash64(seed) as usize) % vals.len()]
        }
        StringMode::Mixed => match (order + slot) % 3 {
            0 => year,
            1 => album.duration_ms,
            _ => (hash64(seed) % 1000) as f64,
        },
        StringMode::Unique => match (order + slot) % 3 {
            0 => year + uid as f64 / 1_000_000.0,
            1 => album.duration_ms + uid as f64,
            _ => (hash64(seed) % 1_000_000) as f64 + uid as f64 / 1000.0,
        },
    }
    .max(-1.0e12)
}

// ---------------------------------------------------------------------------
// Baseline: current recursive SortKey path from cache.rs and sort.rs.
// ---------------------------------------------------------------------------

struct BaselineSource {
    evaluated: HashMap<u32, HashMap<String, SortKey>>,
    ids: HashMap<u32, String>,
}

impl BaselineSource {
    fn build(ds: &Dataset) -> Self {
        let order_ids: Vec<String> =
            (0..ds.orders).map(|o| format!("order{o}")).collect();
        let mut evaluated = HashMap::with_capacity(ds.n);
        let mut ids = HashMap::with_capacity(ds.n);
        for uid in 0..ds.n {
            ids.insert(uid as u32, ds.ids[uid].clone());
            let mut orders = HashMap::with_capacity(ds.orders);
            for (o, order_id) in order_ids.iter().enumerate() {
                let raw = &ds.order_keys[o][uid];
                let key = if raw.is_keyless() {
                    SortKey::Null
                } else {
                    SortKey::Tuple(
                        raw.slots
                            .iter()
                            .map(|slot| match slot {
                                RawSlot::Num(v) => {
                                    if v.fract() == 0.0
                                        && *v >= i64::MIN as f64
                                        && *v <= i64::MAX as f64
                                    {
                                        SortKey::Number(*v as i64)
                                    } else {
                                        SortKey::Float(*v)
                                    }
                                }
                                RawSlot::Str(s) => SortKey::String(s.clone()),
                                RawSlot::Nil => SortKey::Null,
                            })
                            .collect(),
                    )
                };
                orders.insert(order_id.clone(), key);
            }
            evaluated.insert(uid as u32, orders);
        }
        Self { evaluated, ids }
    }

    fn sort_key_for(&self, uid: u32, order_id: &str) -> SortKey {
        let Some(orders) = self.evaluated.get(&uid) else {
            return SortKey::Null;
        };
        orders.get(order_id).cloned().unwrap_or(SortKey::Null)
    }

    fn entity_id(&self, uid: u32) -> &str {
        self.ids.get(&uid).map_or("", String::as_str)
    }

    fn run(&self, ds: &Dataset) -> OrdersResult {
        let order_ids: Vec<String> =
            (0..ds.orders).map(|o| format!("order{o}")).collect();
        let mut out = Vec::with_capacity(ds.orders);
        let mut build_ns = 0u64;
        let mut sort_ns = 0u64;
        for order_id in &order_ids {
            let t = Instant::now();
            let mut pairs: Vec<(u32, SortKey)> = self
                .evaluated
                .keys()
                .map(|&uid| (uid, self.sort_key_for(uid, order_id)))
                .collect();
            build_ns += t.elapsed().as_nanos() as u64;
            let t = Instant::now();
            pairs.sort_by(|a, b| {
                a.1.cmp(&b.1)
                    .then_with(|| compare_str(self.entity_id(a.0), self.entity_id(b.0)))
            });
            let sorted: Vec<u32> = pairs.into_iter().map(|(uid, _)| uid).collect();
            sort_ns += t.elapsed().as_nanos() as u64;
            out.push(sorted);
        }
        OrdersResult {
            orders: out,
            build_ns,
            sort_ns,
        }
    }
}

// ---------------------------------------------------------------------------
// Shared candidate types and comparators.
// ---------------------------------------------------------------------------

struct OrdersResult {
    orders: Vec<Vec<u32>>,
    build_ns: u64,
    sort_ns: u64,
}

type CandFn = fn(&Dataset) -> OrdersResult;

#[derive(Clone, Copy)]
enum SlotRef<'a> {
    Num(f64),
    Str(&'a str),
    Nil,
}

impl SlotRef<'_> {
    const fn kind_rank(self) -> u8 {
        match self {
            Self::Num(_) => 0,
            Self::Str(_) => 1,
            Self::Nil => 2,
        }
    }
}

fn cmp_slot_ref(a: SlotRef<'_>, b: SlotRef<'_>) -> Ordering {
    match (a, b) {
        (SlotRef::Num(x), SlotRef::Num(y)) => x.total_cmp(&y),
        (SlotRef::Str(x), SlotRef::Str(y)) => compare_natural(x, y),
        _ => a.kind_rank().cmp(&b.kind_rank()),
    }
}

fn cmp_slot_refs(a: &[SlotRef<'_>], b: &[SlotRef<'_>]) -> Ordering {
    for (left, right) in a.iter().zip(b.iter()) {
        let ordering = cmp_slot_ref(*left, *right);
        if ordering != Ordering::Equal {
            return ordering;
        }
    }
    a.len().cmp(&b.len())
}

fn raw_slot_ref(slot: &RawSlot) -> SlotRef<'_> {
    match slot {
        RawSlot::Num(v) => SlotRef::Num(*v),
        RawSlot::Str(s) => SlotRef::Str(s.as_str()),
        RawSlot::Nil => SlotRef::Nil,
    }
}

fn to_slot_refs_vec(raw: &RawKey) -> Vec<SlotRef<'_>> {
    raw.slots.iter().map(raw_slot_ref).collect()
}

// ---------------------------------------------------------------------------
// Candidate 1: flat Vec of borrowed slots, identity rank, unstable sort.
// ---------------------------------------------------------------------------

struct EntryVec<'a> {
    slots: Vec<SlotRef<'a>>,
    rank: u32,
    uid: u32,
}

fn cand_flat_vec(ds: &Dataset) -> OrdersResult {
    let mut out = Vec::with_capacity(ds.orders);
    let mut build_ns = 0u64;
    let mut sort_ns = 0u64;
    for order in 0..ds.orders {
        let t = Instant::now();
        let mut keyed: Vec<EntryVec<'_>> = Vec::new();
        let mut keyless: Vec<u32> = Vec::new();
        for (rank, &uid) in ds.identity_order.iter().enumerate() {
            let raw = &ds.order_keys[order][uid as usize];
            if raw.is_keyless() {
                keyless.push(uid);
            } else {
                keyed.push(EntryVec {
                    slots: to_slot_refs_vec(raw),
                    rank: rank as u32,
                    uid,
                });
            }
        }
        build_ns += t.elapsed().as_nanos() as u64;
        let t = Instant::now();
        keyed.sort_unstable_by(|a, b| {
            cmp_slot_refs(&a.slots, &b.slots).then_with(|| a.rank.cmp(&b.rank))
        });
        let mut sorted: Vec<u32> = Vec::with_capacity(ds.n);
        sorted.extend(keyed.into_iter().map(|entry| entry.uid));
        sorted.extend(keyless);
        sort_ns += t.elapsed().as_nanos() as u64;
        out.push(sorted);
    }
    OrdersResult {
        orders: out,
        build_ns,
        sort_ns,
    }
}

// ---------------------------------------------------------------------------
// Candidate 2/3: flat SmallVec borrowed slots, unstable sort, identity rank.
// ---------------------------------------------------------------------------

macro_rules! smallvec_candidate {
    ($entry:ident, $func:ident, $cap:expr) => {
        struct $entry<'a> {
            slots: SmallVec<[SlotRef<'a>; $cap]>,
            rank: u32,
            uid: u32,
        }

        fn $func(ds: &Dataset) -> OrdersResult {
            let mut out = Vec::with_capacity(ds.orders);
            let mut build_ns = 0u64;
            let mut sort_ns = 0u64;
            for order in 0..ds.orders {
                let t = Instant::now();
                let mut keyed: Vec<$entry<'_>> = Vec::new();
                let mut keyless: Vec<u32> = Vec::new();
                for (rank, &uid) in ds.identity_order.iter().enumerate() {
                    let raw = &ds.order_keys[order][uid as usize];
                    if raw.is_keyless() {
                        keyless.push(uid);
                    } else {
                        let slots: SmallVec<[SlotRef<'_>; $cap]> =
                            raw.slots.iter().map(raw_slot_ref).collect();
                        keyed.push($entry {
                            slots,
                            rank: rank as u32,
                            uid,
                        });
                    }
                }
                build_ns += t.elapsed().as_nanos() as u64;
                let t = Instant::now();
                keyed.sort_unstable_by(|a, b| {
                    cmp_slot_refs(&a.slots, &b.slots).then_with(|| a.rank.cmp(&b.rank))
                });
                let mut sorted: Vec<u32> = Vec::with_capacity(ds.n);
                sorted.extend(keyed.into_iter().map(|entry| entry.uid));
                sorted.extend(keyless);
                sort_ns += t.elapsed().as_nanos() as u64;
                out.push(sorted);
            }
            OrdersResult {
                orders: out,
                build_ns,
                sort_ns,
            }
        }
    };
}

smallvec_candidate!(EntrySmall3, cand_smallvec3, 3);
smallvec_candidate!(EntrySmall5, cand_smallvec5, 5);

// ---------------------------------------------------------------------------
// Candidate 4: sort indices instead of moving the entries.
// ---------------------------------------------------------------------------

fn cand_smallvec_index(ds: &Dataset) -> OrdersResult {
    let mut out = Vec::with_capacity(ds.orders);
    let mut build_ns = 0u64;
    let mut sort_ns = 0u64;
    for order in 0..ds.orders {
        let t = Instant::now();
        let mut keyed: Vec<EntrySmall5<'_>> = Vec::new();
        let mut uids: Vec<u32> = Vec::new();
        let mut keyless: Vec<u32> = Vec::new();
        for (rank, &uid) in ds.identity_order.iter().enumerate() {
            let raw = &ds.order_keys[order][uid as usize];
            if raw.is_keyless() {
                keyless.push(uid);
            } else {
                let slots: SmallVec<[SlotRef<'_>; 5]> =
                    raw.slots.iter().map(raw_slot_ref).collect();
                keyed.push(EntrySmall5 {
                    slots,
                    rank: rank as u32,
                    uid,
                });
                uids.push(uid);
            }
        }
        let mut indices: Vec<u32> = (0..keyed.len() as u32).collect();
        build_ns += t.elapsed().as_nanos() as u64;
        let t = Instant::now();
        // The keyed entries are already in identity rank order, so index order
        // is identity order for equal hook tuples.
        indices.sort_unstable_by(|&a, &b| {
            let ea = &keyed[a as usize];
            let eb = &keyed[b as usize];
            cmp_slot_refs(&ea.slots, &eb.slots).then_with(|| a.cmp(&b))
        });
        let mut sorted: Vec<u32> = Vec::with_capacity(ds.n);
        sorted.extend(indices.into_iter().map(|i| uids[i as usize]));
        sorted.extend(keyless);
        sort_ns += t.elapsed().as_nanos() as u64;
        out.push(sorted);
    }
    OrdersResult {
        orders: out,
        build_ns,
        sort_ns,
    }
}

// ---------------------------------------------------------------------------
// Candidate 5: ablation, identity tie-break by natural id compare.
// ---------------------------------------------------------------------------

fn cand_id_string(ds: &Dataset) -> OrdersResult {
    let mut out = Vec::with_capacity(ds.orders);
    let mut build_ns = 0u64;
    let mut sort_ns = 0u64;
    for order in 0..ds.orders {
        let t = Instant::now();
        let mut keyed: Vec<EntrySmall5<'_>> = Vec::new();
        let mut keyless: Vec<u32> = Vec::new();
        for &uid in &ds.identity_order {
            let raw = &ds.order_keys[order][uid as usize];
            if raw.is_keyless() {
                keyless.push(uid);
            } else {
                let slots: SmallVec<[SlotRef<'_>; 5]> =
                    raw.slots.iter().map(raw_slot_ref).collect();
                keyed.push(EntrySmall5 {
                    slots,
                    rank: uid,
                    uid,
                });
            }
        }
        build_ns += t.elapsed().as_nanos() as u64;
        let t = Instant::now();
        keyed.sort_unstable_by(|a, b| {
            cmp_slot_refs(&a.slots, &b.slots).then_with(|| {
                compare_natural(&ds.ids[a.uid as usize], &ds.ids[b.uid as usize])
            })
        });
        let mut sorted: Vec<u32> = Vec::with_capacity(ds.n);
        sorted.extend(keyed.into_iter().map(|entry| entry.uid));
        sorted.extend(keyless);
        sort_ns += t.elapsed().as_nanos() as u64;
        out.push(sorted);
    }
    OrdersResult {
        orders: out,
        build_ns,
        sort_ns,
    }
}

// ---------------------------------------------------------------------------
// Candidate 6/7: per-order string interning to dense u32 ranks.
// ---------------------------------------------------------------------------

#[derive(Clone, Copy)]
enum SlotRank {
    Num(f64),
    Str(u32),
    Nil,
}

impl SlotRank {
    const fn kind_rank(self) -> u8 {
        match self {
            Self::Num(_) => 0,
            Self::Str(_) => 1,
            Self::Nil => 2,
        }
    }
}

fn cmp_slot_rank(a: SlotRank, b: SlotRank) -> Ordering {
    match (a, b) {
        (SlotRank::Num(x), SlotRank::Num(y)) => x.total_cmp(&y),
        (SlotRank::Str(x), SlotRank::Str(y)) => x.cmp(&y),
        _ => a.kind_rank().cmp(&b.kind_rank()),
    }
}

fn cmp_slot_ranks(a: &[SlotRank], b: &[SlotRank]) -> Ordering {
    for (left, right) in a.iter().zip(b.iter()) {
        let ordering = cmp_slot_rank(*left, *right);
        if ordering != Ordering::Equal {
            return ordering;
        }
    }
    a.len().cmp(&b.len())
}

fn rank_strings_compare<'a>(values: &mut Vec<&'a str>) -> HashMap<&'a str, u32> {
    values.sort_unstable_by(|a, b| compare_natural(a, b));
    values.dedup();
    let mut map = HashMap::with_capacity(values.len());
    for (i, &s) in values.iter().enumerate() {
        map.insert(s, i as u32);
    }
    map
}

fn rank_strings_natkey<'a>(values: &mut Vec<&'a str>) -> HashMap<&'a str, u32> {
    let mut keyed: Vec<(Vec<NatToken<'a>>, &'a str)> =
        values.iter().map(|&s| (tokenize_nat(s), s)).collect();
    keyed.sort_unstable_by(|a, b| cmp_nat_tokens(&a.0, &b.0));
    keyed.dedup_by(|a, b| cmp_nat_tokens(&a.0, &b.0) == Ordering::Equal);
    let mut map = HashMap::with_capacity(keyed.len());
    for (i, (_, s)) in keyed.into_iter().enumerate() {
        map.insert(s, i as u32);
    }
    map
}

struct EntryRank {
    slots: SmallVec<[SlotRank; 5]>,
    rank: u32,
    uid: u32,
}

fn cand_intern(ds: &Dataset, use_natkey: bool) -> OrdersResult {
    let mut out = Vec::with_capacity(ds.orders);
    let mut build_ns = 0u64;
    let mut sort_ns = 0u64;
    for order in 0..ds.orders {
        let t = Instant::now();
        let mut strings: Vec<&str> = Vec::new();
        for &uid in &ds.identity_order {
            let raw = &ds.order_keys[order][uid as usize];
            if raw.is_keyless() {
                continue;
            }
            for slot in &raw.slots {
                if let RawSlot::Str(s) = slot {
                    strings.push(s.as_str());
                }
            }
        }
        let string_ranks = if use_natkey {
            rank_strings_natkey(&mut strings)
        } else {
            rank_strings_compare(&mut strings)
        };

        let mut keyed: Vec<EntryRank> = Vec::new();
        let mut keyless: Vec<u32> = Vec::new();
        for (rank, &uid) in ds.identity_order.iter().enumerate() {
            let raw = &ds.order_keys[order][uid as usize];
            if raw.is_keyless() {
                keyless.push(uid);
                continue;
            }
            let slots: SmallVec<[SlotRank; 5]> = raw
                .slots
                .iter()
                .map(|slot| match slot {
                    RawSlot::Num(v) => SlotRank::Num(*v),
                    RawSlot::Str(s) => SlotRank::Str(string_ranks[s.as_str()]),
                    RawSlot::Nil => SlotRank::Nil,
                })
                .collect();
            keyed.push(EntryRank {
                slots,
                rank: rank as u32,
                uid,
            });
        }
        build_ns += t.elapsed().as_nanos() as u64;
        let t = Instant::now();
        keyed.sort_unstable_by(|a, b| {
            cmp_slot_ranks(a.slots.as_slice(), b.slots.as_slice())
                .then_with(|| a.rank.cmp(&b.rank))
        });
        let mut sorted: Vec<u32> = Vec::with_capacity(ds.n);
        sorted.extend(keyed.into_iter().map(|entry| entry.uid));
        sorted.extend(keyless);
        sort_ns += t.elapsed().as_nanos() as u64;
        out.push(sorted);
    }
    OrdersResult {
        orders: out,
        build_ns,
        sort_ns,
    }
}

fn cand_intern_compare(ds: &Dataset) -> OrdersResult {
    cand_intern(ds, false)
}

fn cand_intern_natkey(ds: &Dataset) -> OrdersResult {
    cand_intern(ds, true)
}

// ---------------------------------------------------------------------------
// Candidate 8: per-order dense slot codes in fixed [u32; 5], unstable sort.
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, Default)]
struct PackedEntry {
    slots: [u32; 5],
    rank: u32,
}

fn build_packed(
    ds: &Dataset,
    order: usize,
    use_natkey: bool,
) -> (Vec<PackedEntry>, Vec<u32>) {
    let slot_count = 5;
    let mut slot_maps: Vec<(HashMap<u64, u32>, HashMap<&str, u32>, u32)> =
        Vec::with_capacity(slot_count);
    for slot_idx in 0..slot_count {
        let mut numbers: Vec<f64> = Vec::new();
        let mut strings: Vec<&str> = Vec::new();
        for &uid in &ds.identity_order {
            let raw = &ds.order_keys[order][uid as usize];
            if raw.is_keyless() || slot_idx >= raw.slots.len() {
                continue;
            }
            match &raw.slots[slot_idx] {
                RawSlot::Num(v) => numbers.push(*v),
                RawSlot::Str(s) => strings.push(s.as_str()),
                RawSlot::Nil => {}
            }
        }
        numbers.sort_unstable_by(|a, b| a.total_cmp(b));
        numbers.dedup_by(|a, b| a.total_cmp(b) == Ordering::Equal);
        let mut num_map = HashMap::with_capacity(numbers.len());
        for (i, &v) in numbers.iter().enumerate() {
            num_map.insert(v.to_bits(), 1 + i as u32);
        }
        let mut str_map = if use_natkey {
            rank_strings_natkey(&mut strings)
        } else {
            rank_strings_compare(&mut strings)
        };
        let str_offset = 1 + numbers.len() as u32;
        for value in str_map.values_mut() {
            *value += str_offset;
        }
        let nil_code = str_offset + str_map.len() as u32;
        slot_maps.push((num_map, str_map, nil_code));
    }

    let mut keyed = Vec::with_capacity(ds.n);
    let mut keyless = Vec::new();
    for (rank, &uid) in ds.identity_order.iter().enumerate() {
        let raw = &ds.order_keys[order][uid as usize];
        if raw.is_keyless() {
            keyless.push(uid);
            continue;
        }
        let mut slots = [0u32; 5];
        for (slot_idx, slot) in raw.slots.iter().enumerate().take(slot_count) {
            let (num_map, str_map, nil_code) = &slot_maps[slot_idx];
            slots[slot_idx] = match slot {
                RawSlot::Num(v) => *num_map.get(&v.to_bits()).unwrap_or(&1),
                RawSlot::Str(s) => *str_map.get(s.as_str()).unwrap_or(nil_code),
                RawSlot::Nil => *nil_code,
            };
        }
        keyed.push(PackedEntry {
            slots,
            rank: rank as u32,
        });
    }
    (keyed, keyless)
}

fn packed_output(
    ds: &Dataset,
    mut keyed: Vec<PackedEntry>,
    keyless: Vec<u32>,
) -> Vec<u32> {
    let mut sorted: Vec<u32> = Vec::with_capacity(ds.n);
    sorted.extend(
        keyed
            .drain(..)
            .map(|entry| ds.identity_order[entry.rank as usize]),
    );
    sorted.extend(keyless);
    sorted
}

fn cand_packed(ds: &Dataset) -> OrdersResult {
    let mut out = Vec::with_capacity(ds.orders);
    let mut build_ns = 0u64;
    let mut sort_ns = 0u64;
    for order in 0..ds.orders {
        let t = Instant::now();
        let (mut keyed, keyless) = build_packed(ds, order, false);
        build_ns += t.elapsed().as_nanos() as u64;
        let t = Instant::now();
        keyed.sort_unstable_by(|a, b| {
            a.slots.cmp(&b.slots).then_with(|| a.rank.cmp(&b.rank))
        });
        let sorted = packed_output(ds, keyed, keyless);
        sort_ns += t.elapsed().as_nanos() as u64;
        out.push(sorted);
    }
    OrdersResult {
        orders: out,
        build_ns,
        sort_ns,
    }
}

fn cand_packed_natkey(ds: &Dataset) -> OrdersResult {
    let mut out = Vec::with_capacity(ds.orders);
    let mut build_ns = 0u64;
    let mut sort_ns = 0u64;
    for order in 0..ds.orders {
        let t = Instant::now();
        let (mut keyed, keyless) = build_packed(ds, order, true);
        build_ns += t.elapsed().as_nanos() as u64;
        let t = Instant::now();
        keyed.sort_unstable_by(|a, b| {
            a.slots.cmp(&b.slots).then_with(|| a.rank.cmp(&b.rank))
        });
        let sorted = packed_output(ds, keyed, keyless);
        sort_ns += t.elapsed().as_nanos() as u64;
        out.push(sorted);
    }
    OrdersResult {
        orders: out,
        build_ns,
        sort_ns,
    }
}

// ---------------------------------------------------------------------------
// Candidate 9: LSD radix sort over the packed slot words.
// ---------------------------------------------------------------------------

fn radix_sort_packed(
    mut entries: Vec<PackedEntry>,
    slot_count: usize,
) -> Vec<PackedEntry> {
    if entries.len() <= 1 {
        return entries;
    }
    let len = entries.len();
    let mut scratch: Vec<PackedEntry> = vec![PackedEntry::default(); len];
    for field in (0..slot_count.min(5)).rev() {
        for byte in 0..4 {
            let shift = byte * 8;
            let mut counts = [0usize; 256];
            for entry in &entries {
                let digit = ((entry.slots[field] >> shift) & 0xff) as usize;
                counts[digit] += 1;
            }
            let nonzero = counts.iter().filter(|&&c| c > 0).count();
            if nonzero <= 1 {
                continue;
            }
            let mut positions = [0usize; 256];
            let mut total = 0usize;
            for i in 0..256 {
                positions[i] = total;
                total += counts[i];
            }
            for entry in &entries {
                let digit = ((entry.slots[field] >> shift) & 0xff) as usize;
                scratch[positions[digit]] = *entry;
                positions[digit] += 1;
            }
            std::mem::swap(&mut entries, &mut scratch);
        }
    }
    entries
}

fn cand_radix(ds: &Dataset) -> OrdersResult {
    let mut out = Vec::with_capacity(ds.orders);
    let mut build_ns = 0u64;
    let mut sort_ns = 0u64;
    let slot_count = ds
        .order_keys
        .first()
        .and_then(|keys| keys.iter().map(|k| k.slots.len()).max())
        .unwrap_or(0);
    for order in 0..ds.orders {
        let t = Instant::now();
        let (keyed, keyless) = build_packed(ds, order, false);
        build_ns += t.elapsed().as_nanos() as u64;
        let t = Instant::now();
        let sorted_entries = radix_sort_packed(keyed, slot_count);
        let sorted = packed_output(ds, sorted_entries, keyless);
        sort_ns += t.elapsed().as_nanos() as u64;
        out.push(sorted);
    }
    OrdersResult {
        orders: out,
        build_ns,
        sort_ns,
    }
}

// ---------------------------------------------------------------------------
// Candidate 10: hybrid interning. Low-cardinality string slots become u32
// ranks; high-cardinality slots stay borrowed &str and compare naturally.
// ---------------------------------------------------------------------------

#[derive(Clone, Copy)]
enum HybridSlot<'a> {
    Num(f64),
    Rank(u32),
    Str(&'a str),
    Nil,
}

impl HybridSlot<'_> {
    const fn kind_rank(self) -> u8 {
        match self {
            Self::Num(_) => 0,
            Self::Rank(_) | Self::Str(_) => 1,
            Self::Nil => 2,
        }
    }
}

fn cmp_hybrid_slot(a: HybridSlot<'_>, b: HybridSlot<'_>) -> Ordering {
    match (a, b) {
        (HybridSlot::Num(x), HybridSlot::Num(y)) => x.total_cmp(&y),
        (HybridSlot::Rank(x), HybridSlot::Rank(y)) => x.cmp(&y),
        (HybridSlot::Str(x), HybridSlot::Str(y)) => compare_natural(x, y),
        _ => a.kind_rank().cmp(&b.kind_rank()),
    }
}

fn cmp_hybrid_slots(a: &[HybridSlot<'_>], b: &[HybridSlot<'_>]) -> Ordering {
    for (left, right) in a.iter().zip(b.iter()) {
        let ordering = cmp_hybrid_slot(*left, *right);
        if ordering != Ordering::Equal {
            return ordering;
        }
    }
    a.len().cmp(&b.len())
}

struct HybridEntry<'a> {
    slots: SmallVec<[HybridSlot<'a>; 5]>,
    rank: u32,
    uid: u32,
}

fn cand_hybrid(ds: &Dataset, threshold: usize) -> OrdersResult {
    let mut out = Vec::with_capacity(ds.orders);
    let mut build_ns = 0u64;
    let mut sort_ns = 0u64;
    for order in 0..ds.orders {
        let t = Instant::now();
        // Scan all slots in one pass. A slot that passes the threshold stops
        // collecting immediately and stays a direct string compare.
        let mut maps: Vec<Option<FxMap<&str, u32>>> =
            (0..5).map(|_| Some(FxMap::default())).collect();
        for &uid in &ds.identity_order {
            let raw = &ds.order_keys[order][uid as usize];
            if raw.is_keyless() {
                continue;
            }
            for (slot_idx, slot) in raw.slots.iter().enumerate().take(5) {
                if maps[slot_idx].is_none() {
                    continue;
                }
                if let RawSlot::Str(s) = slot {
                    let s = s.as_str();
                    let mut exceed = false;
                    {
                        let map = maps[slot_idx].as_mut().unwrap();
                        if !map.contains_key(s) {
                            if map.len() >= threshold {
                                exceed = true;
                            } else {
                                map.insert(s, 0);
                            }
                        }
                    }
                    if exceed {
                        maps[slot_idx] = None;
                    }
                }
            }
        }
        for map in maps.iter_mut().flatten() {
            let mut keys: Vec<&str> = map.keys().copied().collect();
            keys.sort_unstable_by(|a, b| compare_natural(a, b));
            for (i, key) in keys.into_iter().enumerate() {
                map.insert(key, i as u32);
            }
        }

        let mut keyed: Vec<HybridEntry<'_>> = Vec::new();
        let mut keyless: Vec<u32> = Vec::new();
        for (rank, &uid) in ds.identity_order.iter().enumerate() {
            let raw = &ds.order_keys[order][uid as usize];
            if raw.is_keyless() {
                keyless.push(uid);
                continue;
            }
            let slots: SmallVec<[HybridSlot<'_>; 5]> = raw
                .slots
                .iter()
                .enumerate()
                .map(|(slot_idx, slot)| match slot {
                    RawSlot::Num(v) => HybridSlot::Num(*v),
                    RawSlot::Str(s) => match &maps[slot_idx] {
                        Some(map) => HybridSlot::Rank(map[s.as_str()]),
                        None => HybridSlot::Str(s.as_str()),
                    },
                    RawSlot::Nil => HybridSlot::Nil,
                })
                .collect();
            keyed.push(HybridEntry {
                slots,
                rank: rank as u32,
                uid,
            });
        }
        build_ns += t.elapsed().as_nanos() as u64;
        let t = Instant::now();
        keyed.sort_unstable_by(|a, b| {
            cmp_hybrid_slots(&a.slots, &b.slots).then_with(|| a.rank.cmp(&b.rank))
        });
        let mut sorted: Vec<u32> = Vec::with_capacity(ds.n);
        sorted.extend(keyed.into_iter().map(|entry| entry.uid));
        sorted.extend(keyless);
        sort_ns += t.elapsed().as_nanos() as u64;
        out.push(sorted);
    }
    OrdersResult {
        orders: out,
        build_ns,
        sort_ns,
    }
}

fn cand_hybrid_256(ds: &Dataset) -> OrdersResult {
    cand_hybrid(ds, 256)
}

fn cand_hybrid_1024(ds: &Dataset) -> OrdersResult {
    cand_hybrid(ds, 1024)
}

fn cand_hybrid_4096(ds: &Dataset) -> OrdersResult {
    cand_hybrid(ds, 4096)
}

// ---------------------------------------------------------------------------
// Candidate 11: compact hybrid. Every slot word is one u32 with the kind in
// the top two bits. Low-cardinality values use a dense rank; high-cardinality
// values use an index into a side array, so the entry itself stays 24 bytes.
// ---------------------------------------------------------------------------

const KIND_SHIFT: u32 = 30;
const PAYLOAD_MASK: u32 = (1u32 << KIND_SHIFT) - 1;

#[derive(Clone, Copy)]
struct DirectStr<'a> {
    s: &'a str,
    ascii: bool,
    has_digit: bool,
}

impl<'a> DirectStr<'a> {
    fn new(s: &'a str) -> Self {
        let bytes = s.as_bytes();
        Self {
            s,
            ascii: bytes.is_ascii(),
            has_digit: bytes.iter().any(u8::is_ascii_digit),
        }
    }
}

fn cmp_direct_str(a: &DirectStr<'_>, b: &DirectStr<'_>) -> Ordering {
    if a.ascii && b.ascii {
        if !a.has_digit && !b.has_digit {
            a.s.as_bytes().cmp(b.s.as_bytes())
        } else {
            compare_natural_ascii(a.s.as_bytes(), b.s.as_bytes())
        }
    } else {
        compare_str(a.s, b.s)
    }
}

fn cmp_compact_entries(
    a: &PackedEntry,
    b: &PackedEntry,
    all_ranked: &[bool; 5],
    str_ranked: &[bool; 5],
    num_ranked: &[bool; 5],
    direct_strings: &[Vec<DirectStr<'_>>; 5],
    direct_nums: &[Vec<f64>; 5],
    use_natkey: bool,
    key_bytes: &[Vec<u8>; 5],
    key_meta: &[Vec<(u32, u32)>; 5],
) -> Ordering {
    for slot in 0..5 {
        let wa = a.slots[slot];
        let wb = b.slots[slot];
        let ordering = if all_ranked[slot] {
            wa.cmp(&wb)
        } else {
            let ka = wa >> KIND_SHIFT;
            let kb = wb >> KIND_SHIFT;
            if ka != kb {
                ka.cmp(&kb)
            } else {
                let pa = wa & PAYLOAD_MASK;
                let pb = wb & PAYLOAD_MASK;
                match ka {
                    1 => {
                        if num_ranked[slot] {
                            pa.cmp(&pb)
                        } else {
                            direct_nums[slot][pa as usize]
                                .total_cmp(&direct_nums[slot][pb as usize])
                        }
                    }
                    2 => {
                        if str_ranked[slot] {
                            pa.cmp(&pb)
                        } else {
                            let sa = &direct_strings[slot][pa as usize];
                            let sb = &direct_strings[slot][pb as usize];
                            if use_natkey && sa.ascii && sb.ascii {
                                let (oa, la) = key_meta[slot][pa as usize];
                                let (ob, lb) = key_meta[slot][pb as usize];
                                key_bytes[slot][oa as usize..(oa + la) as usize].cmp(
                                    &key_bytes[slot][ob as usize..(ob + lb) as usize],
                                )
                            } else {
                                cmp_direct_str(sa, sb)
                            }
                        }
                    }
                    _ => Ordering::Equal,
                }
            }
        };
        if ordering != Ordering::Equal {
            return ordering;
        }
    }
    a.rank.cmp(&b.rank)
}

fn cand_compact_hybrid(ds: &Dataset, threshold: usize, use_natkey: bool) -> OrdersResult {
    let mut out = Vec::with_capacity(ds.orders);
    let mut build_ns = 0u64;
    let mut sort_ns = 0u64;
    for order in 0..ds.orders {
        let t = Instant::now();
        let mut str_maps: [Option<FxMap<&str, u32>>; 5] =
            std::array::from_fn(|_| Some(FxMap::default()));
        let mut num_maps: [Option<FxMap<u64, u32>>; 5] =
            std::array::from_fn(|_| Some(FxMap::default()));
        let mut str_values: [Vec<DirectStr<'_>>; 5] = std::array::from_fn(|_| Vec::new());
        let mut num_values: [Vec<f64>; 5] = std::array::from_fn(|_| Vec::new());
        let mut key_bytes: [Vec<u8>; 5] = std::array::from_fn(|_| Vec::new());
        let mut key_meta: [Vec<(u32, u32)>; 5] = std::array::from_fn(|_| Vec::new());
        let mut entries: Vec<PackedEntry> = Vec::with_capacity(ds.n);
        let mut keyless: Vec<u32> = Vec::new();
        let mut max_len = 0usize;

        for (rank, &uid) in ds.identity_order.iter().enumerate() {
            let raw = &ds.order_keys[order][uid as usize];
            if raw.is_keyless() {
                keyless.push(uid);
                continue;
            }
            max_len = max_len.max(raw.slots.len().min(5));
            let mut words = [0u32; 5];
            for (slot_idx, slot) in raw.slots.iter().enumerate().take(5) {
                words[slot_idx] = match slot {
                    RawSlot::Nil => 3u32 << KIND_SHIFT,
                    RawSlot::Num(v) => {
                        let bits = v.to_bits();
                        let mut switch = false;
                        let payload = {
                            if let Some(map) = num_maps[slot_idx].as_mut() {
                                if let Some(&id) = map.get(&bits) {
                                    id
                                } else {
                                    let id = num_values[slot_idx].len() as u32;
                                    num_values[slot_idx].push(*v);
                                    if id as usize >= threshold {
                                        switch = true;
                                    } else {
                                        map.insert(bits, id);
                                    }
                                    id
                                }
                            } else {
                                let id = num_values[slot_idx].len() as u32;
                                num_values[slot_idx].push(*v);
                                id
                            }
                        };
                        if switch {
                            num_maps[slot_idx] = None;
                        }
                        (1u32 << KIND_SHIFT) | payload
                    }
                    RawSlot::Str(s) => {
                        let s = s.as_str();
                        let mut switch = false;
                        let payload = {
                            if let Some(map) = str_maps[slot_idx].as_mut() {
                                if let Some(&id) = map.get(s) {
                                    id
                                } else {
                                    let id = str_values[slot_idx].len() as u32;
                                    let direct = DirectStr::new(s);
                                    if use_natkey {
                                        if direct.ascii {
                                            let start = key_bytes[slot_idx].len() as u32;
                                            append_natural_key_ascii(
                                                s,
                                                &mut key_bytes[slot_idx],
                                            );
                                            let len =
                                                key_bytes[slot_idx].len() as u32 - start;
                                            key_meta[slot_idx].push((start, len));
                                        } else {
                                            key_meta[slot_idx].push((0, 0));
                                        }
                                    }
                                    str_values[slot_idx].push(direct);
                                    if id as usize >= threshold {
                                        switch = true;
                                    } else {
                                        map.insert(s, id);
                                    }
                                    id
                                }
                            } else {
                                let id = str_values[slot_idx].len() as u32;
                                let direct = DirectStr::new(s);
                                if use_natkey {
                                    if direct.ascii {
                                        let start = key_bytes[slot_idx].len() as u32;
                                        append_natural_key_ascii(
                                            s,
                                            &mut key_bytes[slot_idx],
                                        );
                                        let len =
                                            key_bytes[slot_idx].len() as u32 - start;
                                        key_meta[slot_idx].push((start, len));
                                    } else {
                                        key_meta[slot_idx].push((0, 0));
                                    }
                                }
                                str_values[slot_idx].push(direct);
                                id
                            }
                        };
                        if switch {
                            str_maps[slot_idx] = None;
                        }
                        (2u32 << KIND_SHIFT) | payload
                    }
                };
            }
            entries.push(PackedEntry {
                slots: words,
                rank: rank as u32,
            });
        }

        let mut str_ranked = [false; 5];
        let mut num_ranked = [false; 5];
        let mut remaps_str: [Vec<u32>; 5] = std::array::from_fn(|_| Vec::new());
        let mut remaps_num: [Vec<u32>; 5] = std::array::from_fn(|_| Vec::new());
        for slot in 0..5 {
            if str_maps[slot].is_some() {
                str_ranked[slot] = true;
                let values = &str_values[slot];
                let mut idx: Vec<u32> = (0..values.len() as u32).collect();
                idx.sort_unstable_by(|&a, &b| {
                    cmp_direct_str(&values[a as usize], &values[b as usize])
                });
                let mut remap = vec![0u32; values.len()];
                for (rank, &old) in idx.iter().enumerate() {
                    remap[old as usize] = rank as u32;
                }
                remaps_str[slot] = remap;
            }
            if num_maps[slot].is_some() {
                num_ranked[slot] = true;
                let values = &num_values[slot];
                let mut idx: Vec<u32> = (0..values.len() as u32).collect();
                idx.sort_unstable_by(|&a, &b| {
                    values[a as usize].total_cmp(&values[b as usize])
                });
                let mut remap = vec![0u32; values.len()];
                for (rank, &old) in idx.iter().enumerate() {
                    remap[old as usize] = rank as u32;
                }
                remaps_num[slot] = remap;
            }
        }
        let mut all_ranked = [false; 5];
        for slot in 0..5 {
            all_ranked[slot] = str_ranked[slot] && num_ranked[slot];
        }
        drop(str_maps);
        drop(num_maps);

        for entry in entries.iter_mut() {
            for slot in 0..5 {
                let word = entry.slots[slot];
                let kind = word >> KIND_SHIFT;
                if kind == 1 && num_ranked[slot] {
                    let payload = (word & PAYLOAD_MASK) as usize;
                    entry.slots[slot] = (1u32 << KIND_SHIFT) | remaps_num[slot][payload];
                } else if kind == 2 && str_ranked[slot] {
                    let payload = (word & PAYLOAD_MASK) as usize;
                    entry.slots[slot] = (2u32 << KIND_SHIFT) | remaps_str[slot][payload];
                }
            }
        }
        build_ns += t.elapsed().as_nanos() as u64;
        let t = Instant::now();
        let all_slots_ranked = all_ranked.iter().all(|&v| v);
        if all_slots_ranked {
            entries = radix_sort_packed(entries, max_len);
        } else {
            entries.sort_unstable_by(|a, b| {
                cmp_compact_entries(
                    a,
                    b,
                    &all_ranked,
                    &str_ranked,
                    &num_ranked,
                    &str_values,
                    &num_values,
                    use_natkey,
                    &key_bytes,
                    &key_meta,
                )
            });
        }
        let mut sorted: Vec<u32> = Vec::with_capacity(ds.n);
        sorted.extend(
            entries
                .iter()
                .map(|entry| ds.identity_order[entry.rank as usize]),
        );
        sorted.extend(keyless);
        sort_ns += t.elapsed().as_nanos() as u64;
        out.push(sorted);
    }
    OrdersResult {
        orders: out,
        build_ns,
        sort_ns,
    }
}

fn cand_compact_256(ds: &Dataset) -> OrdersResult {
    cand_compact_hybrid(ds, 256, false)
}

fn cand_compact_1024(ds: &Dataset) -> OrdersResult {
    cand_compact_hybrid(ds, 1024, false)
}

fn cand_compact_4096(ds: &Dataset) -> OrdersResult {
    cand_compact_hybrid(ds, 4096, false)
}

fn cand_compact_natkey_256(ds: &Dataset) -> OrdersResult {
    cand_compact_hybrid(ds, 256, true)
}

fn cand_compact_natkey_1024(ds: &Dataset) -> OrdersResult {
    cand_compact_hybrid(ds, 1024, true)
}

fn cand_compact_natkey_4096(ds: &Dataset) -> OrdersResult {
    cand_compact_hybrid(ds, 4096, true)
}

// ---------------------------------------------------------------------------
// Candidate 12: lazy MSD bucket sort over borrowed keys.
// ---------------------------------------------------------------------------

fn cmp_keys_from(
    keys: &[SmallVec<[SlotRef<'_>; 5]>],
    a: u32,
    b: u32,
    slot: usize,
) -> Ordering {
    let ka = keys[a as usize].as_slice().get(slot..).unwrap_or(&[]);
    let kb = keys[b as usize].as_slice().get(slot..).unwrap_or(&[]);
    cmp_slot_refs(ka, kb)
}

fn insertion_sort_indices(
    keys: &[SmallVec<[SlotRef<'_>; 5]>],
    indices: &mut [u32],
    slot: usize,
) {
    for i in 1..indices.len() {
        let idx = indices[i];
        let mut j = i;
        while j > 0 && cmp_keys_from(keys, indices[j - 1], idx, slot) == Ordering::Greater
        {
            indices[j] = indices[j - 1];
            j -= 1;
        }
        indices[j] = idx;
    }
}

fn msd_sort_range(
    keys: &[SmallVec<[SlotRef<'_>; 5]>],
    indices: &mut [u32],
    scratch: &mut [u32],
    slot: usize,
    slot_count: usize,
) {
    if indices.len() <= 1 || slot >= slot_count {
        return;
    }
    if indices.len() <= 24 {
        insertion_sort_indices(keys, indices, slot);
        return;
    }

    let mut numbers: Vec<f64> = Vec::new();
    let mut strings: Vec<&str> = Vec::new();
    let mut has_nil = false;
    for &idx in indices.iter() {
        match keys[idx as usize].as_slice().get(slot) {
            None => {}
            Some(SlotRef::Num(v)) => numbers.push(*v),
            Some(SlotRef::Str(s)) => strings.push(*s),
            Some(SlotRef::Nil) => has_nil = true,
        }
    }
    numbers.sort_unstable_by(|a, b| a.total_cmp(b));
    numbers.dedup_by(|a, b| a.total_cmp(b) == Ordering::Equal);
    strings.sort_unstable_by(|a, b| compare_natural(a, b));
    strings.dedup();

    let num_map: HashMap<u64, u32> = numbers
        .iter()
        .enumerate()
        .map(|(i, &v)| (v.to_bits(), 1 + i as u32))
        .collect();
    let str_offset = 1 + numbers.len() as u32;
    let str_map: HashMap<&str, u32> = strings
        .iter()
        .enumerate()
        .map(|(i, &s)| (s, str_offset + i as u32))
        .collect();
    let nil_code = str_offset + strings.len() as u32;
    let max_code = if has_nil {
        nil_code
    } else {
        nil_code.saturating_sub(1)
    };

    let code_of = |idx: u32| -> u32 {
        match keys[idx as usize].as_slice().get(slot) {
            None => 0,
            Some(SlotRef::Num(v)) => *num_map.get(&v.to_bits()).unwrap_or(&1),
            Some(SlotRef::Str(s)) => *str_map.get(s).unwrap_or(&nil_code),
            Some(SlotRef::Nil) => nil_code,
        }
    };

    let mut counts = vec![0usize; max_code as usize + 1];
    for &idx in indices.iter() {
        counts[code_of(idx) as usize] += 1;
    }
    let nonzero = counts.iter().filter(|&&c| c > 0).count();
    if nonzero <= 1 {
        msd_sort_range(keys, indices, scratch, slot + 1, slot_count);
        return;
    }
    let mut positions = vec![0usize; counts.len()];
    let mut total = 0usize;
    for i in 0..counts.len() {
        positions[i] = total;
        total += counts[i];
    }
    for &idx in indices.iter() {
        let code = code_of(idx) as usize;
        scratch[positions[code]] = idx;
        positions[code] += 1;
    }
    indices.copy_from_slice(scratch);
    for code in 0..counts.len() {
        if counts[code] > 1 {
            let start = positions[code] - counts[code];
            let end = positions[code];
            msd_sort_range(
                keys,
                &mut indices[start..end],
                &mut scratch[start..end],
                slot + 1,
                slot_count,
            );
        }
    }
}

fn cand_msd(ds: &Dataset) -> OrdersResult {
    let mut out = Vec::with_capacity(ds.orders);
    let mut build_ns = 0u64;
    let mut sort_ns = 0u64;
    for order in 0..ds.orders {
        let t = Instant::now();
        let mut keys: Vec<SmallVec<[SlotRef<'_>; 5]>> = Vec::new();
        let mut uids: Vec<u32> = Vec::new();
        let mut keyless: Vec<u32> = Vec::new();
        let mut max_len = 0usize;
        for &uid in &ds.identity_order {
            let raw = &ds.order_keys[order][uid as usize];
            if raw.is_keyless() {
                keyless.push(uid);
            } else {
                let slots: SmallVec<[SlotRef<'_>; 5]> =
                    raw.slots.iter().map(raw_slot_ref).collect();
                max_len = max_len.max(slots.len());
                keys.push(slots);
                uids.push(uid);
            }
        }
        let mut indices: Vec<u32> = (0..keys.len() as u32).collect();
        build_ns += t.elapsed().as_nanos() as u64;
        let t = Instant::now();
        let mut scratch = vec![0u32; indices.len()];
        msd_sort_range(&keys, &mut indices, &mut scratch, 0, max_len);
        let mut sorted: Vec<u32> = Vec::with_capacity(ds.n);
        sorted.extend(indices.into_iter().map(|i| uids[i as usize]));
        sorted.extend(keyless);
        sort_ns += t.elapsed().as_nanos() as u64;
        out.push(sorted);
    }
    OrdersResult {
        orders: out,
        build_ns,
        sort_ns,
    }
}

// ---------------------------------------------------------------------------
// Candidate 11: Rayon across Orders using the flat SmallVec direct path.
// ---------------------------------------------------------------------------

fn sort_one_smallvec(ds: &Dataset, order: usize) -> Vec<u32> {
    let mut keyed: Vec<EntrySmall5<'_>> = Vec::new();
    let mut keyless: Vec<u32> = Vec::new();
    for (rank, &uid) in ds.identity_order.iter().enumerate() {
        let raw = &ds.order_keys[order][uid as usize];
        if raw.is_keyless() {
            keyless.push(uid);
        } else {
            let slots: SmallVec<[SlotRef<'_>; 5]> =
                raw.slots.iter().map(raw_slot_ref).collect();
            keyed.push(EntrySmall5 {
                slots,
                rank: rank as u32,
                uid,
            });
        }
    }
    keyed.sort_unstable_by(|a, b| {
        cmp_slot_refs(&a.slots, &b.slots).then_with(|| a.rank.cmp(&b.rank))
    });
    let mut sorted: Vec<u32> = Vec::with_capacity(ds.n);
    sorted.extend(keyed.into_iter().map(|entry| entry.uid));
    sorted.extend(keyless);
    sorted
}

fn cand_rayon(ds: &Dataset) -> OrdersResult {
    let out: Vec<Vec<u32>> = (0..ds.orders)
        .into_par_iter()
        .map(|order| sort_one_smallvec(ds, order))
        .collect();
    OrdersResult {
        orders: out,
        build_ns: 0,
        sort_ns: 0,
    }
}

// ---------------------------------------------------------------------------
// Precomputed natural string key (tokens), checked against compare_str.
// ---------------------------------------------------------------------------

#[derive(Clone, Debug)]
enum NatToken<'a> {
    Digit {
        first: char,
        sig: &'a str,
        zeros: u32,
    },
    Char(char),
}

fn tokenize_nat(s: &str) -> Vec<NatToken<'_>> {
    let mut tokens = Vec::new();
    let mut iter = s.char_indices().peekable();
    while let Some((start, c)) = iter.next() {
        if c.is_ascii_digit() {
            let mut end = start + c.len_utf8();
            while let Some(&(next_i, next_c)) = iter.peek() {
                if next_c.is_ascii_digit() {
                    end = next_i + next_c.len_utf8();
                    iter.next();
                } else {
                    break;
                }
            }
            let raw = &s[start..end];
            let zeros = raw.bytes().take_while(|b| *b == b'0').count();
            tokens.push(NatToken::Digit {
                first: c,
                sig: &raw[zeros..],
                zeros: zeros as u32,
            });
        } else {
            tokens.push(NatToken::Char(c));
        }
    }
    tokens
}

fn cmp_nat_tokens(a: &[NatToken<'_>], b: &[NatToken<'_>]) -> Ordering {
    let mut i = 0usize;
    let mut last_is_number = false;
    let mut pre_answer = Ordering::Equal;
    loop {
        let (ta, tb) = match (a.get(i), b.get(i)) {
            (None, None) => return pre_answer,
            (None, Some(_)) => return Ordering::Less,
            (Some(_), None) => return Ordering::Greater,
            (Some(x), Some(y)) => (x, y),
        };
        match (ta, tb) {
            (
                NatToken::Digit {
                    first: _,
                    sig: sa,
                    zeros: za,
                },
                NatToken::Digit {
                    first: _,
                    sig: sb,
                    zeros: zb,
                },
            ) => {
                let ordering = sa
                    .len()
                    .cmp(&sb.len())
                    .then_with(|| sa.as_bytes().cmp(sb.as_bytes()));
                if ordering != Ordering::Equal {
                    return ordering;
                }
                last_is_number = true;
                if pre_answer == Ordering::Equal {
                    pre_answer = za.cmp(zb);
                }
                i += 1;
            }
            (NatToken::Char(ca), NatToken::Char(cb)) => {
                let ordering = ca.cmp(cb);
                if ordering == Ordering::Equal {
                    last_is_number = false;
                    i += 1;
                } else {
                    return if last_is_number && ((*ca > '\u{ff}') ^ (*cb > '\u{ff}')) {
                        ordering.reverse()
                    } else {
                        ordering
                    };
                }
            }
            (NatToken::Digit { first, .. }, NatToken::Char(cb)) => {
                let ordering = first.cmp(cb);
                return if last_is_number && ((*first > '\u{ff}') ^ (*cb > '\u{ff}')) {
                    ordering.reverse()
                } else {
                    ordering
                };
            }
            (NatToken::Char(ca), NatToken::Digit { first, .. }) => {
                let ordering = ca.cmp(first);
                return if last_is_number && ((*ca > '\u{ff}') ^ (*first > '\u{ff}')) {
                    ordering.reverse()
                } else {
                    ordering
                };
            }
        }
    }
}

fn nat_selftest() {
    let samples = [
        "",
        "a",
        "A",
        "0",
        "00",
        "000",
        "1",
        "01",
        "001",
        "10",
        "2",
        "Track 2",
        "Track 10",
        "1a",
        "01",
        "1點",
        "1-1點",
        "第1章",
        "第1-2章",
        "中",
        "shot-2",
        "shot-11",
        "shot-1",
        "0001",
        "001",
        "999",
        "1000",
        "a1b02",
        "a1b2",
        "é1",
        "中1",
        "1中",
        "1é",
        "x 001 y",
        "x 01 y",
        "x 1 y",
        "0a",
        "00a",
        "0-1",
        "00-1",
    ];
    for a in samples {
        for b in samples {
            let expected = compare_str(a, b);
            assert_eq!(
                compare_natural(a, b),
                expected,
                "ascii fast path mismatch for {a:?} vs {b:?}"
            );
            let ta = tokenize_nat(a);
            let tb = tokenize_nat(b);
            let got = cmp_nat_tokens(&ta, &tb);
            assert_eq!(
                got, expected,
                "natural key mismatch for {a:?} vs {b:?}: {got:?} != {expected:?}"
            );
        }
    }
    let ascii_samples = [
        "", "a", "A", "0", "00", "000", "1", "01", "001", "10", "2", "Track 2",
        "Track 10", "1a", "01", "shot-2", "shot-11", "shot-1", "0001", "001", "a1b02",
        "a1b2", "x 001 y", "x 01 y", "x 1 y", "0a", "00a", "0-1", "00-1", " ~!", "!9",
        ":", ";", "@", "[", "`", "{",
    ];
    for a in ascii_samples {
        for b in ascii_samples {
            assert_eq!(
                natural_key_ascii(a).cmp(&natural_key_ascii(b)),
                compare_str(a, b),
                "ascii natural key mismatch for {a:?} vs {b:?}"
            );
        }
    }
    let ascii_alphabet = ['a', 'B', 'z', '0', '1', '2', '9', '-', ' ', '!', '~'];
    for seed in 0..5000u64 {
        let mut s1 = String::new();
        let mut s2 = String::new();
        let len1 = (hash64(seed) % 8) as usize;
        let len2 = (hash64(seed + 50_000) % 8) as usize;
        for i in 0..len1 {
            let idx = (hash64(seed * 41 + i as u64) as usize) % ascii_alphabet.len();
            s1.push(ascii_alphabet[idx]);
        }
        for i in 0..len2 {
            let idx = (hash64(seed * 43 + i as u64 + 3) as usize) % ascii_alphabet.len();
            s2.push(ascii_alphabet[idx]);
        }
        assert_eq!(
            natural_key_ascii(&s1).cmp(&natural_key_ascii(&s2)),
            compare_str(&s1, &s2),
            "ascii natural key mismatch for {s1:?} vs {s2:?}"
        );
    }
    // Deterministic random strings with digits, letters and unicode.
    let alphabet = [
        'a', 'B', 'z', '0', '1', '2', '9', '-', ' ', '中', 'é', '點', '\u{100}',
    ];
    for seed in 0..20_000u64 {
        let mut s1 = String::new();
        let mut s2 = String::new();
        let len1 = (hash64(seed) % 8) as usize;
        let len2 = (hash64(seed + 100_000) % 8) as usize;
        for i in 0..len1 {
            let idx = (hash64(seed * 31 + i as u64) as usize) % alphabet.len();
            s1.push(alphabet[idx]);
        }
        for i in 0..len2 {
            let idx = (hash64(seed * 37 + i as u64 + 7) as usize) % alphabet.len();
            s2.push(alphabet[idx]);
        }
        let expected = compare_str(&s1, &s2);
        assert_eq!(
            compare_natural(&s1, &s2),
            expected,
            "natural fast path mismatch for {s1:?} vs {s2:?}"
        );
        let got = cmp_nat_tokens(&tokenize_nat(&s1), &tokenize_nat(&s2));
        assert_eq!(got, expected, "natural key mismatch for {s1:?} vs {s2:?}");
    }
    println!("natkey self-test: ok");
}

// ---------------------------------------------------------------------------
// Runner.
// ---------------------------------------------------------------------------

#[derive(Clone, Copy)]
struct Sample {
    total_ns: u64,
    build_ns: u64,
    sort_ns: u64,
    allocs: u64,
    peak_bytes: i64,
}

fn measure_once<F: FnOnce() -> OrdersResult>(f: F) -> Sample {
    let start_current = CURRENT.load(AtomicOrdering::Relaxed);
    ALLOCS.store(0, AtomicOrdering::Relaxed);
    DEALLOCS.store(0, AtomicOrdering::Relaxed);
    ALLOC_BYTES.store(0, AtomicOrdering::Relaxed);
    PEAK.store(start_current, AtomicOrdering::Relaxed);
    TRACK.store(true, AtomicOrdering::Relaxed);
    let t = Instant::now();
    let result = f();
    let total_ns = t.elapsed().as_nanos() as u64;
    let build_ns = result.build_ns;
    let sort_ns = result.sort_ns;
    black_box(&result);
    let allocs = ALLOCS.load(AtomicOrdering::Relaxed);
    let peak_bytes = (PEAK.load(AtomicOrdering::Relaxed) - start_current) as i64;
    drop(result);
    TRACK.store(false, AtomicOrdering::Relaxed);
    Sample {
        total_ns,
        build_ns,
        sort_ns,
        allocs,
        peak_bytes,
    }
}

fn measure_candidate<F: Fn() -> OrdersResult>(
    f: F,
    warmup: usize,
    repeats: usize,
    expected: Option<&[Vec<u32>]>,
) -> Vec<Sample> {
    for i in 0..warmup {
        let result = f();
        if i == 0 {
            if let Some(expected) = expected {
                assert_eq!(result.orders.len(), expected.len(), "order count mismatch");
                for (o, (got, want)) in result.orders.iter().zip(expected).enumerate() {
                    if got != want {
                        let first_diff = got
                            .iter()
                            .zip(want)
                            .position(|(a, b)| a != b)
                            .unwrap_or_else(|| got.len().min(want.len()));
                        panic!(
                            "order {o} mismatch at position {first_diff}: got {:?} want {:?}",
                            got.get(first_diff),
                            want.get(first_diff)
                        );
                    }
                }
            }
        }
        black_box(result);
    }
    let mut samples = Vec::with_capacity(repeats);
    for _ in 0..repeats {
        samples.push(measure_once(&f));
    }
    samples
}

fn percentile(sorted: &[f64], p: f64) -> f64 {
    if sorted.is_empty() {
        return 0.0;
    }
    let idx = ((sorted.len() - 1) as f64 * p).round() as usize;
    sorted[idx]
}

fn fmt_ms(ns: f64) -> String {
    format!("{:.2}", ns / 1_000_000.0)
}

fn summarize(scenario: &str, candidate: &str, samples: &[Sample]) -> String {
    let total: Vec<f64> = samples.iter().map(|s| s.total_ns as f64).collect();
    let build: Vec<f64> = samples.iter().map(|s| s.build_ns as f64).collect();
    let sort: Vec<f64> = samples.iter().map(|s| s.sort_ns as f64).collect();
    let mut st = total.clone();
    st.sort_by(|a, b| a.partial_cmp(b).unwrap());
    let mut sb = build.clone();
    sb.sort_by(|a, b| a.partial_cmp(b).unwrap());
    let mut ss = sort.clone();
    ss.sort_by(|a, b| a.partial_cmp(b).unwrap());
    let median = percentile(&st, 0.5);
    let min = percentile(&st, 0.0);
    let p95 = percentile(&st, 0.95);
    let max = percentile(&st, 1.0);
    let allocs =
        samples.iter().map(|s| s.allocs).sum::<u64>() / samples.len().max(1) as u64;
    let peak = samples.iter().map(|s| s.peak_bytes).max().unwrap_or(0);
    format!(
        "{scenario}\t{candidate}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}",
        fmt_ms(min),
        fmt_ms(median),
        fmt_ms(p95),
        fmt_ms(max),
        fmt_ms(percentile(&sb, 0.5)),
        fmt_ms(percentile(&ss, 0.5)),
        allocs,
        peak,
    )
}

struct Flags {
    scenarios: Vec<String>,
    candidates: Vec<String>,
    warmup: usize,
    repeats: usize,
    quick: bool,
    skip_baseline: bool,
    incremental: bool,
}

fn parse_flags() -> Result<(PathBuf, Flags)> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let mut root: Option<PathBuf> = None;
    let mut flags = Flags {
        scenarios: Vec::new(),
        candidates: Vec::new(),
        warmup: 1,
        repeats: 5,
        quick: false,
        skip_baseline: false,
        incremental: false,
    };
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--scenario" => {
                i += 1;
                flags
                    .scenarios
                    .push(args.get(i).context("missing --scenario value")?.clone());
            }
            "--candidate" => {
                i += 1;
                flags
                    .candidates
                    .push(args.get(i).context("missing --candidate value")?.clone());
            }
            "--repeats" => {
                i += 1;
                flags.repeats = args
                    .get(i)
                    .context("missing --repeats value")?
                    .parse()
                    .context("bad --repeats")?;
            }
            "--warmup" => {
                i += 1;
                flags.warmup = args
                    .get(i)
                    .context("missing --warmup value")?
                    .parse()
                    .context("bad --warmup")?;
            }
            "--quick" => flags.quick = true,
            "--skip-baseline" => flags.skip_baseline = true,
            "--incremental" => flags.incremental = true,
            "--selftest" => {
                nat_selftest();
                std::process::exit(0);
            }
            other if other.starts_with("--") => bail!("unknown flag {other}"),
            other => {
                if root.is_none() {
                    root = Some(PathBuf::from(other));
                } else {
                    bail!("unexpected argument {other}");
                }
            }
        }
        i += 1;
    }
    let root = root.context("usage: sortbench <library root> [flags]")?;
    Ok((root, flags))
}

fn candidate_list() -> Vec<(&'static str, CandFn)> {
    vec![
        ("flat-vec", cand_flat_vec),
        ("smallvec3", cand_smallvec3),
        ("smallvec5", cand_smallvec5),
        ("smallvec-index", cand_smallvec_index),
        ("id-string", cand_id_string),
        ("intern-compare", cand_intern_compare),
        ("intern-natkey", cand_intern_natkey),
        ("packed", cand_packed),
        ("packed-natkey", cand_packed_natkey),
        ("radix", cand_radix),
        ("hybrid-256", cand_hybrid_256),
        ("hybrid-1024", cand_hybrid_1024),
        ("hybrid-4096", cand_hybrid_4096),
        ("compact-256", cand_compact_256),
        ("compact-1024", cand_compact_1024),
        ("compact-4096", cand_compact_4096),
        ("compact-natkey-256", cand_compact_natkey_256),
        ("compact-natkey-1024", cand_compact_natkey_1024),
        ("compact-natkey-4096", cand_compact_natkey_4096),
        ("msd", cand_msd),
        ("rayon-orders", cand_rayon),
    ]
}

fn main() -> Result<()> {
    let (root, flags) = parse_flags()?;
    let albums = load_real_albums(&root)?;
    let pools = Pools::new(albums);
    let all_scenarios = scenarios();
    let selected_scenarios: Vec<Scenario> = if flags.scenarios.is_empty() {
        if flags.quick {
            all_scenarios
                .iter()
                .filter(|s| {
                    matches!(
                        s.name,
                        "1k-3slot"
                            | "10k-3slot"
                            | "100k-3slot"
                            | "100k-repeated"
                            | "100k-unique"
                    )
                })
                .cloned()
                .collect()
        } else {
            all_scenarios
        }
    } else {
        all_scenarios
            .iter()
            .filter(|s| flags.scenarios.iter().any(|name| name == s.name))
            .cloned()
            .collect()
    };
    if selected_scenarios.is_empty() {
        bail!("no matching scenario");
    }
    let all_candidates = candidate_list();
    let selected_candidates: Vec<(&'static str, CandFn)> = if flags.candidates.is_empty()
    {
        all_candidates
    } else {
        all_candidates
            .into_iter()
            .filter(|(name, _)| flags.candidates.iter().any(|n| n == name))
            .collect()
    };

    println!(
        "scenario\tcandidate\tmin_ms\tmedian_ms\tp95_ms\tmax_ms\tbuild_ms\tsort_ms\tallocs\tpeak_bytes"
    );

    for scenario in &selected_scenarios {
        eprintln!("scenario {}: generating", scenario.name);
        let gen_start = Instant::now();
        let ds = Dataset::generate(&pools, scenario);
        eprintln!(
            "scenario {}: generated {} entities, {} orders in {:.1} ms",
            scenario.name,
            ds.n,
            ds.orders,
            gen_start.elapsed().as_secs_f64() * 1000.0
        );

        let mut expected: Option<Vec<Vec<u32>>> = None;
        if !flags.skip_baseline {
            let t = Instant::now();
            let baseline_source = BaselineSource::build(&ds);
            eprintln!(
                "scenario {}: baseline source built in {:.1} ms",
                scenario.name,
                t.elapsed().as_secs_f64() * 1000.0
            );
            let result = baseline_source.run(&ds);
            let expected_result = result.orders;
            let samples = measure_candidate(
                || baseline_source.run(&ds),
                flags.warmup,
                flags.repeats,
                None,
            );
            println!("{}", summarize(scenario.name, "baseline", &samples));
            expected = Some(expected_result);
            drop(baseline_source);
        }

        for (name, func) in &selected_candidates {
            let t = Instant::now();
            let samples = measure_candidate(
                || func(&ds),
                flags.warmup,
                flags.repeats,
                expected.as_deref(),
            );
            eprintln!(
                "scenario {}: candidate {} finished in {:.1} ms total bench",
                scenario.name,
                name,
                t.elapsed().as_secs_f64() * 1000.0
            );
            println!("{}", summarize(scenario.name, name, &samples));
        }

        if flags.incremental {
            incremental_bench(&ds);
        }
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// Incremental update benchmark.
//
// One Order state is a sorted Vec<u32> plus one owned key per entity. An
// update removes the old entry, replaces the key, and inserts at the new
// binary-search position. The key uses the same precomputed ASCII natural key
// as the winning full rebuild, so the two paths compare the same semantics.
// ---------------------------------------------------------------------------

#[derive(Clone)]
enum IncSlot {
    Num(f64),
    Str {
        key: Vec<u8>,
        text: String,
        ascii: bool,
    },
    Nil,
}

impl IncSlot {
    const fn kind_rank(&self) -> u8 {
        match self {
            Self::Num(_) => 0,
            Self::Str { .. } => 1,
            Self::Nil => 2,
        }
    }
}

fn cmp_inc_slot(a: &IncSlot, b: &IncSlot) -> Ordering {
    match (a, b) {
        (IncSlot::Num(x), IncSlot::Num(y)) => x.total_cmp(y),
        (
            IncSlot::Str {
                key: ka,
                text: ta,
                ascii: aa,
            },
            IncSlot::Str {
                key: kb,
                text: tb,
                ascii: ab,
            },
        ) => {
            if *aa && *ab {
                ka.as_slice().cmp(kb.as_slice())
            } else {
                compare_str(ta, tb)
            }
        }
        _ => a.kind_rank().cmp(&b.kind_rank()),
    }
}

#[derive(Clone)]
struct IncKey {
    slots: SmallVec<[IncSlot; 5]>,
    keyless: bool,
    rank: u32,
}

impl IncKey {
    fn from_raw(raw: &RawKey, rank: u32) -> Self {
        let keyless = raw.is_keyless();
        let slots = raw
            .slots
            .iter()
            .take(5)
            .map(|slot| match slot {
                RawSlot::Num(v) => IncSlot::Num(*v),
                RawSlot::Str(s) => {
                    let ascii = s.is_ascii();
                    IncSlot::Str {
                        key: if ascii {
                            natural_key_ascii(s)
                        } else {
                            Vec::new()
                        },
                        text: s.clone(),
                        ascii,
                    }
                }
                RawSlot::Nil => IncSlot::Nil,
            })
            .collect();
        Self {
            slots,
            keyless,
            rank,
        }
    }
}

fn cmp_inc_key(a: &IncKey, b: &IncKey) -> Ordering {
    if a.keyless != b.keyless {
        return a.keyless.cmp(&b.keyless);
    }
    if a.keyless {
        return a.rank.cmp(&b.rank);
    }
    for (left, right) in a.slots.iter().zip(b.slots.iter()) {
        let ordering = cmp_inc_slot(left, right);
        if ordering != Ordering::Equal {
            return ordering;
        }
    }
    a.slots
        .len()
        .cmp(&b.slots.len())
        .then_with(|| a.rank.cmp(&b.rank))
}

fn mutate_raw(raw: &RawKey, salt: u64) -> RawKey {
    let mut slots = raw.slots.clone();
    if slots.is_empty() {
        slots.push(RawSlot::Str(format!("changed {salt}")));
        return RawKey { slots };
    }
    let last = slots.len() - 1;
    slots[last] = match &slots[last] {
        RawSlot::Num(v) => RawSlot::Num(*v + (salt % 997) as f64 + 1.0),
        RawSlot::Str(s) => RawSlot::Str(format!("{s} ~{salt}")),
        RawSlot::Nil => RawSlot::Str(format!("changed {salt}")),
    };
    RawKey { slots }
}

fn incremental_bench(ds: &Dataset) {
    let trials = 5usize;
    let ks = [1usize, 10, 100];
    let mut update_times = vec![vec![0u64; trials]; ks.len()];
    let mut full_times = Vec::new();

    // Full rebuild with the same owned-key representation.
    for _ in 0..3 {
        let mut total = 0u64;
        for order in 0..ds.orders {
            let t = Instant::now();
            let keys: Vec<IncKey> = (0..ds.n)
                .map(|uid| {
                    IncKey::from_raw(&ds.order_keys[order][uid], ds.identity_rank[uid])
                })
                .collect();
            let mut sorted: Vec<u32> = (0..ds.n as u32).collect();
            sorted.sort_unstable_by(|&a, &b| {
                cmp_inc_key(&keys[a as usize], &keys[b as usize])
            });
            black_box(&sorted);
            total += t.elapsed().as_nanos() as u64;
        }
        full_times.push(Sample {
            total_ns: total,
            build_ns: 0,
            sort_ns: 0,
            allocs: 0,
            peak_bytes: 0,
        });
    }
    println!("{}", summarize("incremental", "full-rebuild", &full_times));

    for order in 0..ds.orders {
        let mut keys: Vec<IncKey> = (0..ds.n)
            .map(|uid| {
                IncKey::from_raw(&ds.order_keys[order][uid], ds.identity_rank[uid])
            })
            .collect();
        let mut sorted: Vec<u32> = (0..ds.n as u32).collect();
        sorted
            .sort_unstable_by(|&a, &b| cmp_inc_key(&keys[a as usize], &keys[b as usize]));
        // Warmup updates on a small disjoint block.
        for &uid in &(0..10u32).collect::<Vec<_>>() {
            let pos = sorted
                .binary_search_by(|&other| {
                    cmp_inc_key(&keys[other as usize], &keys[uid as usize])
                })
                .unwrap();
            sorted.remove(pos);
            let raw =
                mutate_raw(&ds.order_keys[order][uid as usize], 999_999 + uid as u64);
            keys[uid as usize] = IncKey::from_raw(&raw, ds.identity_rank[uid as usize]);
            let ins = sorted
                .binary_search_by(|&other| {
                    cmp_inc_key(&keys[other as usize], &keys[uid as usize])
                })
                .unwrap_or_else(|e| e);
            sorted.insert(ins, uid);
        }
        for (k_idx, &k) in ks.iter().enumerate() {
            for trial in 0..trials {
                let base = ((trial * 9973 + k * 131 + order * 17) % (ds.n - k)) as usize;
                let changed: Vec<u32> = (base..base + k).map(|v| v as u32).collect();
                let t = Instant::now();
                for &uid in &changed {
                    let pos = sorted
                        .binary_search_by(|&other| {
                            cmp_inc_key(&keys[other as usize], &keys[uid as usize])
                        })
                        .unwrap();
                    sorted.remove(pos);
                    let salt = (trial * 1000 + k * 37 + order * 11 + uid as usize) as u64;
                    let raw = mutate_raw(&ds.order_keys[order][uid as usize], salt);
                    keys[uid as usize] =
                        IncKey::from_raw(&raw, ds.identity_rank[uid as usize]);
                    let ins = sorted
                        .binary_search_by(|&other| {
                            cmp_inc_key(&keys[other as usize], &keys[uid as usize])
                        })
                        .unwrap_or_else(|e| e);
                    sorted.insert(ins, uid);
                }
                update_times[k_idx][trial] += t.elapsed().as_nanos() as u64;
            }
        }
        black_box(&sorted);
    }
    for (k_idx, &k) in ks.iter().enumerate() {
        let samples: Vec<Sample> = update_times[k_idx]
            .iter()
            .map(|&ns| Sample {
                total_ns: ns,
                build_ns: 0,
                sort_ns: 0,
                allocs: 0,
                peak_bytes: 0,
            })
            .collect();
        println!("{}", summarize("incremental", &format!("k={k}"), &samples));
    }
}
