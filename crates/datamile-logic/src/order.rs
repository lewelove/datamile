//! Compact adaptive sort keys for Orders.
//!
//! Each keyed Entity becomes one compact entry with five inline `u32` slots
//! and a spill list for longer tuples. A slot word stores a two-bit kind in the
//! top bits: 0 missing, 1 number, 2 string, 3 nil. The low 30 bits store a
//! dense rank or a side-list index. Missing sorts before number, then string,
//! then nil, so a shorter tuple prefix sorts first.
//!
//! Low-cardinality slot values become dense ranks. A slot with more than
//! `RANK_LIMIT` unique values keeps a side list and compares those values
//! directly. Keyless Entities are collected in identity order and appended
//! after the keyed sort.

use std::cmp::Ordering;
use std::collections::HashMap;
use std::hash::Hash;

use alphanumeric_sort::compare_str;
use roaring::RoaringBitmap;

use crate::SortKey;

const INLINE_SLOTS: usize = 5;
const KIND_SHIFT: u32 = 30;
const PAYLOAD_MASK: u32 = (1 << KIND_SHIFT) - 1;
const KIND_MISSING: u32 = 0;
const KIND_NUMBER: u32 = 1;
const KIND_STRING: u32 = 2;
const KIND_NIL: u32 = 3;
pub(crate) const RANK_LIMIT: usize = 1024;
/// Natural keys cost more to build than they save below this many keyed
/// entities.
const NATURAL_KEY_ENTITY_THRESHOLD: usize = 10_000;
const NATURAL_DIGIT_MARKER: u8 = b'0' + 1;

/// Whether direct string slots build order-preserving ASCII keys.
#[derive(Clone, Copy, PartialEq, Eq)]
enum NaturalKeys {
    Build,
    Skip,
}

/// One Entity's Order input, in identity order.
pub(crate) struct OrderInput<'a> {
    pub uid: u32,
    pub identity_rank: u32,
    pub key: Option<&'a SortKey>,
}

/// Sorts one Order and returns its full sequence and keyed set.
pub(crate) fn sort_order(inputs: &[OrderInput<'_>]) -> (Vec<u32>, RoaringBitmap) {
    let mut keyed = Vec::new();
    let mut keyless = Vec::new();
    let mut max_len = 0;

    for input in inputs {
        if order_key_is_keyless(input.key) {
            keyless.push(input.uid);
        } else if let Some(key) = input.key {
            max_len = max_len.max(key_len(key));
            keyed.push((input, key));
        }
    }

    if keyed.is_empty() {
        return (keyless, RoaringBitmap::new());
    }

    let natural_keys = if keyed.len() >= NATURAL_KEY_ENTITY_THRESHOLD {
        NaturalKeys::Build
    } else {
        NaturalKeys::Skip
    };
    let spill_len = max_len.saturating_sub(INLINE_SLOTS);
    let mut entries: Vec<OrderEntry> = keyed
        .iter()
        .map(|(input, _)| OrderEntry::new(input.identity_rank, input.uid, spill_len))
        .collect();
    let mut builders: Vec<SlotBuilder<'_>> =
        (0..max_len).map(|_| SlotBuilder::new()).collect();

    for (entry, (_, key)) in entries.iter_mut().zip(keyed.iter()) {
        let len = key_len(key);
        for (slot, builder) in builders.iter_mut().enumerate().take(len) {
            let word = match key_slot(key, slot) {
                Some(SlotValue::Number(number)) => encode_number(builder, number),
                Some(SlotValue::String(text)) => encode_string(builder, text),
                Some(SlotValue::Nil) => kind_word(KIND_NIL),
                None => kind_word(KIND_MISSING),
            };
            entry.set_word(slot, word);
        }
    }

    let mut tables = Vec::with_capacity(max_len);
    for (slot, builder) in builders.into_iter().enumerate() {
        tables.push(builder.finish(&mut entries, slot, natural_keys));
    }

    let mut set = RoaringBitmap::new();
    for entry in &entries {
        set.insert(entry.uid);
    }

    let sorted = sort_entries(&mut entries, &tables, max_len);
    let mut sequence = Vec::with_capacity(inputs.len());
    sequence.extend(sorted);
    sequence.extend(keyless);

    (sequence, set)
}

/// One compact keyed Order entry with a spill list for tuples over five slots.
struct OrderEntry {
    inline: [u32; INLINE_SLOTS],
    spill: Vec<u32>,
    identity_rank: u32,
    uid: u32,
}

impl OrderEntry {
    fn new(identity_rank: u32, uid: u32, spill_len: usize) -> Self {
        let spill = if spill_len == 0 {
            Vec::new()
        } else {
            vec![0; spill_len]
        };

        Self {
            inline: [0; INLINE_SLOTS],
            spill,
            identity_rank,
            uid,
        }
    }

    fn word(&self, slot: usize) -> u32 {
        if slot < INLINE_SLOTS {
            self.inline[slot]
        } else {
            self.spill[slot - INLINE_SLOTS]
        }
    }

    fn set_word(&mut self, slot: usize, word: u32) {
        if slot < INLINE_SLOTS {
            self.inline[slot] = word;
        } else {
            self.spill[slot - INLINE_SLOTS] = word;
        }
    }
}

/// One slot value before it becomes a compact word.
enum SlotValue<'a> {
    Number(NumberValue),
    String(&'a str),
    Nil,
}

/// One Order number value. Integers stay exact and floats mix by value.
#[derive(Clone, Copy)]
enum NumberValue {
    Int(i64),
    Float(f64),
}

impl NumberValue {
    fn key(self) -> NumberKey {
        match self {
            Self::Int(number) => NumberKey::Int(number),
            Self::Float(number) => NumberKey::Float(number.to_bits()),
        }
    }

    fn cmp(self, other: Self) -> Ordering {
        match (self, other) {
            (Self::Int(a), Self::Int(b)) => a.cmp(&b),
            (Self::Int(a), Self::Float(b)) => (a as f64).total_cmp(&b),
            (Self::Float(a), Self::Int(b)) => a.total_cmp(&(b as f64)),
            (Self::Float(a), Self::Float(b)) => a.total_cmp(&b),
        }
    }
}

/// Hash key for one number value.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum NumberKey {
    Int(i64),
    Float(u64),
}

/// Byte span of one direct string's natural key.
#[derive(Clone, Copy)]
struct KeySpan {
    start: u32,
    len: u32,
}

impl KeySpan {
    const EMPTY: Self = Self { start: 0, len: 0 };
}

/// The compact compare data for one slot position.
struct SlotTable<'a> {
    num_ranked: bool,
    str_ranked: bool,
    numbers: Vec<NumberValue>,
    strings: Vec<DirectStr<'a>>,
    key_bytes: Vec<u8>,
    key_spans: Vec<KeySpan>,
}

impl SlotTable<'_> {
    fn all_ranked(&self) -> bool {
        self.num_ranked && self.str_ranked
    }

    fn compare_strings(&self, left: u32, right: u32) -> Ordering {
        let left_index = left as usize;
        let right_index = right as usize;
        let left = &self.strings[left_index];
        let right = &self.strings[right_index];

        let left_span = self.key_spans[left_index];
        let right_span = self.key_spans[right_index];
        if !left.ascii || !right.ascii || left_span.len == 0 || right_span.len == 0 {
            return compare_str(left.text, right.text);
        }

        self.key_bytes
            [left_span.start as usize..(left_span.start + left_span.len) as usize]
            .cmp(
                &self.key_bytes[right_span.start as usize
                    ..(right_span.start + right_span.len) as usize],
            )
    }
}

/// One direct string value and whether its bytes are ASCII.
#[derive(Clone, Copy)]
struct DirectStr<'a> {
    text: &'a str,
    ascii: bool,
}

impl<'a> DirectStr<'a> {
    fn new(text: &'a str) -> Self {
        Self {
            text,
            ascii: text.is_ascii(),
        }
    }
}

/// One slot under construction: ranked maps until a slot passes the limit,
/// then direct side lists.
struct SlotBuilder<'a> {
    num_map: Option<HashMap<NumberKey, u32>>,
    num_values: Vec<NumberValue>,
    str_map: Option<HashMap<&'a str, u32>>,
    str_values: Vec<DirectStr<'a>>,
}

impl<'a> SlotBuilder<'a> {
    fn new() -> Self {
        Self {
            num_map: Some(HashMap::new()),
            num_values: Vec::new(),
            str_map: Some(HashMap::new()),
            str_values: Vec::new(),
        }
    }

    fn finish(
        self,
        entries: &mut [OrderEntry],
        slot: usize,
        natural_keys: NaturalKeys,
    ) -> SlotTable<'a> {
        let num_ranked = self.num_map.is_some();
        let numbers = if num_ranked {
            let remap = rank_numbers(&self.num_values);
            remap_column(entries, slot, KIND_NUMBER, &remap);
            Vec::new()
        } else {
            self.num_values
        };

        let str_ranked = self.str_map.is_some();
        let (strings, key_bytes, key_spans) = if str_ranked {
            let remap = rank_strings(&self.str_values);
            remap_column(entries, slot, KIND_STRING, &remap);
            (Vec::new(), Vec::new(), Vec::new())
        } else {
            let mut key_bytes = Vec::new();
            let mut key_spans = Vec::with_capacity(self.str_values.len());
            for direct in &self.str_values {
                if natural_keys == NaturalKeys::Build && direct.ascii {
                    let start = key_bytes.len() as u32;
                    append_natural_key_ascii(direct.text, &mut key_bytes);
                    let len = key_bytes.len() as u32 - start;
                    key_spans.push(KeySpan { start, len });
                } else {
                    key_spans.push(KeySpan::EMPTY);
                }
            }
            (self.str_values, key_bytes, key_spans)
        };

        SlotTable {
            num_ranked,
            str_ranked,
            numbers,
            strings,
            key_bytes,
            key_spans,
        }
    }
}

fn encode_number(builder: &mut SlotBuilder<'_>, number: NumberValue) -> u32 {
    let payload = encode_value(
        &mut builder.num_map,
        &mut builder.num_values,
        number.key(),
        number,
    );

    kind_word(KIND_NUMBER) | payload
}

fn encode_string<'a>(builder: &mut SlotBuilder<'a>, text: &'a str) -> u32 {
    let payload = encode_value(
        &mut builder.str_map,
        &mut builder.str_values,
        text,
        DirectStr::new(text),
    );

    kind_word(KIND_STRING) | payload
}

/// Assigns one payload index, switching the slot to direct mode at the limit.
fn encode_value<K, V>(
    map: &mut Option<HashMap<K, u32>>,
    values: &mut Vec<V>,
    key: K,
    value: V,
) -> u32
where
    K: Eq + Hash,
{
    let mut switch = false;
    let payload = {
        if let Some(map) = map.as_mut() {
            if let Some(&id) = map.get(&key) {
                id
            } else {
                let id = values.len() as u32;
                values.push(value);
                if id as usize >= RANK_LIMIT {
                    switch = true;
                } else {
                    map.insert(key, id);
                }
                id
            }
        } else {
            let id = values.len() as u32;
            values.push(value);
            id
        }
    };
    if switch {
        *map = None;
    }

    payload
}

fn rank_numbers(values: &[NumberValue]) -> Vec<u32> {
    let mut order: Vec<usize> = (0..values.len()).collect();
    order.sort_unstable_by(|&a, &b| values[a].cmp(values[b]));

    let mut remap = vec![0u32; values.len()];
    let mut rank = 0u32;
    let mut previous: Option<NumberValue> = None;
    for &old in &order {
        if let Some(previous) = previous
            && previous.cmp(values[old]) != Ordering::Equal
        {
            rank += 1;
        }
        remap[old] = rank;
        previous = Some(values[old]);
    }
    remap
}

fn rank_strings(values: &[DirectStr<'_>]) -> Vec<u32> {
    let mut order: Vec<usize> = (0..values.len()).collect();
    order.sort_unstable_by(|&a, &b| compare_str(values[a].text, values[b].text));

    let mut remap = vec![0u32; values.len()];
    for (rank, &old) in order.iter().enumerate() {
        remap[old] = rank as u32;
    }
    remap
}

fn remap_column(entries: &mut [OrderEntry], slot: usize, kind: u32, remap: &[u32]) {
    let kind_bits = kind << KIND_SHIFT;
    for entry in entries {
        let word = entry.word(slot);
        if word & !PAYLOAD_MASK != kind_bits {
            continue;
        }

        let payload = (word & PAYLOAD_MASK) as usize;
        if let Some(&rank) = remap.get(payload) {
            entry.set_word(slot, kind_bits | rank);
        }
    }
}

fn sort_entries(
    entries: &mut [OrderEntry],
    tables: &[SlotTable<'_>],
    max_len: usize,
) -> Vec<u32> {
    if tables.iter().all(SlotTable::all_ranked) {
        return radix_sort(entries, max_len)
            .into_iter()
            .map(|index| entries[index].uid)
            .collect();
    }

    entries.sort_unstable_by(|a, b| compare_entries(a, b, tables, max_len));
    entries.iter().map(|entry| entry.uid).collect()
}

fn compare_entries(
    left: &OrderEntry,
    right: &OrderEntry,
    tables: &[SlotTable<'_>],
    max_len: usize,
) -> Ordering {
    for (slot, table) in tables.iter().enumerate().take(max_len) {
        let left_word = left.word(slot);
        let right_word = right.word(slot);
        let ordering = if table.all_ranked() {
            left_word.cmp(&right_word)
        } else {
            compare_slot(left_word, right_word, table)
        };
        if ordering != Ordering::Equal {
            return ordering;
        }
    }

    left.identity_rank.cmp(&right.identity_rank)
}

fn compare_slot(left: u32, right: u32, table: &SlotTable<'_>) -> Ordering {
    if left == right {
        return Ordering::Equal;
    }

    let left_kind = left >> KIND_SHIFT;
    let right_kind = right >> KIND_SHIFT;
    if left_kind != right_kind {
        return left_kind.cmp(&right_kind);
    }

    let left_payload = left & PAYLOAD_MASK;
    let right_payload = right & PAYLOAD_MASK;
    match left_kind {
        KIND_NUMBER if table.num_ranked => left_payload.cmp(&right_payload),
        KIND_NUMBER => table.numbers[left_payload as usize]
            .cmp(table.numbers[right_payload as usize]),
        KIND_STRING if table.str_ranked => left_payload.cmp(&right_payload),
        KIND_STRING => table.compare_strings(left_payload, right_payload),
        _ => Ordering::Equal,
    }
}

fn radix_sort(entries: &[OrderEntry], max_len: usize) -> Vec<usize> {
    let mut indices: Vec<usize> = (0..entries.len()).collect();
    if indices.len() <= 1 {
        return indices;
    }

    let mut scratch = vec![0usize; entries.len()];
    for slot in (0..max_len).rev() {
        for byte in 0..4u32 {
            let shift = byte * 8;
            let mut counts = [0usize; 256];
            for &index in &indices {
                let digit = ((entries[index].word(slot) >> shift) & 0xff) as usize;
                counts[digit] += 1;
            }
            if counts.iter().filter(|&&count| count > 0).count() <= 1 {
                continue;
            }

            let mut positions = [0usize; 256];
            let mut total = 0;
            for (position, count) in positions.iter_mut().zip(counts) {
                *position = total;
                total += count;
            }
            for &index in &indices {
                let digit = ((entries[index].word(slot) >> shift) & 0xff) as usize;
                scratch[positions[digit]] = index;
                positions[digit] += 1;
            }
            std::mem::swap(&mut indices, &mut scratch);
        }
    }
    indices
}

/// Encodes one ASCII string into bytes whose order matches `compare_str`.
///
/// Non-digit bytes become `byte + 1`. Each digit run becomes the marker
/// `b'0' + 1`, the significant length, and the significant digits. An end
/// marker `0` and the leading-zero counts follow. For example, `"Track 2"`
/// sorts before `"Track 10"` because significant length 1 sorts before 2.
fn append_natural_key_ascii(text: &str, out: &mut Vec<u8>) {
    let bytes = text.as_bytes();
    let mut zeros_list: Vec<u32> = Vec::new();
    let mut index = 0;

    while index < bytes.len() {
        let byte = bytes[index];
        if byte.is_ascii_digit() {
            let start = index;
            while index < bytes.len() && bytes[index] == b'0' {
                index += 1;
            }
            let zeros = (index - start) as u32;
            let significant_start = index;
            while index < bytes.len() && bytes[index].is_ascii_digit() {
                index += 1;
            }
            let significant_len = (index - significant_start) as u32;

            out.push(NATURAL_DIGIT_MARKER);
            out.extend_from_slice(&significant_len.to_be_bytes());
            out.extend_from_slice(&bytes[significant_start..index]);
            zeros_list.push(zeros);
        } else {
            out.push(byte + 1);
            index += 1;
        }
    }

    out.push(0);
    for zeros in zeros_list {
        out.extend_from_slice(&zeros.to_be_bytes());
    }
}

fn order_key_is_keyless(key: Option<&SortKey>) -> bool {
    match key {
        None | Some(SortKey::Bool(_)) => true,
        Some(key) => key.is_keyless(),
    }
}

fn key_len(key: &SortKey) -> usize {
    match key {
        SortKey::Tuple(items) => items.len(),
        SortKey::Number(_) | SortKey::Float(_) | SortKey::String(_) => 1,
        _ => 0,
    }
}

fn key_slot(key: &SortKey, index: usize) -> Option<SlotValue<'_>> {
    match key {
        SortKey::Tuple(items) => items.get(index).and_then(slot_from_sort),
        SortKey::Number(_) | SortKey::Float(_) | SortKey::String(_) if index == 0 => {
            slot_from_sort(key)
        }
        _ => None,
    }
}

fn slot_from_sort(key: &SortKey) -> Option<SlotValue<'_>> {
    match key {
        SortKey::Null => Some(SlotValue::Nil),
        SortKey::Number(number) => Some(SlotValue::Number(NumberValue::Int(*number))),
        SortKey::Float(number) if number.is_finite() => {
            Some(SlotValue::Number(NumberValue::Float(*number)))
        }
        SortKey::String(text) => Some(SlotValue::String(text.as_str())),
        _ => None,
    }
}

const fn kind_word(kind: u32) -> u32 {
    kind << KIND_SHIFT
}
