use std::fmt;
use std::net::{IpAddr, Ipv6Addr};
use std::path::{Path, PathBuf};
use std::str::FromStr;

use datamile_mpd::MpdConfig;
use serde::{Deserialize, Serialize};

pub(crate) const DEFAULT_CACHE_DIR: &str = "~/.cache/datamile";
pub(crate) const DEFAULT_STATE_DIR: &str = "~/.local/share/datamile";
const IPV4_PREFIX_MAX: u8 = 32;
const IPV6_PREFIX_MAX: u8 = 128;
const BITS_PER_BYTE: u8 = 8;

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
    pub allowed_origins: Vec<AllowedOrigin>,
}

impl ServerConfig {
    /// `host` is bound as an address, so it must parse as one. An allowlist
    /// entry is parsed when the config is read, so a bad one fails the load
    /// before this runs.
    pub fn validate(&self) -> Result<(), String> {
        if self.host.parse::<IpAddr>().is_err() {
            return Err(format!("server.host '{}' is not an IP address", self.host));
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

/// One parsed `server.allowed_origins` entry.
///
/// A hostname is compared against a request host, and an address or CIDR block
/// is compared against a request IP. Parsing happens once at config load, so
/// the request guard never re-reads the text.
///
/// The text form prints a bare address when the prefix covers the whole
/// address, so `10.0.0.5/32` reads back as `10.0.0.5`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub enum AllowedOrigin {
    Host(String),
    Cidr(IpAddr, u8),
}

impl AllowedOrigin {
    /// Whether `ip` falls inside this address or CIDR block.
    ///
    /// A hostname matches no address. A prefix longer than the address width
    /// matches nothing, so a hand-built value cannot mean "every address".
    #[must_use]
    pub fn allows(&self, ip: IpAddr) -> bool {
        let Self::Cidr(network, prefix) = self else {
            return false;
        };

        match (network, ip) {
            (IpAddr::V4(network), IpAddr::V4(ip)) => {
                *prefix <= IPV4_PREFIX_MAX
                    && masked(u32::from(*network), *prefix)
                        == masked(u32::from(ip), *prefix)
            }
            (IpAddr::V6(network), IpAddr::V6(ip)) => {
                *prefix <= IPV6_PREFIX_MAX
                    && masked_bytes(&network.octets(), *prefix)
                        == masked_bytes(&ip.octets(), *prefix)
            }
            _ => false,
        }
    }
}

/// `value` with every bit below `prefix` cleared.
fn masked(value: u32, prefix: u8) -> u32 {
    if prefix == 0 {
        return 0;
    }

    value & (u32::MAX << (u32::BITS - u32::from(prefix)))
}

/// `value` with every bit below `prefix` cleared, byte by byte.
///
/// A prefix that ends inside a byte keeps the high bits of that byte and
/// clears the rest, so `/12` keeps the first four bits of the second byte.
fn masked_bytes(value: &[u8], prefix: u8) -> Vec<u8> {
    let mut out = value.to_vec();
    let full = usize::from(prefix / BITS_PER_BYTE);
    let bits = prefix % BITS_PER_BYTE;

    if full < out.len() {
        if bits == 0 {
            out[full..].fill(0);
        } else {
            out[full] &= 0xFF << (BITS_PER_BYTE - bits);
            out[full + 1..].fill(0);
        }
    }

    out
}

impl FromStr for AllowedOrigin {
    type Err = String;

    fn from_str(entry: &str) -> Result<Self, Self::Err> {
        let invalid = || {
            format!(
                "server.allowed_origins entry '{entry}' is not a hostname or ip/prefix CIDR"
            )
        };

        if entry.is_empty() {
            return Err(invalid());
        }

        // Brackets wrap an IPv6 literal and nothing else. A port never belongs
        // here: the guard strips request ports before it compares.
        if let Some(inner) = entry
            .strip_prefix('[')
            .and_then(|inner| inner.strip_suffix(']'))
        {
            let address = inner.parse::<Ipv6Addr>().map_err(|_| invalid())?;
            return Ok(Self::Cidr(IpAddr::V6(address), IPV6_PREFIX_MAX));
        }

        if let Some((address, prefix)) = entry.split_once('/') {
            let address = address.parse::<IpAddr>().map_err(|_| invalid())?;
            let prefix = prefix.parse::<u8>().map_err(|_| invalid())?;

            if prefix > prefix_max(address) {
                return Err(invalid());
            }

            return Ok(Self::Cidr(address, prefix));
        }

        if let Ok(address) = entry.parse::<IpAddr>() {
            return Ok(Self::Cidr(address, prefix_max(address)));
        }

        let is_hostname = entry
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_'));

        if is_hostname {
            Ok(Self::Host(entry.to_string()))
        } else {
            Err(invalid())
        }
    }
}

fn prefix_max(address: IpAddr) -> u8 {
    if address.is_ipv4() {
        IPV4_PREFIX_MAX
    } else {
        IPV6_PREFIX_MAX
    }
}

impl TryFrom<String> for AllowedOrigin {
    type Error = String;

    fn try_from(entry: String) -> Result<Self, Self::Error> {
        entry.parse()
    }
}

impl From<AllowedOrigin> for String {
    fn from(origin: AllowedOrigin) -> Self {
        origin.to_string()
    }
}

impl fmt::Display for AllowedOrigin {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Host(name) => formatter.write_str(name),
            Self::Cidr(address, prefix) if *prefix == prefix_max(*address) => {
                write!(formatter, "{address}")
            }
            Self::Cidr(address, prefix) => write!(formatter, "{address}/{prefix}"),
        }
    }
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

impl CompilerConfig {
    /// Rejects a worker count this machine cannot run.
    ///
    /// A count above the available parallelism cannot be honoured: the pass
    /// would run at the machine's limit while the config says otherwise, and
    /// nothing would report the difference. Rejecting it keeps the config and
    /// the run in agreement.
    pub fn validate(&self) -> Result<(), String> {
        validate_jobs(self.jobs)
    }
}

/// The number of threads this machine runs at once.
#[must_use]
pub fn available_threads() -> usize {
    std::thread::available_parallelism().map_or(1, std::num::NonZero::get)
}

/// Rejects a requested worker count that this machine cannot run.
///
/// The config and every command-line override go through this one rule, so a
/// count is either runnable or reported, never quietly reduced.
pub fn validate_jobs(jobs: Option<usize>) -> Result<(), String> {
    let Some(jobs) = jobs else {
        return Ok(());
    };

    let available = available_threads();
    if jobs == 0 {
        return Err(format!(
            "jobs is 0, but a pass needs at least 1 of this machine's {available} threads"
        ));
    }

    if jobs > available {
        return Err(format!(
            "jobs is {jobs}, but this machine runs {available} threads at once"
        ));
    }

    Ok(())
}

/// What a client shows for one action. A missing field means the client keeps
/// its own fallback text.
#[derive(Debug, Deserialize, Serialize, Clone, Default, PartialEq, Eq)]
pub struct ActionDef {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
}

/// Every declared action, in declaration order.
pub type ActionMap = indexmap::IndexMap<String, ActionDef>;

#[derive(Debug, Deserialize, Serialize, Clone, Default)]
pub struct InterfaceDef {
    pub label: String,
    #[serde(default)]
    pub description: Option<String>,
}
