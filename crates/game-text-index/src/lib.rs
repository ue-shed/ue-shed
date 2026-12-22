//! Game Text column encoding and shared-store mechanics, used by the native IO build capability.
//! Native IO owns transport; this library never reads Unreal projects or launches editors.
#[cfg(all(test, feature = "heap-counting"))]
#[global_allocator]
static HEAP: process_metrics::CountingAllocator = process_metrics::CountingAllocator;
mod bounded_intern;
#[cfg(feature = "engine")]
pub mod contract;
mod error;
pub use error::{Error, ErrorCode};
#[cfg(feature = "engine")]
pub mod batch;
#[cfg(feature = "benchmark-timings")]
pub mod benchmark_timings;
pub mod builder;
#[cfg(feature = "engine")]
mod cache;
mod dependency_graph;
pub mod dictionary;
#[cfg(feature = "engine")]
mod dictionary_image;
pub mod disk_changes;
#[cfg(feature = "engine")]
pub mod engine;
#[cfg(feature = "engine")]
mod engine_aggregate;
#[cfg(feature = "engine")]
mod engine_asset_types;
#[cfg(feature = "engine")]
mod engine_changes;
#[cfg(feature = "engine")]
mod engine_detail;
#[cfg(feature = "engine")]
mod engine_evidence;
#[cfg(feature = "engine")]
mod engine_export;
#[cfg(feature = "engine")]
mod engine_focus;
#[cfg(feature = "engine")]
mod engine_line;
#[cfg(feature = "engine")]
mod engine_match;
#[cfg(feature = "engine")]
mod engine_page;
#[cfg(feature = "engine")]
mod engine_places;
#[cfg(feature = "engine")]
mod engine_query;
#[cfg(feature = "engine")]
mod engine_reader;
#[cfg(feature = "engine")]
mod engine_related;
#[cfg(feature = "engine")]
mod engine_rollup;
#[cfg(feature = "engine")]
mod engine_rows;
#[cfg(feature = "engine")]
mod engine_search;
#[cfg(feature = "engine")]
mod engine_similar;
#[cfg(feature = "engine")]
mod engine_summary;
#[cfg(feature = "engine")]
mod engine_text;
#[cfg(feature = "engine")]
mod engine_types;
#[cfg(feature = "engine")]
mod engine_where;
pub mod join;
mod join_columns;
#[cfg(test)]
#[cfg(feature = "engine")]
mod join_fact_tests;
pub mod join_incremental;
mod join_marks;
mod join_places;
mod join_policy;
mod join_query;
#[cfg(test)]
#[cfg(feature = "engine")]
mod join_resource_tests;
mod json_value;
mod layer_reuse;
#[cfg(feature = "engine")]
mod line_break;
pub mod localization;
#[cfg(feature = "engine")]
pub mod rules;
pub mod scan_timings;
#[cfg(feature = "engine")]
pub mod session;
#[cfg(feature = "engine")]
mod sink;
#[cfg(feature = "engine")]
mod sink_corpus;
#[cfg(feature = "engine")]
mod sink_lines;
#[cfg(feature = "engine")]
#[rustfmt::skip]
mod line_break_tables;
mod package_delta;
mod package_evidence;
pub mod package_text_compare;
pub mod package_text_contract;
pub mod package_text_plan;
pub mod point_compare;
mod point_localization;
pub mod points;
pub mod snapshot;
pub mod store;
mod summary_state;
pub mod text_file_compare;
#[cfg(feature = "engine")]
mod text_problem;
mod text_trigrams;
#[cfg(feature = "engine")]
#[rustfmt::skip]
mod text_problem_rules;
pub mod wtf8;

pub type Result<T> = std::result::Result<T, Error>;

pub fn require(ok: bool, message: impl Into<Error>) -> Result<()> {
    if ok { Ok(()) } else { Err(message.into()) }
}

#[cfg(test)]
pub(crate) fn test_directory(kind: &str) -> std::path::PathBuf {
    std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .ancestors()
        .nth(2)
        .expect("crate is in the workspace crates directory")
        .join("test-results/rust-index")
        .join(format!("{kind}-{}", store::token()))
}

mod source_patch;
