//! Audio tag and stream physics probing for `d.fs.read_audio`.

use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use lofty::config::ParseOptions;
use lofty::file::AudioFile;
use lofty::prelude::*;
use lofty::probe::Probe;
use lofty::tag::{ItemValue, TagType};
use serde::{Deserialize, Serialize};

#[cfg(test)]
mod tests;

/// Cache entry key: the stdlib `d.fs` reader name for audio files.
const AUDIO_READER_KEY: &str = "read_audio";

/// One probed tag value: one string, or the distinct strings seen for a
/// repeated tag.
///
/// The untagged form serializes to the same JSON as the old value tree, so
/// object cache files and the Lua conversion keep their shape: a single value
/// stays a string, and a repeated key becomes an array of strings.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(untagged)]
pub(crate) enum AudioTagValue {
    One(String),
    Many(Vec<String>),
}

#[derive(Serialize, Deserialize)]
pub(crate) struct AudioMetadata {
    path: PathBuf,
    tags: HashMap<String, AudioTagValue>,
    physics: AudioPhysics,
}

#[derive(Serialize, Deserialize)]
struct AudioPhysics {
    file_size: u64,
    mtime: u64,
    duration_ms: u64,
    sample_rate: u32,
    bit_depth: Option<u8>,
    channels: u8,
    audio_bitrate: u32,
    overall_bitrate: u32,
    format: String,
}

fn sanitize_key(key: &str) -> String {
    let mut out = String::new();
    let mut last_was_under = false;
    for c in key.chars() {
        if c.is_ascii_alphanumeric() {
            out.push(c.to_ascii_lowercase());
            last_was_under = false;
        } else if !last_was_under {
            out.push('_');
            last_was_under = true;
        }
    }
    out.trim_matches('_').to_string()
}

fn probe_file(path: &Path) -> Result<AudioMetadata> {
    let metadata = fs::metadata(path)?;
    let tagged_file = Probe::open(path)
        .context("Failed to open audio file")?
        .options(ParseOptions::new().read_cover_art(false))
        .guess_file_type()
        .context("Failed to guess file type")?
        .read()
        .context("Failed to read audio metadata")?;

    if tagged_file.file_type() == lofty::file::FileType::Flac
        && tagged_file.contains_tag_type(TagType::Id3v2)
    {
        log::warn!(
            "ID3v2 tag encountered in FLAC (incompatible with standards): {}",
            path.display()
        );
    }

    let physics = extract_physics(&metadata, &tagged_file);

    let mut tags = HashMap::new();
    extract_tags(&tagged_file, &mut tags);

    Ok(AudioMetadata {
        path: path.to_path_buf(),
        tags,
        physics,
    })
}

/// Reads audio metadata through the disk cache for a path that is already
/// canonical.
pub(crate) fn probe_file_cached_canonical(
    canon_path: &Path,
    cache_root: &Path,
) -> Result<AudioMetadata> {
    datamile_cache::read_or_compute_cached_canonical(
        canon_path,
        cache_root,
        AUDIO_READER_KEY,
        probe_file,
    )
}

fn extract_physics(
    metadata: &std::fs::Metadata,
    tagged_file: &lofty::file::TaggedFile,
) -> AudioPhysics {
    let file_size = metadata.len();
    let mtime = metadata
        .modified()
        .unwrap_or(std::time::SystemTime::UNIX_EPOCH)
        .duration_since(std::time::SystemTime::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs();

    let properties = tagged_file.properties();
    let file_type = tagged_file.file_type();

    AudioPhysics {
        file_size,
        mtime,
        duration_ms: u64::try_from(properties.duration().as_millis()).unwrap_or(u64::MAX),
        sample_rate: properties.sample_rate().unwrap_or(0),
        bit_depth: properties.bit_depth(),
        channels: properties.channels().unwrap_or(0),
        audio_bitrate: properties.audio_bitrate().unwrap_or(0),
        overall_bitrate: properties.overall_bitrate().unwrap_or(0),
        format: format!("{file_type:?}"),
    }
}

/// Adds one probed value, promoting a repeated key to a list of distinct
/// values.
///
/// A tag file may repeat a key, for example one `genre` item per genre. The
/// first value stays a plain string, so a single tag reads the same as before.
fn insert_tag(tags: &mut HashMap<String, AudioTagValue>, key: String, value: &str) {
    match tags.get_mut(&key) {
        Some(AudioTagValue::One(existing)) => {
            if existing == value {
                return;
            }

            // Take the old string, then replace the whole entry. The take must
            // come first: `insert` needs the borrow to end, and a cloned string
            // would copy text the map is about to drop.
            let previous = std::mem::take(existing);
            tags.insert(key, AudioTagValue::Many(vec![previous, value.to_string()]));
        }
        Some(AudioTagValue::Many(values)) => {
            if !values.iter().any(|seen| seen == value) {
                values.push(value.to_string());
            }
        }
        None => {
            tags.insert(key, AudioTagValue::One(value.to_string()));
        }
    }
}

fn extract_tags(
    tagged_file: &lofty::file::TaggedFile,
    tags: &mut HashMap<String, AudioTagValue>,
) {
    let Some(tag) = tagged_file
        .primary_tag()
        .or_else(|| tagged_file.first_tag())
    else {
        return;
    };

    let source_tag_type = tag.tag_type();
    for item in tag.items() {
        let item_key = item.key();
        let key_raw = item_key.map_key(TagType::VorbisComments).map_or_else(
            || {
                item_key
                    .map_key(source_tag_type)
                    .map_or_else(|| format!("{item_key:?}"), ToString::to_string)
            },
            ToString::to_string,
        );

        let key = sanitize_key(&key_raw);
        let value_raw = match item.value() {
            ItemValue::Text(text) | ItemValue::Locator(text) => text.as_str(),
            ItemValue::Binary(_) => continue,
        };

        let value = value_raw.trim();
        if key.is_empty() || value.is_empty() {
            continue;
        }

        insert_tag(tags, key, value);
    }
}
