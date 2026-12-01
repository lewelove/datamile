pub mod io;
pub mod paths;
pub mod scan;
mod self_writes;
pub mod serde_conv;

#[cfg(test)]
mod tests;

pub use io::{
    FileMeta, HashMode, blake3_string, calculate_blake3_address, file_meta,
    format_blake3_string, read_file_info, write_atomic, write_atomic_declared,
};
pub use paths::{
    ResolvedFileLocation, expand_path, rel_path, resolve_file_location, resolve_path,
};
pub use scan::{has_extension, is_matching_extension, scan_files_by_extension};
pub use self_writes::SelfWrites;
pub use serde_conv::{json_to_toml, toml_to_json};
