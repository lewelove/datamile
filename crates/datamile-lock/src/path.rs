//! Paths into a compiled lock.
//!
//! A target path is a list of steps read from the top of the lock down to one
//! value. A key reads an object field and a 1-based index reads an array item.
//! The same step list crosses the HTTP wire, the CLI and Lua, so no layer
//! converts between 0-based and 1-based indexes.

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::LockError;

/// Largest path index both sides read exactly. `LuaJIT` numbers are doubles,
/// so above `2^53 - 1` an index stops being a whole number.
const MAX_PATH_INDEX: u64 = (1 << 53) - 1;

/// One step of a target path: an object key or a 1-based array index.
///
/// JSON writes a key as a string and an index as a number, so
/// `["album", "nodes", "track", 1]` round-trips as written.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(untagged)]
pub enum PathStep {
    Key(String),
    Index(usize),
}

/// One exact place inside a compiled lock: the entity id and the path to it.
///
/// On the wire it is the pair `[id, path]`. The first path step is always the
/// media type, so a caller can name the media type without reading the lock.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(try_from = "(String, Vec<PathStep>)", into = "(String, Vec<PathStep>)")]
pub struct TargetKey {
    pub id: String,
    pub path: Vec<PathStep>,
}

impl TargetKey {
    /// The media type named by the first path step.
    ///
    /// [`TryFrom`] guarantees the first step is a non-empty key, so this never
    /// fails for a value built through the public constructor.
    #[must_use]
    pub fn media_type(&self) -> &str {
        let Some(PathStep::Key(media)) = self.path.first() else {
            unreachable!("a target key always starts with a media type key")
        };

        media
    }
}

impl TryFrom<(String, Vec<PathStep>)> for TargetKey {
    type Error = LockError;

    fn try_from((id, path): (String, Vec<PathStep>)) -> Result<Self, Self::Error> {
        if id.is_empty() {
            return Err(invalid("target id must not be empty"));
        }

        let Some(PathStep::Key(media)) = path.first() else {
            return Err(invalid(format!(
                "target path for '{id}' must start with a media type key"
            )));
        };

        if media.is_empty() {
            return Err(invalid(format!(
                "target path for '{id}' must start with a media type key"
            )));
        }

        for step in &path {
            match step {
                PathStep::Key(key) if key.is_empty() => {
                    return Err(invalid(format!(
                        "target path for '{id}' has an empty key step"
                    )));
                }
                PathStep::Index(0) => {
                    return Err(invalid(format!(
                        "target path for '{id}' has index 0; indexes start at 1"
                    )));
                }
                PathStep::Index(index) if *index as u64 > MAX_PATH_INDEX => {
                    return Err(invalid(format!(
                        "target path for '{id}' has index {index} above the limit {MAX_PATH_INDEX}"
                    )));
                }
                _ => {}
            }
        }

        Ok(Self { id, path })
    }
}

impl From<TargetKey> for (String, Vec<PathStep>) {
    fn from(key: TargetKey) -> Self {
        (key.id, key.path)
    }
}

/// Reads a dot-separated path string.
///
/// A segment of digits becomes a 1-based index, and any other segment stays a
/// key. An index must be at most `2^53 - 1`, the largest whole number Lua
/// numbers hold exactly. A hyphen stays part of the key, so
/// `release-group.id` reads an external document as written.
///
/// ```
/// # use datamile_lock::{PathStep, parse_path};
/// assert_eq!(
///     parse_path("album.nodes.track.1").unwrap(),
///     vec![
///         PathStep::Key("album".into()),
///         PathStep::Key("nodes".into()),
///         PathStep::Key("track".into()),
///         PathStep::Index(1),
///     ]
/// );
/// ```
pub fn parse_path(raw: &str) -> Result<Vec<PathStep>, LockError> {
    if raw.is_empty() || raw.starts_with('.') || raw.ends_with('.') || raw.contains("..")
    {
        return Err(invalid(format!(
            "'{raw}' must not be empty or carry an empty segment"
        )));
    }

    raw.split('.').map(parse_segment).collect()
}

fn parse_segment(segment: &str) -> Result<PathStep, LockError> {
    if !segment.bytes().all(|byte| byte.is_ascii_digit()) {
        return Ok(PathStep::Key(segment.to_string()));
    }

    if segment.starts_with('0') {
        return Err(invalid(format!(
            "'{segment}' must be a positive index without a leading zero"
        )));
    }

    let index = segment
        .parse::<usize>()
        .map_err(|_| invalid(format!("'{segment}' is too large for an index")))?;

    if index as u64 > MAX_PATH_INDEX {
        return Err(invalid(format!(
            "'{segment}' is too large for an index; the limit is {MAX_PATH_INDEX}"
        )));
    }

    Ok(PathStep::Index(index))
}

fn invalid(message: impl Into<String>) -> LockError {
    LockError::InvalidTargetPath(message.into())
}

/// Walks `path` from the root of one lock and fails when a step does not land.
///
/// The first step must name this lock's media type. Every later key reads an
/// object field and every later index reads an array item, so the walk never
/// guesses between a string key and a number key.
pub(crate) fn validate_path(
    media_type: &str,
    entity: &crate::EntityLock,
    path: &[PathStep],
) -> Result<(), LockError> {
    let Some(PathStep::Key(media)) = path.first() else {
        return Err(invalid("target path must start with a media type key"));
    };

    if media != media_type {
        return Err(invalid(format!(
            "target path names media type '{media}', but this lock is '{media_type}'"
        )));
    }

    for step in &path[1..] {
        match step {
            PathStep::Key(key) if key.is_empty() => {
                return Err(invalid("target path has an empty key step"));
            }
            PathStep::Index(0) => {
                return Err(invalid("target path has index 0; indexes start at 1"));
            }
            _ => {}
        }
    }

    let root = serde_json::to_value(entity)?;
    let mut current = &root;

    for step in &path[1..] {
        current = walk(current, step)?;
    }

    Ok(())
}

fn walk<'a>(current: &'a Value, step: &PathStep) -> Result<&'a Value, LockError> {
    match step {
        PathStep::Key(key) => {
            let Value::Object(map) = current else {
                return Err(invalid(format!(
                    "cannot read key '{key}' from {}",
                    value_kind(current)
                )));
            };

            map.get(key)
                .ok_or_else(|| invalid(format!("lock has no key '{key}'")))
        }
        PathStep::Index(index) => {
            let Value::Array(items) = current else {
                return Err(invalid(format!(
                    "cannot read index {index} from {}",
                    value_kind(current)
                )));
            };

            items
                .get(index - 1)
                .ok_or_else(|| invalid(format!("lock array has no item {index}")))
        }
    }
}

fn value_kind(value: &Value) -> &'static str {
    match value {
        Value::Null => "null",
        Value::Bool(_) => "a boolean",
        Value::Number(_) => "a number",
        Value::String(_) => "a string",
        Value::Array(_) => "an array",
        Value::Object(_) => "an object",
    }
}
