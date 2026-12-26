use std::net::IpAddr;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

const DEFAULT_HOST: &str = "127.0.0.1";
const DEFAULT_PORT: u16 = 6600;

/// MPD transport settings declared under `d.config({ mpd = { ... } })`.
///
/// `music_directory` must match MPD's own setting: MPD URIs are the locks'
/// absolute paths with this base subtracted.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct MpdConfig {
    pub enabled: bool,
    pub host: String,
    pub port: u16,
    pub music_directory: Option<String>,
}

impl Default for MpdConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            host: DEFAULT_HOST.to_string(),
            port: DEFAULT_PORT,
            music_directory: None,
        }
    }
}

impl MpdConfig {
    /// `host:port`, the address the actor and one-shot queries connect to.
    ///
    /// An IPv6 literal is bracketed so the port stays separate.
    #[must_use]
    pub fn addr(&self) -> String {
        match self.host.parse::<IpAddr>() {
            Ok(IpAddr::V6(ip)) => format!("[{ip}]:{}", self.port),
            _ => format!("{}:{}", self.host, self.port),
        }
    }

    /// Validates the block and stores the canonical music directory.
    ///
    /// `host` is validated whether MPD is enabled or disabled. When MPD is
    /// enabled, the stored path is canonical, so every later translation uses
    /// the same base. A disabled MPD keeps its directory value unchanged.
    pub fn canonicalize_music_directory(&mut self) -> Result<(), String> {
        validate_host(&self.host)?;

        if !self.enabled {
            return Ok(());
        }

        let path = self.configured_music_directory()?.to_path_buf();
        let canonical = resolve_music_directory(&path)?;
        let text = canonical.to_str().ok_or_else(|| {
            format!(
                "mpd.music_directory is not valid UTF-8: {}",
                canonical.display()
            )
        })?;
        self.music_directory = Some(text.to_string());

        Ok(())
    }

    /// The configured music directory as a canonical absolute path.
    pub fn music_directory_path(&self) -> Result<PathBuf, String> {
        let path = self.configured_music_directory()?;

        resolve_music_directory(path)
    }

    fn configured_music_directory(&self) -> Result<&Path, String> {
        let raw = self.music_directory.as_deref().ok_or_else(|| {
            if self.enabled {
                "mpd.music_directory is required when mpd.enabled is true".to_string()
            } else {
                "mpd.music_directory is not configured".to_string()
            }
        })?;

        let path = Path::new(raw);
        if !path.is_absolute() {
            return Err(format!(
                "mpd.music_directory must be an absolute path, got '{raw}'"
            ));
        }

        Ok(path)
    }
}

/// Checks one MPD host name or address.
fn validate_host(host: &str) -> Result<(), String> {
    let valid_name = !host.is_empty()
        && host
            .chars()
            .all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '-' | '.'));

    if valid_name || host.parse::<IpAddr>().is_ok() {
        return Ok(());
    }

    Err(format!(
        "mpd.host '{host}' is not a non-empty hostname or IP address"
    ))
}

/// Canonicalizes one absolute music directory and names the key on failure.
fn resolve_music_directory(path: &Path) -> Result<PathBuf, String> {
    let canonical = path.canonicalize().map_err(|error| {
        format!(
            "mpd.music_directory '{}' cannot be resolved: {error}",
            path.display()
        )
    })?;

    if canonical.to_str().is_none() {
        return Err(format!(
            "mpd.music_directory is not valid UTF-8: {}",
            canonical.display()
        ));
    }

    Ok(canonical)
}
