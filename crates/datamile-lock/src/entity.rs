use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde::de::{self, Deserializer};
use serde::{Deserialize, Serialize, Serializer};
use serde_json::Value;

/// The unique identity of one compiled entity: its media type and entity dir.
///
/// One directory may hold `<media_type>.lock.json` for several media types, so
/// the directory alone never identifies an entity.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct EntityKey {
    pub media_type: String,
    /// Always canonicalized before storage or comparison.
    pub dir: PathBuf,
}

/// Root entity of one compiled lock.
///
/// Field declaration order is the serialized key order: a reader meets `id`,
/// then its directory, then everything a hook produced.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct EntityLock {
    #[serde(deserialize_with = "non_empty_id")]
    pub id: String,
    pub location: EntityLocation,
    #[serde(default, skip_serializing_if = "Tags::is_empty")]
    pub tags: Tags,
    #[serde(default, skip_serializing_if = "Info::is_empty")]
    pub info: Info,
    #[serde(default, skip_serializing_if = "Objects::is_empty")]
    pub objects: Objects,
    #[serde(default, skip_serializing_if = "Images::is_empty")]
    pub images: Images,
    #[serde(default, skip_serializing_if = "Nodes::is_empty")]
    pub nodes: Nodes,
}

fn non_empty_id<'de, D>(deserializer: D) -> Result<String, D::Error>
where
    D: Deserializer<'de>,
{
    let id = String::deserialize(deserializer)?;
    if id.is_empty() {
        return Err(de::Error::custom("entity id must not be empty, got \"\""));
    }

    Ok(id)
}

impl EntityLock {
    /// The first non-virtual node location path that is not absolute.
    pub(crate) fn relative_node_path(&self) -> Option<&Path> {
        self.nodes.relative_location_path()
    }

    /// The first stored image source path that breaks the absolute-path rule,
    /// with its namespace.
    pub(crate) fn relative_image_source(&self) -> Option<(&str, &Path)> {
        self.images
            .relative_source()
            .or_else(|| self.nodes.relative_image_source())
    }
}

/// One child node of an entity or of another node.
///
/// A node without a location is virtual: it exists only in the lock.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct NodeLock {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub location: Option<Location>,
    #[serde(default, skip_serializing_if = "Tags::is_empty")]
    pub tags: Tags,
    #[serde(default, skip_serializing_if = "Info::is_empty")]
    pub info: Info,
    #[serde(default, skip_serializing_if = "Objects::is_empty")]
    pub objects: Objects,
    #[serde(default, skip_serializing_if = "Images::is_empty")]
    pub images: Images,
    #[serde(default, skip_serializing_if = "Nodes::is_empty")]
    pub nodes: Nodes,
}

impl NodeLock {
    /// A node with no location and no data carries nothing a reader can use, so
    /// normalization prunes it.
    #[must_use]
    pub(crate) fn is_empty(&self) -> bool {
        self.location.is_none()
            && self.tags.is_empty()
            && self.info.is_empty()
            && self.objects.is_empty()
            && self.images.is_empty()
            && self.nodes.is_empty()
    }
}

/// The directory a lock was compiled from.
///
/// Only a `dir` is accepted: a lock whose root location is a file could never
/// answer where its own relative paths start. The path stays private because an
/// absolute path is the invariant, not a suggestion. [`crate::LockFile::parse`]
/// checks that a stored path is absolute.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EntityLocation {
    path: PathBuf,
}

/// The one wire word an entity root location may carry.
const DIR_KIND: &str = "dir";

impl EntityLocation {
    #[must_use]
    pub fn path(&self) -> &Path {
        &self.path
    }
}

impl Serialize for EntityLocation {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        #[derive(Serialize)]
        struct Wire<'a> {
            kind: &'static str,
            path: &'a Path,
        }

        Wire {
            kind: DIR_KIND,
            path: &self.path,
        }
        .serialize(serializer)
    }
}

impl<'de> Deserialize<'de> for EntityLocation {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        struct Wire {
            kind: String,
            path: PathBuf,
        }

        let wire = Wire::deserialize(deserializer)?;
        if wire.kind != DIR_KIND {
            return Err(de::Error::custom(format!(
                "entity location kind must be '{DIR_KIND}', got '{}'",
                wire.kind
            )));
        }

        Ok(Self { path: wire.path })
    }
}

/// Where one node lives. A dir carries no stats: writing the lock bumps its
/// mtime, so any recorded value would change on every compile.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "lowercase")]
pub enum Location {
    Dir {
        path: PathBuf,
    },
    File {
        path: PathBuf,
        byte_size: u64,
        mtime: u64,
    },
}

/// One tag value: a single scalar or a homogeneous list of scalars.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(untagged)]
pub(crate) enum TagValue {
    Scalar(TagScalar),
    List(Vec<TagScalar>),
}

impl TagValue {
    /// `None` means the value is empty and must be omitted, not rejected.
    fn try_from_value(value: Value) -> Result<Option<Self>, String> {
        match value {
            Value::Array(items) => {
                let mut scalars = Vec::with_capacity(items.len());
                for item in items {
                    if let Some(scalar) = TagScalar::try_from_value(item)? {
                        scalars.push(scalar);
                    }
                }
                if scalars.is_empty() {
                    return Ok(None);
                }
                if !same_kind(&scalars) {
                    return Err("tag lists must be homogeneous".to_string());
                }

                Ok(Some(Self::List(scalars)))
            }
            Value::Object(map) if map.is_empty() => Ok(None),
            Value::Object(_) => Err("nested tables are not tag values".to_string()),
            scalar => Ok(TagScalar::try_from_value(scalar)?.map(Self::Scalar)),
        }
    }
}

/// One scalar a tag may hold.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(untagged)]
pub(crate) enum TagScalar {
    String(String),
    Int(i64),
    Float(f64),
    Bool(bool),
}

impl TagScalar {
    fn text(&self) -> String {
        match self {
            Self::String(text) => text.clone(),
            Self::Int(number) => number.to_string(),
            Self::Float(number) => {
                // The JSON form keeps a whole float as `"2.0"` instead of `"2"`.
                serde_json::Number::from_f64(*number)
                    .expect("a parsed tag float is finite")
                    .to_string()
            }
            Self::Bool(flag) => flag.to_string(),
        }
    }

    /// `None` for a value that is dropped from a list: `nil` and `""`.
    fn try_from_value(value: Value) -> Result<Option<Self>, String> {
        match value {
            Value::Null => Ok(None),
            Value::String(text) if text.is_empty() => Ok(None),
            Value::String(text) => Ok(Some(Self::String(text))),
            Value::Bool(flag) => Ok(Some(Self::Bool(flag))),
            Value::Number(number) => number_to_scalar(&number).map(Some),
            Value::Array(_) | Value::Object(_) => {
                Err("tag values must be scalars or scalar lists".to_string())
            }
        }
    }
}

fn number_to_scalar(number: &serde_json::Number) -> Result<TagScalar, String> {
    if let Some(int) = number.as_i64() {
        return Ok(TagScalar::Int(int));
    }
    if number.as_u64().is_some() {
        return Err("integer tag exceeds the i64 range".to_string());
    }

    let Some(float) = number.as_f64() else {
        return Err("tag number is neither an integer nor a float".to_string());
    };
    if !float.is_finite() {
        return Err("tag numbers must be finite".to_string());
    }

    Ok(TagScalar::Float(float))
}

fn same_kind(scalars: &[TagScalar]) -> bool {
    let Some(first) = scalars.first() else {
        return true;
    };
    let kind = first.kind();

    scalars.iter().all(|scalar| scalar.kind() == kind)
}

/// Lua has one number type, so integer and float share a kind here: `{ 1, 2.5 }`
/// is a numeric list, not a mixed one. Text and booleans stay separate.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ScalarKind {
    Number,
    Text,
    Bool,
}

impl TagScalar {
    const fn kind(&self) -> ScalarKind {
        match self {
            Self::Int(_) | Self::Float(_) => ScalarKind::Number,
            Self::String(_) => ScalarKind::Text,
            Self::Bool(_) => ScalarKind::Bool,
        }
    }
}

/// Every tag of one entity or node, keyed by name.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Tags(BTreeMap<String, TagValue>);

impl Tags {
    #[must_use]
    pub(crate) fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// The tag's single scalar as text, or `None` when it is absent, a list or
    /// a boolean.
    ///
    /// A list and a boolean have no one text, so a caller that needs one value
    /// gets none instead of a guess. Numbers render the way they do on the
    /// wire: `7` becomes `"7"` and `2.5` stays `"2.5"`.
    #[must_use]
    pub fn text(&self, name: &str) -> Option<String> {
        let TagValue::Scalar(scalar) = self.0.get(name)? else {
            return None;
        };

        match scalar {
            TagScalar::Bool(_) => None,
            TagScalar::String(_) | TagScalar::Int(_) | TagScalar::Float(_) => {
                Some(scalar.text())
            }
        }
    }

    /// The tag's whole non-negative number, or `None` when it is absent or not
    /// one.
    ///
    /// A numeric string counts, so a hand-written lock still reads. A float, a
    /// boolean and a list do not: rounding one would change the track number a
    /// client sees.
    #[must_use]
    pub fn number(&self, name: &str) -> Option<u64> {
        match self.0.get(name)? {
            TagValue::Scalar(TagScalar::Int(number)) => u64::try_from(*number).ok(),
            TagValue::Scalar(TagScalar::String(text)) => text.parse().ok(),
            TagValue::Scalar(TagScalar::Float(_) | TagScalar::Bool(_))
            | TagValue::List(_) => None,
        }
    }
}

impl Serialize for Tags {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        self.0.serialize(serializer)
    }
}

impl<'de> Deserialize<'de> for Tags {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let raw = BTreeMap::<String, Value>::deserialize(deserializer)?;
        let mut tags = BTreeMap::new();

        for (name, value) in raw {
            let bad_value = value.to_string();
            match TagValue::try_from_value(value) {
                Ok(Some(tag)) => {
                    tags.insert(name, tag);
                }
                Ok(None) => {}
                Err(reason) => {
                    return Err(de::Error::custom(format!(
                        "tag '{name}': {reason}, got {bad_value}"
                    )));
                }
            }
        }

        Ok(Self(tags))
    }
}

/// One info value: a typed scalar or a homogeneous list of scalars.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(untagged)]
pub(crate) enum InfoValue {
    Scalar(InfoScalar),
    List(Vec<InfoScalar>),
}

impl InfoValue {
    fn try_from_value(value: Value) -> Result<Self, String> {
        if info_is_empty(&value) {
            return Err("info values must not be empty".to_string());
        }

        match value {
            Value::Array(items) => {
                let mut scalars = Vec::with_capacity(items.len());
                for item in items {
                    if matches!(item, Value::Array(_) | Value::Object(_)) {
                        return Err("nested tables are not info values".to_string());
                    }
                    scalars.push(InfoScalar::try_from_value(item)?);
                }
                if !same_info_kind(&scalars) {
                    return Err("info lists must be homogeneous".to_string());
                }

                Ok(Self::List(scalars))
            }
            Value::Object(_) => Err("nested tables are not info values".to_string()),
            scalar => Ok(Self::Scalar(InfoScalar::try_from_value(scalar)?)),
        }
    }
}

/// One scalar an info field may hold.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(untagged)]
pub(crate) enum InfoScalar {
    String(String),
    Int(i64),
    Float(f64),
    Bool(bool),
}

impl InfoScalar {
    fn try_from_value(value: Value) -> Result<Self, String> {
        match value {
            Value::String(text) if text.is_empty() => {
                Err("info values must not be empty".to_string())
            }
            Value::String(text) => Ok(Self::String(text)),
            Value::Bool(flag) => Ok(Self::Bool(flag)),
            Value::Number(number) => number_to_info_scalar(&number),
            Value::Null => Err("info values must not be empty".to_string()),
            Value::Array(_) | Value::Object(_) => {
                Err("nested tables are not info values".to_string())
            }
        }
    }

    const fn kind(&self) -> InfoKind {
        match self {
            Self::Int(_) | Self::Float(_) => InfoKind::Number,
            Self::String(_) => InfoKind::Text,
            Self::Bool(_) => InfoKind::Bool,
        }
    }
}

/// 2^63 as a float: the exclusive upper bound for signed 64-bit integers.
const INFO_I64_UPPER_BOUND: f64 = 9_223_372_036_854_775_808.0;

/// Returns the reason one Info number fails its rule, or `None` when it fits.
///
/// The rule applies to finite doubles and to whole numbers that must fit in
/// signed 64 bits.
#[must_use]
pub fn info_number_error(number: f64) -> Option<&'static str> {
    if !number.is_finite() {
        return Some("info numbers must be finite");
    }
    if number.fract() == 0.0
        && (number <= i64::MIN as f64 || number >= INFO_I64_UPPER_BOUND)
    {
        return Some("integer info exceeds the i64 range");
    }

    None
}

/// Returns the reason one Info name fails its rule, or `None` when it fits.
#[must_use]
pub fn info_name_error(name: &str) -> Option<&'static str> {
    if name.is_empty() {
        return Some("must be a non-empty string");
    }
    if !name
        .chars()
        .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_')
    {
        return Some("must match [a-z0-9_]+");
    }
    if !name.chars().any(|c| c.is_ascii_lowercase() || c == '_') {
        return Some("must not be all digits");
    }

    None
}

fn number_to_info_scalar(number: &serde_json::Number) -> Result<InfoScalar, String> {
    if let Some(int) = number.as_i64() {
        return Ok(InfoScalar::Int(int));
    }
    if number.as_u64().is_some() {
        return Err("integer info exceeds the i64 range".to_string());
    }

    let Some(float) = number.as_f64() else {
        return Err("info numbers must be finite".to_string());
    };
    if let Some(reason) = info_number_error(float) {
        return Err(reason.to_string());
    }

    Ok(InfoScalar::Float(float))
}

fn info_is_empty(value: &Value) -> bool {
    match value {
        Value::Null => true,
        Value::String(text) => text.is_empty(),
        Value::Array(items) => items.is_empty() || items.iter().any(info_is_empty),
        Value::Object(map) => map.is_empty() || map.values().any(info_is_empty),
        Value::Bool(_) | Value::Number(_) => false,
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum InfoKind {
    Number,
    Text,
    Bool,
}

fn same_info_kind(scalars: &[InfoScalar]) -> bool {
    let Some(first) = scalars.first() else {
        return true;
    };
    let kind = first.kind();

    scalars.iter().all(|scalar| scalar.kind() == kind)
}

/// Every info field of one entity or node, keyed by name.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Info(BTreeMap<String, InfoValue>);

impl Info {
    #[must_use]
    pub(crate) fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// Returns a string unchanged, an integer as decimal text, or a float in
    /// JSON number form. A boolean and a list have no scalar text.
    #[must_use]
    pub fn text(&self, name: &str) -> Option<String> {
        match self.0.get(name)? {
            InfoValue::Scalar(InfoScalar::String(text)) => Some(text.clone()),
            InfoValue::Scalar(InfoScalar::Int(number)) => Some(number.to_string()),
            InfoValue::Scalar(InfoScalar::Float(number)) => Some(
                serde_json::Number::from_f64(*number)
                    .expect("a parsed info float is finite")
                    .to_string(),
            ),
            InfoValue::Scalar(InfoScalar::Bool(_)) | InfoValue::List(_) => None,
        }
    }

    /// Returns a non-negative whole number from an integer or an ASCII digit
    /// string within the signed 64-bit range. Other kinds are absent.
    #[must_use]
    pub fn number(&self, name: &str) -> Option<u64> {
        match self.0.get(name)? {
            InfoValue::Scalar(InfoScalar::Int(number)) => u64::try_from(*number).ok(),
            InfoValue::Scalar(InfoScalar::String(text)) => {
                if text.is_empty() || !text.bytes().all(|byte| byte.is_ascii_digit()) {
                    return None;
                }
                let parsed = text.parse::<u64>().ok()?;

                i64::try_from(parsed).is_ok().then_some(parsed)
            }
            InfoValue::Scalar(InfoScalar::Float(_) | InfoScalar::Bool(_))
            | InfoValue::List(_) => None,
        }
    }
}

impl Serialize for Info {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        self.0.serialize(serializer)
    }
}

impl<'de> Deserialize<'de> for Info {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let raw = BTreeMap::<String, Value>::deserialize(deserializer)?;
        let mut info = BTreeMap::new();

        for (name, value) in raw {
            if let Some(reason) = info_name_error(&name) {
                return Err(de::Error::custom(format!("info name '{name}': {reason}")));
            }
            let bad_value = value.to_string();
            match InfoValue::try_from_value(value) {
                Ok(info_value) => {
                    info.insert(name, info_value);
                }
                Err(reason) => {
                    return Err(de::Error::custom(format!(
                        "info.{name}: {reason}, got {bad_value}"
                    )));
                }
            }
        }

        Ok(Self(info))
    }
}

/// Free-form objects a hook produced, normalized for byte stability.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Objects(BTreeMap<String, Value>);

impl Objects {
    #[must_use]
    pub(crate) fn new(objects: BTreeMap<String, Value>) -> Self {
        let mut objects = Self(objects);
        objects.normalize();

        objects
    }

    #[must_use]
    pub(crate) fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    #[must_use]
    pub fn get(&self, name: &str) -> Option<&Value> {
        self.0.get(name)
    }

    fn normalize(&mut self) {
        for value in self.0.values_mut() {
            normalize_value(value);
        }
        self.0.retain(|_, value| !is_empty_value(value));
    }
}

impl Serialize for Objects {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        self.0.serialize(serializer)
    }
}

impl<'de> Deserialize<'de> for Objects {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        Ok(Self::new(BTreeMap::deserialize(deserializer)?))
    }
}

fn normalize_value(value: &mut Value) {
    match value {
        Value::Object(map) => {
            for child in map.values_mut() {
                normalize_value(child);
            }
            map.retain(|_, child| !is_empty_value(child));

            let mut entries: Vec<(String, Value)> =
                std::mem::take(map).into_iter().collect();
            entries.sort_by(|(a, _), (b, _)| a.cmp(b));
            map.extend(entries);
        }
        Value::Array(items) => {
            for item in items.iter_mut() {
                normalize_value(item);
            }
            items.retain(|item| !is_empty_value(item));
        }
        _ => {}
    }
}

fn is_empty_value(value: &Value) -> bool {
    match value {
        Value::String(text) => text.is_empty(),
        Value::Null => true,
        Value::Object(map) => map.is_empty(),
        Value::Array(items) => items.is_empty(),
        _ => false,
    }
}

/// Image namespaces of one entity or node: each list is compiled in order.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Images(BTreeMap<String, Vec<ImageEntry>>);

impl Images {
    /// Builds the map from already rendered entries.
    ///
    /// A namespace whose list is empty is dropped: it would serialize as `[]`,
    /// and every reader would then have to skip it on its own.
    #[must_use]
    pub fn from_map(images: BTreeMap<String, Vec<ImageEntry>>) -> Self {
        let mut images = images;
        images.retain(|_, entries| !entries.is_empty());

        Self(images)
    }

    #[must_use]
    pub(crate) fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    #[must_use]
    pub fn get(&self, namespace: &str) -> Option<&Vec<ImageEntry>> {
        self.0.get(namespace)
    }

    pub fn iter(&self) -> impl Iterator<Item = (&String, &Vec<ImageEntry>)> {
        self.0.iter()
    }

    /// The first stored image source path that breaks the absolute-path rule,
    /// with its namespace.
    fn relative_source(&self) -> Option<(&str, &Path)> {
        for (namespace, entries) in &self.0 {
            for entry in entries {
                let path = &entry.source.file.path;
                if !path.is_absolute() {
                    return Some((namespace.as_str(), path.as_path()));
                }
            }
        }

        None
    }
}

impl Serialize for Images {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        self.0.serialize(serializer)
    }
}

impl<'de> Deserialize<'de> for Images {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        Ok(Self::from_map(BTreeMap::deserialize(deserializer)?))
    }
}

/// One rendered image master, addressed by content.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ImageEntry {
    pub address: String,
    pub width: u32,
    pub height: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub edit: Option<ImageEdit>,
    pub source: ImageSource,
}

/// The resize a master went through. `datamile-lock` keeps the codec names as
/// plain strings so it never depends on the image crate.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ImageEdit {
    pub fit: String,
    pub filter: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ImageSource {
    pub file: ImageSourceFile,
}

/// The file a master was rendered from.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ImageSourceFile {
    pub path: PathBuf,
    pub byte_size: u64,
    pub mtime: u64,
}

/// Child node lists keyed by node name. The compiled order inside each list is
/// preserved: it is the order `sort` or `select` decided.
#[allow(
    clippy::derive_partial_eq_without_eq,
    reason = "a node carries scalar fields, and a float is not `Eq`"
)]
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Nodes(BTreeMap<String, Vec<NodeLock>>);

impl Nodes {
    /// The first node location path that is not absolute.
    pub(crate) fn relative_location_path(&self) -> Option<&Path> {
        for (_, items) in self.iter() {
            for node in items {
                if let Some(location) = &node.location {
                    let path = match location {
                        Location::Dir { path } | Location::File { path, .. } => path,
                    };
                    if !path.is_absolute() {
                        return Some(path);
                    }
                }

                if let Some(path) = node.nodes.relative_location_path() {
                    return Some(path);
                }
            }
        }

        None
    }

    /// Builds the map from already converted nodes.
    ///
    /// A node with no location and no data carries nothing a reader can use,
    /// so it is pruned here and the namespace it emptied is dropped with it.
    #[must_use]
    pub fn from_map(nodes: BTreeMap<String, Vec<NodeLock>>) -> Self {
        let mut nodes = nodes;
        for entries in nodes.values_mut() {
            entries.retain(|node| !node.is_empty());
        }
        nodes.retain(|_, entries| !entries.is_empty());

        Self(nodes)
    }

    #[must_use]
    pub(crate) fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    pub fn iter(&self) -> impl Iterator<Item = (&String, &Vec<NodeLock>)> {
        self.0.iter()
    }

    /// The first node image source path that breaks the absolute-path rule,
    /// with its namespace.
    fn relative_image_source(&self) -> Option<(&str, &Path)> {
        for items in self.0.values() {
            for node in items {
                if let Some(found) = node.images.relative_source() {
                    return Some(found);
                }

                if let Some(found) = node.nodes.relative_image_source() {
                    return Some(found);
                }
            }
        }

        None
    }
}

impl Serialize for Nodes {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        self.0.serialize(serializer)
    }
}

impl<'de> Deserialize<'de> for Nodes {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        Ok(Self::from_map(BTreeMap::deserialize(deserializer)?))
    }
}
