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
    #[must_use]
    pub fn addr(&self) -> String {
        format!("{}:{}", self.host, self.port)
    }

    /// Applies `MPD_HOST` / `MPD_PORT` overrides on top of the Lua config.
    #[must_use]
    pub fn with_env_overrides(mut self) -> Self {
        if let Ok(host) = std::env::var("MPD_HOST")
            && !host.is_empty()
        {
            self.host = host;
        }
        if let Ok(port) = std::env::var("MPD_PORT")
            && let Ok(port) = port.parse()
        {
            self.port = port;
        }
        self
    }

    /// Checks the `mpd` block before a configuration load can finish.
    ///
    /// When MPD is enabled, `music_directory` is required and must be an
    /// absolute path. When MPD is disabled, the value is optional and any
    /// value is accepted.
    pub fn validate(&self) -> Result<(), String> {
        if !self.enabled {
            return Ok(());
        }

        let Some(raw) = self.music_directory.as_deref() else {
            return Err(
                "mpd.music_directory is required when mpd.enabled is true".to_string()
            );
        };

        if !Path::new(raw).is_absolute() {
            return Err(format!(
                "mpd.music_directory must be an absolute path, got '{raw}'"
            ));
        }

        Ok(())
    }

    /// The configured music directory as an absolute path.
    ///
    /// A canonical path is returned when the directory already exists, so a
    /// configured path with `..` or a symlink compares equal to the canonical
    /// Location paths the index stores. A missing directory keeps the
    /// configured absolute path.
    pub fn music_directory_path(&self) -> Result<PathBuf, String> {
        let raw = self
            .music_directory
            .as_deref()
            .ok_or_else(|| "mpd.music_directory is not configured".to_string())?;
        let path = PathBuf::from(raw);

        match path.canonicalize() {
            Ok(canonical) => Ok(canonical),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(path),
            Err(error) => Err(format!(
                "cannot resolve mpd.music_directory '{}': {error}",
                path.display()
            )),
        }
    }
}
