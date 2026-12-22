//! Shared sort keys for every sort hook (`d.order`, `d.shelf`, and
//! `d.node`).
//!
//! The module owns representation and ordering only. Tie-breaking policy
//! belongs to each caller, because a logic sort breaks ties by entity id while
//! a node sort breaks them by location.

use std::cmp::Ordering;

use serde::Serialize;

/// The two logic sections that carry sort keys.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SortSection {
    Orders,
    ShelfSorts,
}

impl SortSection {
    /// The field name in the Lua logic result.
    #[must_use]
    pub const fn field(self) -> &'static str {
        match self {
            Self::Orders => "orders",
            Self::ShelfSorts => "shelf_sorts",
        }
    }

    /// Name used in error messages.
    #[must_use]
    pub const fn unit(self) -> &'static str {
        match self {
            Self::Orders => "order",
            Self::ShelfSorts => "shelf",
        }
    }
}

/// `Forward` keeps the ascending order; `Reverse` flips the finished list.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SortOrder {
    Forward,
    Reverse,
}

/// One validated sort value.
///
/// `Tuple` is a flat list of scalars. An Order hook packs its multiple return
/// values with an explicit count, so leading, middle, and trailing `nil` slots
/// all become `Null` in the tuple.
#[derive(Clone, Debug, Serialize)]
#[serde(untagged)]
pub enum SortKey {
    Null,
    Bool(bool),
    Number(i64),
    Float(f64),
    String(String),
    Tuple(Vec<Self>),
}

impl SortKey {
    /// True when the key has no usable value: `Null`, an empty tuple, or a
    /// tuple whose slots are all `Null`.
    #[must_use]
    pub fn is_keyless(&self) -> bool {
        match self {
            Self::Null => true,
            Self::Tuple(items) => {
                items.is_empty() || items.iter().all(|item| matches!(item, Self::Null))
            }
            _ => false,
        }
    }
}

impl PartialEq for SortKey {
    fn eq(&self, other: &Self) -> bool {
        self.cmp(other) == Ordering::Equal
    }
}

impl Eq for SortKey {}

impl PartialOrd for SortKey {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for SortKey {
    fn cmp(&self, other: &Self) -> Ordering {
        match (self, other) {
            (Self::Number(_) | Self::Float(_), Self::Number(_) | Self::Float(_)) => {
                compare_numeric(self, other)
            }
            (Self::Bool(a), Self::Bool(b)) => a.cmp(b),
            (Self::String(a), Self::String(b)) => alphanumeric_sort::compare_str(a, b),
            (Self::Tuple(a), Self::Tuple(b)) => compare_tuples(a, b),
            _ => kind_rank(self).cmp(&kind_rank(other)),
        }
    }
}

/// Kind precedence for values of different kinds: bool < number < string <
/// tuple < null. `Null` last is the `NULLS LAST` rule.
const fn kind_rank(key: &SortKey) -> u8 {
    match key {
        SortKey::Bool(_) => 0,
        SortKey::Number(_) | SortKey::Float(_) => 1,
        SortKey::String(_) => 2,
        SortKey::Tuple(_) => 3,
        SortKey::Null => 4,
    }
}

/// Compares two numeric keys, mixing integers and floats.
///
/// Floats use `total_cmp` so a Lua `0/0` still gets a place in the order
/// instead of comparing equal to every other number.
fn compare_numeric(a: &SortKey, b: &SortKey) -> Ordering {
    match (a, b) {
        (SortKey::Number(a), SortKey::Number(b)) => a.cmp(b),
        (SortKey::Number(a), SortKey::Float(b)) => (*a as f64).total_cmp(b),
        (SortKey::Float(a), SortKey::Number(b)) => a.total_cmp(&(*b as f64)),
        (SortKey::Float(a), SortKey::Float(b)) => a.total_cmp(b),
        // `Ord` routes only two numeric keys here. Falling back to the kind
        // order keeps the result total if that ever stops being true.
        _ => kind_rank(a).cmp(&kind_rank(b)),
    }
}

fn compare_tuples(a: &[SortKey], b: &[SortKey]) -> Ordering {
    for (left, right) in a.iter().zip(b.iter()) {
        let ordering = left.cmp(right);
        if ordering != Ordering::Equal {
            return ordering;
        }
    }

    // A shorter prefix sorts before its extension: `{1}` < `{1, 1}`.
    a.len().cmp(&b.len())
}
