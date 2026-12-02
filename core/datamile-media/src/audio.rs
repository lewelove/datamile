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

#[derive(Serialize, Deserialize)]
pub(crate) struct AudioMetadata {
    path: PathBuf,
    tags: HashMap<String, serde_json::Value>,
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

fn extract_tags(
    tagged_file: &lofty::file::TaggedFile,
    tags: &mut HashMap<String, serde_json::Value>,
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

        match tags.get_mut(&key) {
            Some(serde_json::Value::String(existing_str)) => {
                if existing_str != value {
                    let prev = existing_str.clone();
                    tags.insert(
                        key,
                        serde_json::Value::Array(vec![
                            serde_json::Value::String(prev),
                            serde_json::Value::String(value.to_string()),
                        ]),
                    );
                }
            }
            Some(serde_json::Value::Array(arr)) => {
                if !arr.iter().any(|v| v.as_str() == Some(value)) {
                    arr.push(serde_json::Value::String(value.to_string()));
                }
            }
            _ => {
                tags.insert(key, serde_json::Value::String(value.to_string()));
            }
        }
    }
}
