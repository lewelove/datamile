//! Locators: steps into a table or a compiled lock.
//!
//! A locator is a dotted string or a list of steps. A key reads an object field
//! and a 1-based index reads an array item. The same step list crosses the HTTP
//! wire, the CLI and Lua, so no layer converts between 0-based and 1-based
//! indexes.

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::LockError;

/// Largest index both sides read exactly. `LuaJIT` numbers are doubles, so
/// above `2^53 - 1` an index stops being a whole number.
const MAX_INDEX: u64 = (1 << 53) - 1;

/// One step of a locator: an object key or a 1-based array index.
///
/// JSON writes a key as a string and an index as a number, so
/// `["album", "nodes", "track", 1]` round-trips as written.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(untagged)]
pub enum Step {
    Key(String),
    Index(usize),
}

/// A list of steps. It may be empty, which is the identity path.
pub type Steps = Vec<Step>;

/// A locator as configuration and the CLI write it: a dotted string or a step
/// list.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Locator {
    Text(String),
    Steps(Steps),
}

impl From<&str> for Locator {
    fn from(raw: &str) -> Self {
        Self::Text(raw.to_string())
    }
}

impl From<String> for Locator {
    fn from(raw: String) -> Self {
        Self::Text(raw)
    }
}

impl From<Steps> for Locator {
    fn from(steps: Steps) -> Self {
        Self::Steps(steps)
    }
}

/// One lock-rooted locator split into its media type and the steps inside the
/// entity.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExpandedLocator {
    pub media: String,
    pub steps: Steps,
}

/// One exact place inside a compiled lock: the entity id and the path to it.
///
/// On the wire it is the pair `[id, path]`. The first path step is always the
/// media type, so a caller can name the media type without reading the lock.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(try_from = "(String, Vec<Step>)", into = "(String, Vec<Step>)")]
pub struct TargetKey {
    pub id: String,
    pub path: Steps,
}

impl TargetKey {
    /// The media type named by the first path step.
    ///
    /// [`TryFrom`] guarantees the first step is a non-empty key, so this never
    /// fails for a value built through the public constructor.
    #[must_use]
    pub fn media_type(&self) -> &str {
        let Some(Step::Key(media)) = self.path.first() else {
            unreachable!("a target key always starts with a media type key")
        };

        media
    }
}

impl TryFrom<(String, Vec<Step>)> for TargetKey {
    type Error = LockError;

    fn try_from((id, path): (String, Vec<Step>)) -> Result<Self, Self::Error> {
        if id.is_empty() {
            return Err(invalid("target id must not be empty"));
        }

        if first_key(&path).is_none() {
            return Err(invalid(format!(
                "target path for '{id}' must start with a media type key"
            )));
        }

        validate_steps(&path)
            .map_err(|reason| invalid(format!("target path for '{id}' has {reason}")))?;

        Ok(Self { id, path })
    }
}

impl From<TargetKey> for (String, Vec<Step>) {
    fn from(key: TargetKey) -> Self {
        (key.id, key.path)
    }
}

/// Reads a dotted locator string into steps.
///
/// A segment of digits becomes a 1-based index, and any other segment stays a
/// key. An index must be at most `2^53 - 1`, the largest whole number Lua
/// numbers hold exactly. A hyphen stays part of the key, so
/// `release-group.id` reads an external document as written.
///
/// ```
/// # use datamile_lock::{Step, parse_locator};
/// assert_eq!(
///     parse_locator("album.nodes.track.1".into()).unwrap(),
///     vec![
///         Step::Key("album".into()),
///         Step::Key("nodes".into()),
///         Step::Key("track".into()),
///         Step::Index(1),
///     ]
/// );
/// ```
pub fn parse_locator(locator: Locator) -> Result<Steps, LockError> {
    match locator {
        Locator::Text(raw) => parse_text(&raw),
        Locator::Steps(steps) => {
            validate_steps(&steps)
                .map_err(|reason| invalid(format!("path has {reason}")))?;
            Ok(steps)
        }
    }
}

/// Splits a lock-rooted locator into its media type and the steps inside the
/// entity.
///
/// The split checks only that the locator is syntactically valid and starts
/// with a key. It knows no declared media types.
pub fn expand_locator(locator: Locator) -> Result<ExpandedLocator, LockError> {
    let steps = parse_locator(locator)?;
    let Some(media) = first_key(&steps).map(str::to_string) else {
        return Err(invalid(
            "a lock-rooted locator must start with a media type key",
        ));
    };

    Ok(ExpandedLocator {
        media,
        steps: steps.into_iter().skip(1).collect(),
    })
}

/// The first step as a non-empty key, when it is one.
fn first_key(steps: &[Step]) -> Option<&str> {
    match steps.first() {
        Some(Step::Key(key)) if !key.is_empty() => Some(key),
        _ => None,
    }
}

fn parse_text(raw: &str) -> Result<Steps, LockError> {
    if raw.is_empty() || raw.starts_with('.') || raw.ends_with('.') || raw.contains("..")
    {
        return Err(invalid(format!(
            "'{raw}' must not be empty or carry an empty segment"
        )));
    }

    let steps: Steps = raw
        .split('.')
        .map(parse_segment)
        .collect::<Result<_, _>>()?;
    validate_steps(&steps).map_err(|reason| invalid(format!("path has {reason}")))?;

    Ok(steps)
}

fn parse_segment(segment: &str) -> Result<Step, LockError> {
    if !segment.bytes().all(|byte| byte.is_ascii_digit()) {
        return Ok(Step::Key(segment.to_string()));
    }

    if segment.starts_with('0') {
        return Err(invalid(format!(
            "'{segment}' must be a positive index without a leading zero"
        )));
    }

    let index = segment
        .parse::<usize>()
        .map_err(|_| invalid(format!("'{segment}' is too large for an index")))?;

    if index as u64 > MAX_INDEX {
        return Err(invalid(format!(
            "'{segment}' is too large for an index; the limit is {MAX_INDEX}"
        )));
    }

    Ok(Step::Index(index))
}

/// One step syntax check shared by the parser, the lock path check and the
/// target shape. The reason is a phrase each caller puts in its own message.
fn validate_steps(steps: &[Step]) -> Result<(), String> {
    for step in steps {
        match step {
            Step::Key(key) if key.is_empty() => {
                return Err("an empty key step".to_string());
            }
            Step::Index(0) => {
                return Err("index 0; indexes start at 1".to_string());
            }
            Step::Index(index) if *index as u64 > MAX_INDEX => {
                return Err(format!("index {index} above the limit {MAX_INDEX}"));
            }
            _ => {}
        }
    }

    Ok(())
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
    path: &[Step],
) -> Result<(), LockError> {
    let Some(media) = first_key(path) else {
        return Err(invalid("target path must start with a media type key"));
    };

    if media != media_type {
        return Err(invalid(format!(
            "target path names media type '{media}', but this lock is '{media_type}'"
        )));
    }

    validate_steps(path)
        .map_err(|reason| invalid(format!("target path has {reason}")))?;

    let root = serde_json::to_value(entity)?;
    let mut current = &root;

    for step in &path[1..] {
        current = walk(current, step)?;
    }

    Ok(())
}

fn walk<'a>(current: &'a Value, step: &Step) -> Result<&'a Value, LockError> {
    match step {
        Step::Key(key) => {
            let Value::Object(map) = current else {
                return Err(invalid(format!(
                    "cannot read key '{key}' from {}",
                    value_kind(current)
                )));
            };

            map.get(key)
                .ok_or_else(|| invalid(format!("lock has no key '{key}'")))
        }
        Step::Index(index) => {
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
