use std::collections::BTreeMap;
use std::net::{IpAddr, Ipv6Addr};
use std::path::{Path, PathBuf};

use datamile_mpd::MpdConfig;
use serde::{Deserialize, Serialize};

pub(crate) const DEFAULT_CACHE_DIR: &str = "~/.cache/datamile";
pub(crate) const DEFAULT_STATE_DIR: &str = "~/.local/share/datamile";
const IPV4_PREFIX_MAX: u8 = 32;
const IPV6_PREFIX_MAX: u8 = 128;

/// Port used when the config leaves `server.port` at 0.
pub const DEFAULT_PORT: u16 = 8000;

/// `server.port` falls back to the default when configuration leaves it at 0.
#[must_use]
pub const fn default_port(configured: u16) -> u16 {
    if configured == 0 {
        DEFAULT_PORT
    } else {
        configured
    }
}

/// The whole surface of `d.config`. Every key and section is declared here, so
/// a typo fails the config instead of being carried along unused.
#[derive(Debug, Deserialize, Serialize, Clone, Default)]
#[serde(default, deny_unknown_fields)]
pub struct DomainConfig {
    pub storage: StorageConfig,
    pub server: ServerConfig,
    pub mpd: MpdConfig,
    pub compiler: CompilerConfig,
}

#[derive(Debug, Deserialize, Serialize, Clone)]
#[serde(default, deny_unknown_fields)]
pub struct ServerConfig {
    pub host: String,
    pub port: u16,
    /// Extra hostnames or `ip/prefix` CIDR blocks allowed to reach the daemon,
    /// on top of the built-in loopback and `192.168.0.0/16` allowlist.
    pub allowed_origins: Vec<String>,
}

impl ServerConfig {
    /// `host` is bound as an address, so it must parse as one. An allowlist
    /// entry is compared against request hosts, so each one must be a hostname
    /// or an address the guard can parse.
    pub fn validate(&self) -> Result<(), String> {
        if self.host.parse::<IpAddr>().is_err() {
            return Err(format!("server.host '{}' is not an IP address", self.host));
        }

        for entry in &self.allowed_origins {
            if !is_host_or_cidr(entry) {
                return Err(format!(
                    "server.allowed_origins entry '{entry}' is not a hostname or ip/prefix CIDR"
                ));
            }
        }
        Ok(())
    }
}

impl Default for ServerConfig {
    fn default() -> Self {
        Self {
            host: "127.0.0.1".to_string(),
            port: DEFAULT_PORT,
            allowed_origins: Vec::new(),
        }
    }
}

fn is_host_or_cidr(entry: &str) -> bool {
    if entry.is_empty() {
        return false;
    }

    if let Some((address, prefix)) = entry.split_once('/') {
        let Ok(address) = address.parse::<IpAddr>() else {
            return false;
        };
        let max = if address.is_ipv4() {
            IPV4_PREFIX_MAX
        } else {
            IPV6_PREFIX_MAX
        };
        return prefix.parse::<u8>().is_ok_and(|prefix| prefix <= max);
    }

    if entry.parse::<IpAddr>().is_ok() {
        return true;
    }

    // Brackets wrap an IPv6 literal (`[::1]`) and nothing else. A port never
    // belongs here: the guard strips request ports before it compares.
    if let Some(inner) = entry
        .strip_prefix('[')
        .and_then(|inner| inner.strip_suffix(']'))
    {
        return inner.parse::<Ipv6Addr>().is_ok();
    }

    !entry.is_empty()
        && entry
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_'))
}

#[derive(Debug, Deserialize, Serialize, Clone)]
#[serde(default, deny_unknown_fields)]
pub struct StorageConfig {
    pub cache: String,
    pub state: String,
}

impl StorageConfig {
    /// The cache root, resolved against the config directory.
    pub(crate) fn cache_root(&self, config_dir: &Path) -> PathBuf {
        resolve_dir(&self.cache, DEFAULT_CACHE_DIR, config_dir)
    }

    /// The state root, resolved against the config directory.
    pub(crate) fn state_root(&self, config_dir: &Path) -> PathBuf {
        resolve_dir(&self.state, DEFAULT_STATE_DIR, config_dir)
    }
}

/// An empty setting takes the default; any other value resolves against the
/// config directory.
fn resolve_dir(configured: &str, default: &str, config_dir: &Path) -> PathBuf {
    if configured.is_empty() {
        datamile_fs::expand_path(default)
    } else {
        datamile_fs::resolve_path(configured, config_dir)
    }
}

impl Default for StorageConfig {
    fn default() -> Self {
        Self {
            cache: DEFAULT_CACHE_DIR.to_string(),
            state: DEFAULT_STATE_DIR.to_string(),
        }
    }
}

/// Compilation knobs; `jobs = nil` means the available parallelism.
#[derive(Debug, Deserialize, Serialize, Clone, Default)]
#[serde(default, deny_unknown_fields)]
pub struct CompilerConfig {
    pub jobs: Option<usize>,
}

/// Declared media types per canonical action name, as validated before any
/// `label`/`description` callback runs. An empty list means a generic action.
pub(crate) type ActionDeclarations = BTreeMap<String, Vec<String>>;

/// One `label`/`description` pair resolved for one media type.
#[derive(Debug, Deserialize, Serialize, Clone, Default)]
pub struct ActionPresentation {
    pub label: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
}

/// One action after its presentation callbacks were evaluated. A generic action
/// carries `label`/`description` directly; a scoped one carries `media`.
#[derive(Debug, Deserialize, Serialize, Clone, Default)]
pub struct ActionEntry {
    pub label: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub media: Option<BTreeMap<String, ActionPresentation>>,
}

pub type ActionMap = BTreeMap<String, ActionEntry>;

/// The runtime table passed to `run`. `lock` and `media` are absent when the
/// action runs targetless.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ActionCtx {
    pub lock: Option<serde_json::Value>,
    pub media: Option<String>,
    pub options: Vec<String>,
    pub isatty: bool,
}

#[derive(Debug, Deserialize, Serialize, Clone, Default)]
pub struct InterfaceDef {
    pub label: String,
    #[serde(default)]
    pub description: Option<String>,
}
