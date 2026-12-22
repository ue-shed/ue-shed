//! Filesystem, process, and protocol ownership for Unreal asset operations.
//!
//! The library exposes typed request/event boundary models. The `uasset` executable adapts the
//! library to human compatibility commands and the bounded NDJSON process seam.

mod cancellation;
mod code_layer;
mod direct_executor;
mod json_lines;
mod legacy;
mod legacy_composed;
mod legacy_diff;
mod legacy_index;
mod legacy_mesh_audit;
mod legacy_query;
mod package_text_columns;
mod point_reader;
pub mod protocol;
mod protocol_adapter;
pub mod protocol_result;
mod reader_memory;

#[doc(hidden)]
pub mod package_text_test_support {
    pub use crate::package_text_columns::{AudienceRule, Columns, Stored, write_staged};
}

#[cfg(test)]
use uasset_parser::{archive, package, version};
#[cfg(test)]
#[allow(dead_code)]
#[path = "../../uasset-parser/src/test_support.rs"]
mod test_support;

pub fn run(arguments: impl Iterator<Item = std::ffi::OsString>) -> u8 {
    let arguments: Vec<_> = arguments.collect();
    match arguments.first().and_then(|value| value.to_str()) {
        Some("protocol") => protocol_adapter::run(),
        Some("protocol-session") => protocol_adapter::run_session(),
        Some("game-text-engine") => {
            eprintln!("uasset: game-text-engine moved to the sibling game-text-engine executable.");
            2
        }
        _ => legacy::run(arguments),
    }
}
pub use protocol_result::{ResultFrame, SavedAssetInspection};
