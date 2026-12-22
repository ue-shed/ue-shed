//! Process adapter for the versioned UAsset IO protocol.
//!
//! The adapter keeps the process boundary small and typed. Human command presentation remains in
//! `legacy`; every protocol operation is executed by the native direct executors and serialized
//! only at this process-output boundary.

use std::io::{self, BufRead, Read, Write};
use std::sync::{OnceLock, mpsc};
use std::thread;
use std::time::{Duration, Instant};

use serde::Serialize;
use serde_json::{Value, json};

use crate::cancellation::CancellationToken;
use crate::direct_executor;
#[cfg(debug_assertions)]
use crate::protocol::decode_event;
use crate::protocol::{Contract, Operation, Request, ResultFrame, decode_request_frame};
use crate::protocol_result::SavedAssetPackageTextEvent;
#[cfg(test)]
use crate::protocol_result::{
    InspectionStatus, SavedAsset, SavedAssetDecodeError, SavedAssetDecodeErrorKind,
    SavedAssetInspection, SavedBone, SavedCurveKey, SavedCurveRow, SavedEnumEntry,
    SavedPackageSummary, SavedPackageVersion, SavedProperty, SavedPropertyMapEntry,
    SavedPropertyValue, SavedStringTableEntry, SavedStructField, SavedTableRow, TextHistory,
};

const EXIT_SUCCESS: u8 = 0;
const EXIT_MALFORMED: u8 = 2;
const EXIT_INTERNAL: u8 = 5;
const DEFAULT_MAX_OUTPUT_BYTES: u64 = 10 * 1024 * 1024 * 1024;
const MAX_REQUEST_BYTES: usize = 4 * 1024 * 1024;
const MAX_PACKAGE_TEXT_FRAME_BYTES: usize = 64 * 1024 * 1024;

struct BoundedJsonFrame {
    bytes: Vec<u8>,
    maximum: usize,
    exceeded: bool,
}

impl Write for BoundedJsonFrame {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        if bytes.len() > self.maximum.saturating_sub(self.bytes.len()) {
            self.exceeded = true;
            return Err(io::Error::other("package-text frame exceeds 64 MiB"));
        }
        self.bytes.extend_from_slice(bytes);
        Ok(bytes.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

pub fn run() -> u8 {
    let mut request_bytes = Vec::new();
    let mut input = io::stdin().lock().take((MAX_REQUEST_BYTES + 1) as u64);
    if let Err(error) = input.read_to_end(&mut request_bytes) {
        eprintln!("uasset protocol: could not read request: {error}");
        return EXIT_MALFORMED;
    }
    if request_bytes.len() > MAX_REQUEST_BYTES {
        eprintln!("uasset protocol: request exceeds 4 MiB");
        return EXIT_MALFORMED;
    }
    let request = match decode_request_frame(&request_bytes, MAX_REQUEST_BYTES) {
        Ok(request) => request,
        Err(error) => {
            eprintln!("uasset protocol: {error}");
            return EXIT_MALFORMED;
        }
    };
    execute_request(&request, None)
}

pub fn run_session() -> u8 {
    let stdin = io::stdin();
    let mut input = stdin.lock();
    let mut query_session = direct_executor::ProjectIndexQuerySession::default();

    loop {
        let mut request_bytes = Vec::new();
        let read = {
            let mut bounded = (&mut input).take((MAX_REQUEST_BYTES + 2) as u64);
            bounded.read_until(b'\n', &mut request_bytes)
        };
        let read = match read {
            Ok(read) => read,
            Err(error) => {
                eprintln!("uasset protocol-session: could not read request: {error}");
                return EXIT_MALFORMED;
            }
        };
        if read == 0 {
            return EXIT_SUCCESS;
        }
        while matches!(request_bytes.last(), Some(b'\n' | b'\r')) {
            request_bytes.pop();
        }
        if request_bytes.len() > MAX_REQUEST_BYTES {
            eprintln!("uasset protocol-session: request exceeds 4 MiB");
            return EXIT_MALFORMED;
        }
        #[cfg(feature = "benchmark-timings")]
        let decode_span = game_text_index::benchmark_timings::Span::new("frameDecodeValidate");
        let request = match decode_request_frame(&request_bytes, MAX_REQUEST_BYTES) {
            Ok(request) => request,
            Err(error) => {
                eprintln!("uasset protocol-session: {error}");
                return EXIT_MALFORMED;
            }
        };
        #[cfg(feature = "benchmark-timings")]
        drop(decode_span);
        let exit = execute_request(&request, Some(&mut query_session));
        #[cfg(feature = "benchmark-timings")]
        if let Err(error) = game_text_index::benchmark_timings::flush(&request.request_id) {
            eprintln!("benchmark timing output failed: {error}");
        }
        if exit != EXIT_SUCCESS {
            return exit;
        }
    }
}

fn execute_request(
    request: &Request,
    query_session: Option<&mut direct_executor::ProjectIndexQuerySession>,
) -> u8 {
    let cancellation = CancellationToken::new();
    let mut emitter = Emitter::new(request, cancellation.clone());
    if let Err(error) = emitter.emit(
        "accepted",
        json!({ "operation": operation_kind(&request.operation) }),
    ) {
        eprintln!("uasset protocol: {error}");
        return EXIT_INTERNAL;
    }
    let result = execute_direct(request, &mut emitter, &cancellation, query_session);
    let terminal = match result {
        Ok(partial) => emitter.emit(
            "completed",
            json!({ "outcome": if partial { "partial" } else { "complete" } }),
        ),
        Err(error) => {
            let mut fields = json!({
                "code": error.code,
                "message": error.message,
                "retrySafe": error.retry_safe,
            });
            if let Some(expected) = error.expected_generation {
                fields["expectedGeneration"] = Value::from(expected);
            }
            if let Some(actual) = error.actual_generation {
                fields["actualGeneration"] = Value::from(actual);
            }
            emitter.emit("failed", fields)
        }
    };
    if let Err(error) = terminal {
        eprintln!("uasset protocol: {error}");
        return EXIT_INTERNAL;
    }
    EXIT_SUCCESS
}

type Failure = direct_executor::Failure;

struct Emitter {
    contract: Contract,
    request_id: String,
    sequence: u64,
    maximum_output_bytes: u64,
    emitted_output_bytes: u64,
    cancellation: CancellationToken,
    scratch: Vec<u8>,
}

const MAX_RETAINED_SCRATCH_BYTES: usize = 4 * 1024 * 1024;

#[derive(Serialize)]
struct ResultEvent<'a, R: Serialize + ?Sized> {
    contract: &'a Contract,
    kind: &'static str,
    #[serde(rename = "requestId")]
    request_id: &'a str,
    sequence: u64,
    result: &'a R,
}

#[derive(Serialize)]
struct ExtractTextPackagesResult<'a> {
    kind: &'static str,
    event: &'a SavedAssetPackageTextEvent,
}

#[derive(Serialize)]
struct StreamingInspectResult<'a> {
    kind: &'static str,
    inspection: &'a uasset_inspection::saved_inspection::StreamingSavedInspection<'a>,
}

impl Emitter {
    fn new(request: &Request, cancellation: CancellationToken) -> Self {
        Self {
            contract: request.contract.clone(),
            request_id: request.request_id.clone(),
            sequence: 0,
            maximum_output_bytes: request
                .limits
                .maximum_output_bytes
                .unwrap_or(DEFAULT_MAX_OUTPUT_BYTES),
            emitted_output_bytes: 0,
            cancellation,
            scratch: Vec::with_capacity(4096),
        }
    }

    fn emit(&mut self, kind: &str, fields: Value) -> Result<(), String> {
        self.emit_internal(kind, fields, true)
    }

    fn emit_internal(&mut self, kind: &str, fields: Value, validate: bool) -> Result<(), String> {
        #[cfg(feature = "benchmark-timings")]
        let encode_span = game_text_index::benchmark_timings::Span::new("frameEncode");
        self.cancellation
            .checkpoint("event emission")
            .map_err(|stage| format!("operation cancelled during {stage}"))?;
        let mut object = match fields {
            Value::Object(map) => map,
            _ => return Err("protocol event fields must be an object".to_owned()),
        };
        object.insert("contract".to_owned(), contract_value(&self.contract));
        object.insert("kind".to_owned(), Value::String(kind.to_owned()));
        object.insert(
            "requestId".to_owned(),
            Value::String(self.request_id.clone()),
        );
        object.insert("sequence".to_owned(), Value::from(self.sequence));
        let value = Value::Object(object);
        self.scratch.clear();
        serde_json::to_writer(&mut self.scratch, &value)
            .map_err(|error| format!("could not serialize protocol event: {error}"))?;
        #[cfg(debug_assertions)]
        if validate {
            decode_event(&self.scratch)
                .map_err(|error| format!("internal protocol event failed validation: {error}"))?;
        }
        #[cfg(not(debug_assertions))]
        let _ = validate;
        #[cfg(feature = "benchmark-timings")]
        drop(encode_span);
        self.write_scratch_frame()
    }

    fn write_scratch_frame(&mut self) -> Result<(), String> {
        #[cfg(feature = "benchmark-timings")]
        let _span = game_text_index::benchmark_timings::Span::new("pipeWrite");
        self.scratch.push(b'\n');
        let frame_bytes = u64::try_from(self.scratch.len())
            .map_err(|_| "protocol output size overflowed".to_owned())?;
        let output_bytes = self
            .emitted_output_bytes
            .checked_add(frame_bytes)
            .ok_or_else(|| "protocol output size overflowed".to_owned())?;
        if output_bytes > self.maximum_output_bytes {
            return Err(format!(
                "protocol output exceeded configured limit of {} bytes",
                self.maximum_output_bytes
            ));
        }
        let mut stdout = io::stdout().lock();
        let result = stdout
            .write_all(&self.scratch)
            .and_then(|()| stdout.flush())
            .map_err(|error| format!("could not write protocol event: {error}"));
        if self.scratch.capacity() > MAX_RETAINED_SCRATCH_BYTES {
            self.scratch.clear();
            self.scratch.shrink_to(MAX_RETAINED_SCRATCH_BYTES);
        }
        if let Err(error) = result {
            self.cancellation.cancel();
            return Err(error);
        }
        self.emitted_output_bytes = output_bytes;
        self.cancellation
            .checkpoint("event emission")
            .map_err(|stage| format!("operation cancelled during {stage}"))?;
        self.sequence += 1;
        Ok(())
    }

    fn write_frame(&mut self, bytes: &[u8]) -> Result<(), String> {
        #[cfg(feature = "benchmark-timings")]
        let _span = game_text_index::benchmark_timings::Span::new("pipeWrite");
        let frame_bytes = u64::try_from(bytes.len())
            .map_err(|_| "protocol output size overflowed".to_owned())?
            .checked_add(1)
            .ok_or_else(|| "protocol output size overflowed".to_owned())?;
        let output_bytes = self
            .emitted_output_bytes
            .checked_add(frame_bytes)
            .ok_or_else(|| "protocol output size overflowed".to_owned())?;
        if output_bytes > self.maximum_output_bytes {
            return Err(format!(
                "protocol output exceeded configured limit of {} bytes",
                self.maximum_output_bytes
            ));
        }
        let mut stdout = io::stdout().lock();
        let result = stdout
            .write_all(bytes)
            .and_then(|()| stdout.write_all(b"\n"))
            .and_then(|()| stdout.flush())
            .map_err(|error| format!("could not write protocol event: {error}"));
        if let Err(error) = result {
            self.cancellation.cancel();
            return Err(error);
        }
        self.emitted_output_bytes = output_bytes;
        self.cancellation
            .checkpoint("event emission")
            .map_err(|stage| format!("operation cancelled during {stage}"))?;
        self.sequence += 1;
        Ok(())
    }

    fn emit_result_frame(&mut self, result: &ResultFrame) -> Result<(), Failure> {
        self.cancellation
            .checkpoint("event emission")
            .map_err(cancellation_failure)?;
        // Strict old clients must never receive newly introduced nested header keys.
        let compatible;
        let result = if self.contract.version.minor < 9
            && let Some(stripped) = legacy_header_result(result)
        {
            compatible = stripped;
            &compatible
        } else if self.contract.version.minor < 18
            && let ResultFrame::ExtractTextPackages {
                event: SavedAssetPackageTextEvent::Package { record },
            } = result
        {
            let mut record = record.clone();
            record.text_gap_counts = None;
            for gap in &mut record.gap_samples {
                gap.may_contain_text = None;
            }
            if self.contract.version.minor < 17 {
                record.package_name = None;
                record.asset_class = None;
            }
            if self.contract.version.minor < 12 {
                record.blueprint_classes.clear();
            }
            if self.contract.version.minor < 10 {
                record.gather_coverage = None;
            }
            if self.contract.version.minor < 11 {
                for occurrence in &mut record.occurrences {
                    occurrence.gather_editor_only = None;
                }
            }
            compatible = ResultFrame::ExtractTextPackages {
                event: SavedAssetPackageTextEvent::Package { record },
            };
            &compatible
        } else if self.contract.version.minor < 18
            && let ResultFrame::ExtractText {
                event:
                    crate::protocol_result::SavedAssetTextExtractionEvent::TextCoverageGap {
                        schema_version,
                        path,
                        coverage_gap,
                    },
            } = result
        {
            let mut gap = coverage_gap.clone();
            gap.may_contain_text = None;
            compatible = ResultFrame::ExtractText {
                event: crate::protocol_result::SavedAssetTextExtractionEvent::TextCoverageGap {
                    schema_version: *schema_version,
                    path: path.clone(),
                    coverage_gap: gap,
                },
            };
            &compatible
        } else if self.contract.version.minor < 26
            && let Some(stripped) = index_summary_for_minor(result, self.contract.version.minor)
        {
            compatible = stripped;
            &compatible
        } else {
            result
        };
        let error_compatible = if self.contract.version.minor < 14 {
            legacy_decode_error_result(result)
        } else {
            None
        };
        let result = error_compatible.as_ref().unwrap_or(result);
        #[cfg(feature = "benchmark-timings")]
        let encode_span = game_text_index::benchmark_timings::Span::new("frameEncode");
        if let ResultFrame::ExtractTextPackages { event: pkg_event } = result {
            let wrapped = ExtractTextPackagesResult {
                kind: "extract_text_packages",
                event: pkg_event,
            };
            let event = ResultEvent {
                contract: &self.contract,
                kind: "result",
                request_id: &self.request_id,
                sequence: self.sequence,
                result: &wrapped,
            };
            let mut frame = BoundedJsonFrame {
                bytes: Vec::new(),
                maximum: MAX_PACKAGE_TEXT_FRAME_BYTES,
                exceeded: false,
            };
            if let Err(error) = serde_json::to_writer(&mut frame, &event) {
                return Err(Failure::new(
                    if frame.exceeded {
                        "resource_limit"
                    } else {
                        "contract"
                    },
                    format!("could not serialize package-text frame: {error}"),
                    false,
                ));
            }
            #[cfg(feature = "benchmark-timings")]
            drop(encode_span);
            return self.write_frame(&frame.bytes).map_err(emission_failure);
        }
        let event = ResultEvent {
            contract: &self.contract,
            kind: "result",
            request_id: &self.request_id,
            sequence: self.sequence,
            result,
        };
        self.scratch.clear();
        serde_json::to_writer(&mut self.scratch, &event).map_err(|error| Failure {
            code: "contract".to_owned(),
            message: format!("could not serialize typed result: {error}"),
            retry_safe: false,
            ..Default::default()
        })?;
        #[cfg(feature = "benchmark-timings")]
        drop(encode_span);
        self.write_scratch_frame().map_err(emission_failure)
    }

    fn emit_streaming_inspect(
        &mut self,
        inspection: &uasset_inspection::saved_inspection::StreamingSavedInspection<'_>,
    ) -> Result<usize, Failure> {
        self.cancellation
            .checkpoint("event emission")
            .map_err(cancellation_failure)?;
        let result = StreamingInspectResult {
            kind: "inspect",
            inspection,
        };
        let event = ResultEvent {
            contract: &self.contract,
            kind: "result",
            request_id: &self.request_id,
            sequence: self.sequence,
            result: &result,
        };
        #[cfg(feature = "benchmark-timings")]
        let encode_span = game_text_index::benchmark_timings::Span::new("frameEncode");
        self.scratch.clear();
        serde_json::to_writer(&mut self.scratch, &event).map_err(|error| Failure {
            code: "contract".to_owned(),
            message: format!("could not serialize streaming inspect result: {error}"),
            retry_safe: false,
            ..Default::default()
        })?;
        #[cfg(feature = "benchmark-timings")]
        drop(encode_span);
        let len = self.scratch.len();
        self.write_scratch_frame().map_err(emission_failure)?;
        Ok(len)
    }
}

fn timings_enabled() -> bool {
    static ENABLED: OnceLock<bool> = OnceLock::new();
    *ENABLED.get_or_init(|| std::env::var_os("UE_SHED_UASSET_TIMINGS").is_some())
}

fn legacy_decode_error_result(result: &ResultFrame) -> Option<ResultFrame> {
    use crate::protocol_result::SavedAssetScanEntry;
    let strip = |inspection: &crate::protocol_result::SavedAssetInspection| {
        if !inspection
            .decode_errors
            .iter()
            .any(|error| error.field.is_some() || error.offset.is_some())
        {
            return None;
        }
        let mut stripped = inspection.clone();
        for error in &mut stripped.decode_errors {
            error.field = None;
            error.offset = None;
        }
        Some(stripped)
    };
    match result {
        ResultFrame::Inspect { inspection } => {
            strip(inspection).map(|inspection| ResultFrame::Inspect { inspection })
        }
        ResultFrame::ScanAsset {
            entry:
                SavedAssetScanEntry::Full {
                    file_bytes,
                    inspection,
                },
        } => strip(inspection).map(|inspection| ResultFrame::ScanAsset {
            entry: SavedAssetScanEntry::Full {
                file_bytes: *file_bytes,
                inspection,
            },
        }),
        _ => None,
    }
}

/// A Project Index summary without the fields introduced after `minor`, for older clients: the
/// v1.26 inventory digest, below v1.25 the omitted-diagnostic count and change total, and below
/// v1.23 the mount points and change report.
fn index_summary_for_minor(result: &ResultFrame, minor: u32) -> Option<ResultFrame> {
    let strip = |summary: &crate::protocol_result::ProjectIndexSummary| {
        let mut summary = summary.clone();
        summary.inventory_digest = None;
        if minor < 25 {
            summary.omitted_diagnostics = 0;
            if let Some(changes) = &mut summary.changes {
                changes.total = None;
            }
        }
        if minor < 23 {
            summary.mounts.clear();
            summary.changes = None;
        }
        summary
    };
    match result {
        ResultFrame::ProjectIndexSummary { summary } => Some(ResultFrame::ProjectIndexSummary {
            summary: strip(summary),
        }),
        ResultFrame::ProjectIndexStatus {
            status: crate::protocol_result::ProjectIndexStatusPayload::Ready { summary },
        } => Some(ResultFrame::ProjectIndexStatus {
            status: crate::protocol_result::ProjectIndexStatusPayload::Ready {
                summary: strip(summary),
            },
        }),
        _ => None,
    }
}

fn legacy_header_result(result: &ResultFrame) -> Option<ResultFrame> {
    use crate::protocol_result::{
        ProjectIndexDictionaryItem, ProjectIndexItem, SavedAssetScanEntry,
    };
    match result {
        ResultFrame::ScanAsset {
            entry: SavedAssetScanEntry::Header { file_bytes, header },
        } => {
            let mut header = header.clone();
            header.package.header_data = None;
            Some(ResultFrame::ScanAsset {
                entry: SavedAssetScanEntry::Header {
                    file_bytes: *file_bytes,
                    header,
                },
            })
        }
        ResultFrame::ProjectIndexPage { page } => {
            let mut page = page.clone();
            for item in &mut page.items {
                if let ProjectIndexItem::Header { header_data, .. } = item {
                    *header_data = None;
                }
            }
            Some(ResultFrame::ProjectIndexPage { page })
        }
        ResultFrame::ProjectIndexDictionaryPage { page } => {
            let mut page = page.clone();
            for item in &mut page.items {
                if let ProjectIndexDictionaryItem::Header { header_data, .. } = item {
                    *header_data = None;
                }
            }
            Some(ResultFrame::ProjectIndexDictionaryPage { page })
        }
        _ => None,
    }
}

fn contract_value(contract: &Contract) -> Value {
    json!({
        "name": contract.name,
        "version": { "major": contract.version.major, "minor": contract.version.minor },
    })
}

fn operation_kind(operation: &Operation) -> &'static str {
    match operation {
        Operation::GameTextIndex { .. } => "game_text_index",
        Operation::Inspect { .. } => "inspect",
        Operation::Blueprint { .. } => "blueprint",
        Operation::LevelSequence { .. } => "level_sequence",
        Operation::CompareBlueprints { .. } => "compare_blueprints",
        Operation::Authoring { .. } => "authoring",
        Operation::PackageHeader { .. } => "package_header",
        Operation::Scan { .. } => "scan",
        Operation::ExtractText { .. } => "extract_text",
        Operation::ExtractTextPackages { .. } => "extract_text_packages",
        Operation::ExtractTexture { .. } => "extract_texture",
        Operation::ExtractAssets { .. } => "extract_assets",
        Operation::SavedWorld { .. } => "saved_world",
        Operation::ProjectIndexStatus { .. } => "project_index_status",
        Operation::ProjectIndexRefresh { .. } => "project_index_refresh",
        Operation::ProjectIndexRebuild { .. } => "project_index_rebuild",
        Operation::ProjectIndexImport { .. } => "project_index_import",
        Operation::ProjectIndexQuery { .. } => "project_index_query",
        Operation::ProjectIndexCount { .. } => "project_index_count",
    }
}

fn execute_direct(
    request: &Request,
    emitter: &mut Emitter,
    cancellation: &CancellationToken,
    mut query_session: Option<&mut direct_executor::ProjectIndexQuerySession>,
) -> Result<bool, Failure> {
    if query_session.is_some()
        && !matches!(
            &request.operation,
            Operation::Inspect { .. }
                | Operation::Blueprint { .. }
                | Operation::CompareBlueprints { .. }
                | Operation::LevelSequence { .. }
                | Operation::Authoring { .. }
                | Operation::PackageHeader { .. }
                | Operation::ProjectIndexQuery { .. }
                | Operation::ProjectIndexCount { .. }
                | Operation::ProjectIndexStatus { .. }
                | Operation::ProjectIndexRefresh { .. }
                | Operation::ProjectIndexRebuild { .. }
                | Operation::ProjectIndexImport { .. }
                | Operation::GameTextIndex { .. }
        )
    {
        return Err(Failure::new(
            "unsupported_session_operation",
            "protocol-session accepts inspect, blueprint, compare_blueprints, authoring, package_header, and project index query/count/status/refresh/rebuild/import operations",
            false,
        ));
    }
    match &request.operation {
        Operation::GameTextIndex { request: build } => {
            let outcome = if let (
                Some(session),
                game_text_index::builder::BuildRequest::PlanPackages {
                    configuration,
                    request,
                },
            ) = (query_session.as_deref_mut(), build)
            {
                let started = std::time::Instant::now();
                let digest = session.package_text_inventory_digest(request)?;
                if let Some(digest_ref) = digest.as_deref() {
                    match session.game_text.try_plan_packages_unchanged(
                        configuration,
                        request,
                        digest_ref,
                    ) {
                        Ok(Some(mut outcome)) => {
                            outcome
                                .stage_seconds
                                .insert("plan.catalog".into(), started.elapsed().as_secs_f64());
                            Ok(outcome)
                        }
                        Ok(None) => match session.try_plan_packages_delta(
                            configuration,
                            request,
                            digest_ref,
                        ) {
                            Ok(Some(mut outcome)) => {
                                outcome
                                    .stage_seconds
                                    .insert("plan.catalog".into(), started.elapsed().as_secs_f64());
                                Ok(outcome)
                            }
                            Ok(None) => {
                                let inventory = session.package_text_inventory(request)?;
                                let catalog = started.elapsed().as_secs_f64();
                                session
                                    .game_text
                                    .plan_packages_with_digest(
                                        configuration,
                                        request,
                                        inventory,
                                        Some(digest_ref),
                                    )
                                    .map(|mut outcome| {
                                        outcome
                                            .stage_seconds
                                            .insert("plan.catalog".into(), catalog);
                                        outcome
                                    })
                            }
                            Err(error) => Err(error),
                        },
                        Err(error) => Err(error),
                    }
                } else {
                    let inventory = session.package_text_inventory(request)?;
                    let catalog = started.elapsed().as_secs_f64();
                    session
                        .game_text
                        .plan_packages_with_digest(configuration, request, inventory, None)
                        .map(|mut outcome| {
                            outcome.stage_seconds.insert("plan.catalog".into(), catalog);
                            outcome
                        })
                }
            } else if let (
                Some(session),
                game_text_index::builder::BuildRequest::PublishCode {
                    configuration,
                    request,
                },
            ) = (query_session.as_deref_mut(), build)
            {
                crate::code_layer::publish(&mut session.game_text, configuration, request)
            } else if let (
                Some(_),
                game_text_index::builder::BuildRequest::ReadPoint {
                    configuration,
                    request,
                },
            ) = (query_session.as_deref_mut(), build)
            {
                crate::point_reader::read(configuration, request)
            } else if let (
                Some(session),
                game_text_index::builder::BuildRequest::DiskChanges {
                    configuration,
                    request,
                },
            ) = (query_session.as_deref_mut(), build)
            {
                direct_executor::check_disk(
                    &mut session.disk_checks,
                    configuration,
                    request,
                    cancellation,
                )
            } else if let Some(session) = query_session {
                session
                    .game_text
                    .execute_with_progress(build, &mut |completed, total| {
                        emit_progress(emitter, completed as u64, "reading", Some(total as u64))
                            .map_err(|_| {
                                game_text_index::Error::new(
                                    game_text_index::ErrorCode::Io,
                                    "Localization progress output failed.",
                                )
                            })
                    })
            } else if matches!(build, game_text_index::builder::BuildRequest::Capabilities) {
                game_text_index::builder::BuildSession::default().execute(build)
            } else {
                return Err(Failure::new(
                    "unsupported_session_operation",
                    "Game Text writes require protocol-session",
                    false,
                ));
            }
            .map_err(|error| {
                Failure::new(
                    game_text_index::builder::failure_code(&error),
                    error.to_string(),
                    false,
                )
            })?;
            if matches!(build, game_text_index::builder::BuildRequest::Join { .. })
                && outcome
                    .join
                    .as_ref()
                    .is_some_and(|join| join.strategy.as_deref() == Some("full"))
            {
                let diagnostics = game_text_index::join_incremental::diagnostics();
                if let Some(reason) = diagnostics["fallback"].as_str() {
                    emitter.emit("diagnostic", json!({
                        "code": format!("game_text_index_join_fallback.{reason}"),
                        "message": "The native join selected a full rebuild because incremental eligibility was not satisfied.",
                        "severity": "info"
                    })).map_err(emission_failure)?;
                }
            }
            emit_typed_result(
                emitter,
                &ResultFrame::GameTextIndex {
                    outcome: Box::new(outcome),
                },
            )?;
            Ok(false)
        }
        Operation::Inspect { asset_path } => {
            if asset_path == "-" {
                return Err(Failure {
                    code: "io".to_owned(),
                    message: "protocol inspection does not support stdin asset input".to_owned(),
                    retry_safe: false,
                    ..Default::default()
                });
            }
            let record_timings = timings_enabled();
            let t0 = record_timings.then(Instant::now);
            direct_executor::checkpoint(cancellation, "read")?;
            let bytes = std::fs::read(asset_path).map_err(|error| Failure {
                code: "io".to_owned(),
                message: format!("could not read asset {asset_path}: {error}"),
                retry_safe: true,
                ..Default::default()
            })?;
            let t1 = record_timings.then(Instant::now);
            direct_executor::checkpoint(cancellation, "read")?;
            direct_executor::checkpoint(cancellation, "parsing")?;
            let package = uasset_parser::Package::parse(&bytes).map_err(|error| {
                let code = match error.kind() {
                    uasset_parser::PackageErrorKind::MalformedData => "malformed_data",
                    uasset_parser::PackageErrorKind::ResourceLimit => "resource_limit",
                    uasset_parser::PackageErrorKind::UnsupportedFormat => "unsupported_format",
                    uasset_parser::PackageErrorKind::UnsupportedVersion => "unsupported_version",
                    uasset_parser::PackageErrorKind::UnsupportedCapability => {
                        "unsupported_capability"
                    }
                };
                Failure::new(code, error.detail().to_owned(), false)
            })?;
            let t2 = record_timings.then(Instant::now);
            direct_executor::checkpoint(cancellation, "parsing")?;
            let view = uasset_inspection::saved_inspection::StreamingSavedInspection::new(
                asset_path,
                &bytes,
                &package,
                None,
                emitter.contract.version.minor >= 14,
            )
            .map_err(|error| Failure::new(error.code, error.message, error.retry_safe))?;
            let frame_bytes = emitter.emit_streaming_inspect(&view)?;
            let t3 = record_timings.then(Instant::now);
            if let (Some(t0), Some(t1), Some(t2), Some(t3)) = (t0, t1, t2, t3) {
                eprintln!(
                    "{{\"uasset_timings\":{{\"op\":\"inspect\",\"file_bytes\":{},\"exports\":{},\"frame_bytes\":{},\"read_ms\":{:.3},\"parse_ms\":{:.3},\"decode_serialize_write_ms\":{:.3},\"total_ms\":{:.3}}}}}",
                    bytes.len(),
                    package.exports.len(),
                    frame_bytes,
                    t1.duration_since(t0).as_secs_f64() * 1000.0,
                    t2.duration_since(t1).as_secs_f64() * 1000.0,
                    t3.duration_since(t2).as_secs_f64() * 1000.0,
                    t3.duration_since(t0).as_secs_f64() * 1000.0,
                );
            }
            Ok(view.is_partial())
        }
        Operation::Blueprint { asset_path } => {
            let output = direct_executor::blueprint_with_cancellation(asset_path, cancellation)?;
            for diagnostic in &output.diagnostics {
                emit_diagnostic(emitter, diagnostic)?;
            }
            emit_typed_result(
                emitter,
                &ResultFrame::Blueprint {
                    blueprint: output.blueprint,
                },
            )?;
            Ok(output.partial)
        }
        Operation::CompareBlueprints {
            before,
            after,
            offset,
            limit,
        } => {
            let output = direct_executor::compare_blueprints_with_cancellation(
                before.as_deref(),
                after.as_deref(),
                *offset,
                *limit,
                cancellation,
            )?;
            for diagnostic in &output.diagnostics {
                emit_diagnostic(emitter, diagnostic)?;
            }
            let partial = output.comparison.partial.before || output.comparison.partial.after;
            emit_typed_result(
                emitter,
                &ResultFrame::BlueprintComparison {
                    comparison: output.comparison,
                },
            )?;
            Ok(partial)
        }
        Operation::LevelSequence { asset_path } => {
            let output =
                direct_executor::level_sequence_with_cancellation(asset_path, cancellation)?;
            for diagnostic in &output.diagnostics {
                emit_diagnostic(emitter, diagnostic)?;
            }
            emit_typed_result(
                emitter,
                &ResultFrame::LevelSequence {
                    sequence: output.sequence,
                },
            )?;
            Ok(output.partial)
        }
        Operation::Authoring { asset_path } => {
            let (snapshot, partial) =
                direct_executor::authoring_with_cancellation(asset_path, cancellation)?;
            emit_typed_result(emitter, &ResultFrame::Authoring { snapshot })?;
            Ok(partial)
        }
        Operation::PackageHeader {
            asset_path,
            file_bytes,
            package_path,
        } => {
            let outcome = direct_executor::package_header_with_cancellation(
                asset_path,
                *file_bytes,
                package_path.as_deref(),
                cancellation,
            )?;
            emit_typed_result(emitter, &ResultFrame::PackageHeader { outcome })?;
            Ok(false)
        }
        Operation::Scan { selection, .. } => {
            let empty_paths = selection.paths.as_deref() == Some(&[]);
            if !empty_paths {
                emit_progress(emitter, 0, "discovering", None)?;
            }
            let output = direct_executor::scan_with_cancellation(request, cancellation)?;
            if !empty_paths {
                emit_progress(
                    emitter,
                    0,
                    "inspecting",
                    Some(output.summary.scanned_assets),
                )?;
            }
            for diagnostic in &output.diagnostics {
                emit_diagnostic(emitter, diagnostic)?;
            }
            for entry in output.inventory {
                emit_typed_result(emitter, &ResultFrame::ScanInventory { entry })?;
            }
            for entry in output.entries {
                emit_typed_result(emitter, &ResultFrame::ScanAsset { entry })?;
            }
            let scanned_assets = output.summary.scanned_assets;
            emit_typed_result(
                emitter,
                &ResultFrame::ScanSummary {
                    summary: output.summary,
                },
            )?;
            if !empty_paths {
                emit_progress(emitter, scanned_assets, "emitting", Some(scanned_assets))?;
            }
            Ok(output.partial)
        }
        Operation::ExtractText { selection }
        | Operation::ExtractTextPackages { selection, .. }
        | Operation::ExtractTexture { selection }
        | Operation::ExtractAssets { selection, .. } => {
            let empty_paths = selection.paths.as_deref() == Some(&[]);
            if !empty_paths {
                emit_progress(emitter, 0, "discovering", None)?;
            }
            let output =
                direct_executor::extract_streaming(
                    request,
                    cancellation,
                    &mut |event| match event {
                        direct_executor::ProjectionStreamEvent::Result(result) => {
                            emit_typed_result(emitter, result)
                        }
                        direct_executor::ProjectionStreamEvent::Progress { completed, total } => {
                            if empty_paths {
                                Ok(())
                            } else {
                                emit_progress(emitter, completed, "inspecting", Some(total))
                            }
                        }
                    },
                )?;
            for diagnostic in &output.diagnostics {
                emit_diagnostic(emitter, diagnostic)?;
            }
            for result in output.results {
                emit_typed_result(emitter, &result)?;
            }
            let scanned_assets = output.summary.scanned_assets;
            if !empty_paths {
                emit_progress(emitter, scanned_assets, "emitting", Some(scanned_assets))?;
            }
            Ok(output.partial)
        }
        Operation::SavedWorld { .. } => {
            let output = execute_saved_world(request, emitter, cancellation)?;
            let scanned_packages = output.world.summary.scanned_packages;
            let partial = output.partial;
            emit_typed_result(
                emitter,
                &ResultFrame::SavedWorld {
                    world: output.world,
                },
            )?;
            emit_progress(
                emitter,
                scanned_packages,
                "emitting",
                Some(scanned_packages),
            )?;
            Ok(partial)
        }
        Operation::ProjectIndexStatus {
            cache_root,
            project_root,
            plugins,
        } => {
            let catalog = direct_executor::open_catalog_for_status(
                cache_root,
                project_root,
                index_scope(*plugins),
                query_session
                    .as_deref_mut()
                    .map(|session| &mut session.verified_snapshots),
            )?;
            let status = direct_executor::project_index_status_protocol(&catalog);
            emit_typed_result(emitter, &ResultFrame::ProjectIndexStatus { status })?;
            Ok(false)
        }
        Operation::ProjectIndexRefresh {
            cache_root,
            project_root,
            plugins,
            changes,
            maximum_changes,
            changed_paths,
        } => execute_project_index_refresh(
            emitter,
            cancellation,
            cache_root,
            project_root,
            query_session
                .as_deref_mut()
                .map(|session| &mut session.verified_snapshots),
            direct_executor::RefreshOptions {
                scope: index_scope(*plugins),
                rebuild: false,
                changes: *changes,
                maximum_changes: change_limit(*maximum_changes),
                changed_paths: changed_paths.clone().unwrap_or_default(),
                import: None,
            },
        ),
        Operation::ProjectIndexRebuild {
            cache_root,
            project_root,
            plugins,
            changes,
            maximum_changes,
        } => execute_project_index_refresh(
            emitter,
            cancellation,
            cache_root,
            project_root,
            query_session
                .as_deref_mut()
                .map(|session| &mut session.verified_snapshots),
            direct_executor::RefreshOptions {
                scope: index_scope(*plugins),
                rebuild: true,
                changes: *changes,
                maximum_changes: change_limit(*maximum_changes),
                changed_paths: Vec::new(),
                import: None,
            },
        ),
        Operation::ProjectIndexImport {
            cache_root,
            project_root,
            plugins,
            changes,
            maximum_changes,
            snapshot_path,
            changed_paths_file,
            only_read_only,
            force,
        } => execute_project_index_refresh(
            emitter,
            cancellation,
            cache_root,
            project_root,
            query_session
                .as_deref_mut()
                .map(|session| &mut session.verified_snapshots),
            direct_executor::RefreshOptions {
                scope: index_scope(*plugins),
                rebuild: false,
                changes: *changes,
                maximum_changes: change_limit(*maximum_changes),
                changed_paths: Vec::new(),
                import: Some(direct_executor::ImportOptions {
                    snapshot_path: snapshot_path.into(),
                    changed_paths_file: changed_paths_file.into(),
                    only_read_only: *only_read_only,
                    force: *force,
                }),
            },
        ),
        Operation::ProjectIndexCount {
            cache_root,
            request,
        } => {
            let mut temporary = direct_executor::ProjectIndexQuerySession::default();
            let session = query_session.unwrap_or(&mut temporary);
            let result = session.count(cache_root, request)?;
            emit_typed_result(emitter, &ResultFrame::ProjectIndexCount { result })?;
            Ok(false)
        }
        Operation::ProjectIndexQuery {
            cache_root,
            query,
            page_encoding,
        } => {
            let mut temporary = direct_executor::ProjectIndexQuerySession::default();
            let session = query_session.unwrap_or(&mut temporary);
            let result = if page_encoding.is_some() {
                ResultFrame::ProjectIndexDictionaryPage {
                    page: session.query_dictionary(cache_root, query)?,
                }
            } else {
                ResultFrame::ProjectIndexPage {
                    page: session.query(cache_root, query)?,
                }
            };
            emit_typed_result(emitter, &result)?;
            Ok(false)
        }
    }
}

fn execute_saved_world(
    request: &Request,
    emitter: &mut Emitter,
    cancellation: &CancellationToken,
) -> Result<direct_executor::SavedWorldOutput, Failure> {
    let (progress_sender, progress_receiver) = mpsc::channel();
    let worker_request = request.clone();
    let worker_cancellation = cancellation.clone();
    let worker = thread::spawn(move || {
        direct_executor::saved_world_with_cancellation_and_progress(
            &worker_request,
            &worker_cancellation,
            &|completed, total| {
                let _ = progress_sender.send((completed, total));
            },
        )
    });
    let mut emission_error = None;
    loop {
        match progress_receiver.recv_timeout(Duration::from_millis(25)) {
            Ok((completed, total)) => {
                if emission_error.is_none()
                    && let Err(error) = emit_progress(emitter, completed, "reading", Some(total))
                {
                    cancellation.cancel();
                    emission_error = Some(error);
                }
            }
            Err(mpsc::RecvTimeoutError::Timeout) if !worker.is_finished() => {}
            Err(mpsc::RecvTimeoutError::Timeout) | Err(mpsc::RecvTimeoutError::Disconnected) => {
                if worker.is_finished() {
                    break;
                }
            }
        }
    }
    while let Ok((completed, total)) = progress_receiver.try_recv() {
        if emission_error.is_none()
            && let Err(error) = emit_progress(emitter, completed, "reading", Some(total))
        {
            cancellation.cancel();
            emission_error = Some(error);
        }
    }
    let result = worker.join().map_err(|_| Failure {
        code: "process".to_owned(),
        message: "saved-world worker thread panicked".to_owned(),
        retry_safe: false,
        ..Default::default()
    })?;
    if let Some(error) = emission_error {
        return Err(error);
    }
    result
}

fn index_scope(plugins: bool) -> direct_executor::IndexScope {
    if plugins {
        direct_executor::IndexScope::ContentAndPlugins
    } else {
        direct_executor::IndexScope::Content
    }
}

/// The request's `maximumChanges` (validated at decode), or the default report limit.
fn change_limit(maximum_changes: Option<u32>) -> usize {
    maximum_changes.map_or(
        direct_executor::PROJECT_INDEX_MAX_REPORTED_CHANGES,
        |maximum| maximum as usize,
    )
}

fn execute_project_index_refresh(
    emitter: &mut Emitter,
    cancellation: &CancellationToken,
    cache_root: &str,
    project_root: &str,
    mut verified: Option<&mut direct_executor::VerifiedSnapshots>,
    options: direct_executor::RefreshOptions,
) -> Result<bool, Failure> {
    // A session lends the refresh its record of verified snapshots and takes it back after; a
    // failed open drops the record, so the next open verifies again.
    let mut catalog = match verified.as_deref_mut() {
        Some(record) => direct_executor::open_catalog_with_verified(
            cache_root,
            project_root,
            options.scope,
            std::mem::take(record),
        )?,
        None => direct_executor::open_catalog(cache_root, project_root, options.scope)?,
    };
    if direct_executor::catalog_was_quarantined(&catalog) {
        emitter
            .emit(
                "diagnostic",
                json!({
                    "code": "catalog_quarantined",
                    "message": "A corrupt or incompatible Catalog was quarantined and replaced before refresh.",
                    "severity": "warning"
                }),
            )
            .map_err(emission_failure)?;
    }
    let (progress_sender, progress_receiver) = mpsc::channel::<direct_executor::RefreshProgress>();
    let worker_project_root = project_root.to_owned();
    let worker_cancellation = cancellation.clone();
    let worker = thread::spawn(move || {
        let result = direct_executor::project_index_refresh_protocol(
            &mut catalog,
            &worker_project_root,
            &options,
            &worker_cancellation,
            |progress| {
                let _ = progress_sender.send(progress);
            },
        );
        (result, catalog.take_verified())
    });
    let mut emission_error = None;
    loop {
        match progress_receiver.recv_timeout(Duration::from_millis(25)) {
            Ok(progress) => {
                if emission_error.is_none()
                    && let Err(error) = emit_progress(
                        emitter,
                        progress.completed_packages,
                        direct_executor::progress_phase(progress.phase),
                        progress.total_packages,
                    )
                {
                    cancellation.cancel();
                    emission_error = Some(error);
                }
            }
            Err(mpsc::RecvTimeoutError::Timeout) if !worker.is_finished() => {}
            Err(mpsc::RecvTimeoutError::Timeout) | Err(mpsc::RecvTimeoutError::Disconnected) => {
                if worker.is_finished() {
                    break;
                }
            }
        }
    }
    while let Ok(progress) = progress_receiver.try_recv() {
        if emission_error.is_none()
            && let Err(error) = emit_progress(
                emitter,
                progress.completed_packages,
                direct_executor::progress_phase(progress.phase),
                progress.total_packages,
            )
        {
            cancellation.cancel();
            emission_error = Some(error);
        }
    }
    let (result, record) = worker.join().map_err(|_| Failure {
        code: "process".to_owned(),
        message: "Project Index refresh worker thread panicked".to_owned(),
        retry_safe: false,
        ..Default::default()
    })?;
    if let (Some(verified), Some(record)) = (verified, record) {
        *verified = record;
    }
    if let Some(error) = emission_error {
        return Err(error);
    }
    let output = result?;
    emit_project_index_telemetry(emitter, &output)?;
    for diagnostic in &output.diagnostics {
        emitter
            .emit(
                "diagnostic",
                json!({
                    "code": diagnostic.code,
                    "message": diagnostic.message,
                    "severity": "warning"
                }),
            )
            .map_err(emission_failure)?;
    }
    let partial =
        output.summary.completeness == crate::protocol_result::ProjectIndexCompleteness::Partial;
    emit_typed_result(
        emitter,
        &ResultFrame::ProjectIndexSummary {
            summary: output.summary,
        },
    )?;
    Ok(partial)
}

fn emit_project_index_telemetry(
    emitter: &mut Emitter,
    output: &direct_executor::ProjectIndexRefreshOutput,
) -> Result<(), Failure> {
    // Aggregate Catalog evidence only: no paths, package names, or asset identities.
    emitter
        .emit(
            "diagnostic",
            json!({
                "code": "project_index_metrics",
                "message": format!(
                    "rebuild={} generation={} packages={} maps={} changed={} removed={} staged_rows={} committed_rows={} removed_rows={} evidence_write_ms={} storage_bytes={} duration_ms={} enumerating_ms={} comparing_ms={} reading_headers_ms={} committing_ms={} written_bytes={} delta={} targeted={} walked_because={} journal={} staging_ms={}",
                    output.rebuild,
                    output.summary.generation,
                    output.summary.package_count,
                    output.summary.map_count,
                    output.summary.changed_packages,
                    output.summary.removed_packages,
                    output.write_counts.staged_evidence_rows,
                    output.write_counts.committed_evidence_rows,
                    output.write_counts.removed_evidence_rows,
                    output.write_counts.evidence_write_ms,
                    output.storage_bytes,
                    output.duration_ms,
                    output.phase_timings.enumerating_ms,
                    output.phase_timings.comparing_ms,
                    output.phase_timings.reading_headers_ms,
                    output.phase_timings.committing_ms,
                    output.write_counts.written_bytes,
                    u8::from(output.write_counts.delta),
                    u8::from(output.targeted),
                    output.walked_because.unwrap_or("none"),
                    u8::from(output.journal),
                    output.write_counts.staging_ms
                ),
                "severity": "info"
            }),
        )
        .map_err(emission_failure)
}

fn emit_progress(
    emitter: &mut Emitter,
    completed_items: u64,
    phase: &str,
    total_items: Option<u64>,
) -> Result<(), Failure> {
    let mut fields = json!({ "completedItems": completed_items, "phase": phase });
    if let Some(total_items) = total_items {
        fields["totalItems"] = Value::from(total_items);
    }
    emitter.emit("progress", fields).map_err(emission_failure)
}

fn emit_diagnostic(
    emitter: &mut Emitter,
    diagnostic: &direct_executor::Diagnostic,
) -> Result<(), Failure> {
    emitter
        .emit(
            "diagnostic",
            json!({
                "code": diagnostic.code,
                "message": diagnostic.message,
                "severity": "warning"
            }),
        )
        .map_err(emission_failure)
}

fn emission_failure(message: String) -> Failure {
    Failure {
        code: if message.starts_with("protocol output exceeded") {
            "output_limit"
        } else {
            "protocol"
        }
        .to_owned(),
        message,
        retry_safe: false,
        ..Default::default()
    }
}

fn cancellation_failure(stage: &'static str) -> Failure {
    Failure {
        code: "cancelled".to_owned(),
        message: format!("operation cancelled during {stage}"),
        retry_safe: true,
        ..Default::default()
    }
}

fn emit_typed_result(emitter: &mut Emitter, result: &ResultFrame) -> Result<(), Failure> {
    emitter.emit_result_frame(result)
}

/// Adapts the inspection crate's typed generic projection to the versioned process contract.
///
/// The generic projection contains parser-facing package tables and a flattened asset shape. The
/// protocol intentionally exposes only the stable saved-asset variants, so this conversion is
/// explicit and drops fields that are not part of that contract. No JSON round-trip is involved.
#[cfg(test)]
pub(crate) fn adapt_inspection(
    output: uasset_inspection::generic::InspectOutput,
) -> Result<SavedAssetInspection, String> {
    let status = match output.status {
        "ok" => InspectionStatus::Ok,
        "partial" => InspectionStatus::Partial,
        status => return Err(format!("unknown inspection status {status}")),
    };
    let version = output.package.version;
    let legacy_ue3 = version
        .legacy_ue3
        .map(f64::from)
        .ok_or_else(|| "inspection package version is missing legacy_ue3".to_owned())?;
    let assets = output
        .assets
        .into_iter()
        .map(adapt_asset)
        .collect::<Result<Vec<_>, _>>()?;
    let decode_errors = output
        .decode_errors
        .into_iter()
        .map(adapt_decode_error)
        .collect::<Result<Vec<_>, _>>()?;
    Ok(SavedAssetInspection {
        metadata: output.metadata,
        schema_version: output.schema_version,
        status,
        path: output.path,
        package: SavedPackageSummary {
            name: output.package.name,
            version: SavedPackageVersion {
                legacy_file: f64::from(version.legacy_file),
                legacy_ue3,
                ue4: f64::from(version.ue4),
                ue5: f64::from(version.ue5),
                licensee: f64::from(version.licensee),
            },
            package_flags: u64::from(output.package.package_flags),
            summary_size: output.package.summary_size,
            total_header_size: u64::from(output.package.total_header_size),
        },
        assets,
        decode_errors,
    })
}

#[cfg(test)]
fn adapt_decode_error(
    error: uasset_inspection::generic::DecodeErrorOutput,
) -> Result<SavedAssetDecodeError, String> {
    let kind = match error.kind {
        "malformed_data" => SavedAssetDecodeErrorKind::MalformedData,
        "resource_limit" => SavedAssetDecodeErrorKind::ResourceLimit,
        "unsupported_format" => SavedAssetDecodeErrorKind::UnsupportedFormat,
        "unsupported_version" => SavedAssetDecodeErrorKind::UnsupportedVersion,
        "unsupported_capability" => SavedAssetDecodeErrorKind::UnsupportedCapability,
        kind => return Err(format!("unknown inspection decode error kind {kind}")),
    };
    Ok(SavedAssetDecodeError {
        object_path: error.object_path,
        class_path: error.class_path,
        kind,
        message: error.message,
        field: error.field,
        offset: error.offset,
    })
}

#[cfg(test)]
fn adapt_asset(asset: uasset_inspection::generic::AssetOutput) -> Result<SavedAsset, String> {
    match asset.kind {
        "StringTable" => Ok(SavedAsset::StringTable {
            string_table_metadata: asset.string_table_metadata,
            object_path: asset.object_path,
            string_table_namespace: required_string(
                asset.string_table_namespace,
                "StringTable namespace",
            )?,
            string_table_entries: asset
                .string_table_entries
                .into_iter()
                .map(|entry| SavedStringTableEntry {
                    key: entry.key,
                    source: entry.source,
                    dev_notes: entry.dev_notes,
                })
                .collect(),
        }),
        "UObject" => Ok(SavedAsset::UObject {
            object_guid: asset.object_guid,
            native_data: asset
                .native_data
                .map(|value| adapt_property_value(*value).map(Box::new))
                .transpose()?,
            object_path: asset.object_path,
            class_path: required_string(asset.class_path, "UObject class path")?,
            properties: asset
                .properties
                .into_iter()
                .map(adapt_property)
                .collect::<Result<Vec<_>, _>>()?,
            tail_bytes: (asset.tail_bytes > 0).then_some(asset.tail_bytes),
        }),
        "DataAsset" | "PrimaryDataAsset" => {
            let class_path = required_string(asset.class_path, "data asset class path")?;
            let properties = asset
                .properties
                .into_iter()
                .map(adapt_property)
                .collect::<Result<Vec<_>, _>>()?;
            let object_path = asset.object_path;
            let object_guid = asset.object_guid;
            if asset.kind == "PrimaryDataAsset" {
                Ok(SavedAsset::PrimaryDataAsset {
                    object_path,
                    class_path,
                    object_guid,
                    properties,
                })
            } else {
                Ok(SavedAsset::DataAsset {
                    object_path,
                    class_path,
                    object_guid,
                    properties,
                })
            }
        }
        "CurveTable" => Ok(SavedAsset::CurveTable {
            object_path: asset.object_path,
            class_path: required_string(asset.class_path, "curve table class path")?,
            properties: asset
                .properties
                .into_iter()
                .map(adapt_property)
                .collect::<Result<Vec<_>, _>>()?,
            row_count: asset.row_count as u64,
            curve_rows: asset
                .curve_rows
                .into_iter()
                .map(|row| SavedCurveRow {
                    name: row.name,
                    keys: row
                        .keys
                        .into_iter()
                        .map(|key| SavedCurveKey {
                            time: f32_to_wire(key.time),
                            value: f32_to_wire(key.value),
                        })
                        .collect(),
                })
                .collect(),
        }),
        "Skeleton" => Ok(SavedAsset::Skeleton {
            reference_pose: asset
                .reference_pose
                .map(|value| adapt_property_value(*value))
                .transpose()?,
            tail_bytes: (asset.tail_bytes > 0).then_some(asset.tail_bytes),
            object_path: asset.object_path,
            class_path: required_string(asset.class_path, "skeleton class path")?,
            object_guid: asset.object_guid,
            properties: asset
                .properties
                .into_iter()
                .map(adapt_property)
                .collect::<Result<Vec<_>, _>>()?,
            bones: asset
                .bones
                .into_iter()
                .map(|bone| SavedBone {
                    name: bone.name,
                    parent_index: i64::from(bone.parent_index),
                })
                .collect(),
        }),
        "Enum" => Ok(SavedAsset::Enum {
            object_path: asset.object_path,
            class_path: required_string(asset.class_path, "enum class path")?,
            enum_cpp_form: required_string(
                asset.enum_cpp_form.map(|form| form.to_owned()),
                "enum C++ form",
            )?,
            enum_entries: asset
                .enum_entries
                .into_iter()
                .map(|entry| SavedEnumEntry {
                    name: entry.name,
                    value: entry.value,
                    display_name: entry.display_name,
                })
                .collect(),
            row_count: asset.row_count as u64,
        }),
        "Struct" => Ok(SavedAsset::Struct {
            object_path: asset.object_path,
            class_path: required_string(asset.class_path, "struct class path")?,
            struct_flags: u64::from(required_u32(asset.struct_flags, "struct flags")?),
            struct_fields: asset
                .struct_fields
                .into_iter()
                .map(|field| SavedStructField {
                    name: field.name,
                    type_name: field.type_name,
                    referenced_path: field.referenced_path,
                    display_name: field.display_name,
                })
                .collect(),
            properties: asset
                .properties
                .into_iter()
                .map(adapt_property)
                .collect::<Result<Vec<_>, _>>()?,
            row_count: asset.row_count as u64,
        }),
        "DataTable" | "CompositeDataTable" => {
            let row_struct = asset.row_struct;
            let parent_tables = (!asset.parent_tables.is_empty()).then_some(asset.parent_tables);
            let rows = asset
                .rows
                .into_iter()
                .map(|row| {
                    Ok(SavedTableRow {
                        name: row.name,
                        properties: row
                            .properties
                            .into_iter()
                            .map(adapt_property)
                            .collect::<Result<Vec<_>, _>>()?,
                    })
                })
                .collect::<Result<Vec<_>, String>>()?;
            if asset.kind == "CompositeDataTable" {
                Ok(SavedAsset::CompositeDataTable {
                    object_path: asset.object_path,
                    row_struct,
                    parent_tables,
                    row_count: asset.row_count as u64,
                    rows,
                })
            } else {
                Ok(SavedAsset::DataTable {
                    object_path: asset.object_path,
                    row_struct,
                    parent_tables,
                    row_count: asset.row_count as u64,
                    rows,
                })
            }
        }
        kind => Err(format!("unknown generic asset kind {kind}")),
    }
}

#[cfg(test)]
fn adapt_property(
    property: uasset_inspection::generic::PropertyOutput,
) -> Result<SavedProperty, String> {
    Ok(SavedProperty {
        name: property.name,
        type_name: property.type_name,
        value: adapt_property_value(property.value)?,
    })
}

#[cfg(test)]
fn adapt_property_value(
    value: uasset_inspection::generic::PropertyValueOutput,
) -> Result<SavedPropertyValue, String> {
    use uasset_inspection::generic::PropertyValueOutput as Value;

    Ok(match value {
        Value::Bool { value } => SavedPropertyValue::Bool { value },
        Value::Int { value } => SavedPropertyValue::Int {
            value: value as f64,
        },
        Value::Uint { value } => SavedPropertyValue::UInt {
            value: value as f64,
        },
        Value::Float { value } => SavedPropertyValue::Float {
            value: f32_to_wire(value),
        },
        Value::Double { value } => SavedPropertyValue::Double {
            value: finite_f64(value),
        },
        Value::Name { value } => SavedPropertyValue::Name { value },
        Value::Enum { value } => SavedPropertyValue::EnumValue { value },
        Value::String { value } => SavedPropertyValue::StringValue { value },
        Value::Text {
            value,
            history,
            namespace,
            table_id,
            key,
            dev_notes,
        } => SavedPropertyValue::Text {
            value,
            history: adapt_text_history(&history)?,
            namespace,
            table_id,
            key,
            dev_notes,
        },
        Value::Vector { x, y, z } => SavedPropertyValue::Vector {
            x: finite_f64(x),
            y: finite_f64(y),
            z: finite_f64(z),
        },
        Value::IntPoint { x, y } => SavedPropertyValue::IntPoint {
            x: f64::from(x),
            y: f64::from(y),
        },
        Value::Rotator { pitch, yaw, roll } => SavedPropertyValue::Rotator {
            pitch: finite_f64(pitch),
            yaw: finite_f64(yaw),
            roll: finite_f64(roll),
        },
        Value::Color { r, g, b, a } => SavedPropertyValue::Color {
            r: f64::from(r),
            g: f64::from(g),
            b: f64::from(b),
            a: f64::from(a),
        },
        Value::LinearColor { r, g, b, a } => SavedPropertyValue::LinearColor {
            r: f32_to_wire(r),
            g: f32_to_wire(g),
            b: f32_to_wire(b),
            a: f32_to_wire(a),
        },
        Value::DataTableRowHandle {
            table_object_path,
            row_name,
        } => SavedPropertyValue::DataTableRowHandle {
            table_object_path,
            row_name,
        },
        Value::ObjectRef { value } => SavedPropertyValue::ObjectRef { value },
        Value::Guid { value } => SavedPropertyValue::Guid { value },
        Value::SoftObjectPath { value } => SavedPropertyValue::SoftObjectPath { value },
        Value::Array { values } => SavedPropertyValue::Array {
            values: values
                .into_iter()
                .map(adapt_property_value)
                .collect::<Result<Vec<_>, _>>()?,
        },
        Value::Set { values } => SavedPropertyValue::Set {
            values: values
                .into_iter()
                .map(adapt_property_value)
                .collect::<Result<Vec<_>, _>>()?,
        },
        Value::Map { entries } => SavedPropertyValue::Map {
            entries: entries
                .into_iter()
                .map(|entry| {
                    Ok(SavedPropertyMapEntry {
                        key: adapt_property_value(entry.key)?,
                        value: adapt_property_value(entry.value)?,
                    })
                })
                .collect::<Result<Vec<_>, String>>()?,
        },
        Value::NativeStruct { fields } => SavedPropertyValue::NativeStruct {
            fields: fields
                .into_iter()
                .map(|field| {
                    Ok(crate::protocol_result::SavedNativeField {
                        name: field.name,
                        value: adapt_property_value(field.value)?,
                    })
                })
                .collect::<Result<_, String>>()?,
        },
        Value::InstancedStruct {
            struct_type,
            size,
            value,
        } => SavedPropertyValue::InstancedStruct {
            struct_type,
            size,
            value: value
                .map(|value| adapt_property_value(*value).map(Box::new))
                .transpose()?,
        },
        Value::Struct { properties } => SavedPropertyValue::Struct {
            properties: properties
                .into_iter()
                .map(adapt_property)
                .collect::<Result<Vec<_>, _>>()?,
        },
        Value::Raw { reason, size } => SavedPropertyValue::Raw { reason, size },
    })
}

#[cfg(test)]
fn adapt_text_history(history: &str) -> Result<TextHistory, String> {
    match history {
        "none" => Ok(TextHistory::None),
        "base" => Ok(TextHistory::Base),
        "string_table" => Ok(TextHistory::StringTableEntry),
        history => Err(format!("unknown text history {history}")),
    }
}

#[cfg(test)]
fn required_string(value: Option<String>, field: &str) -> Result<String, String> {
    value.ok_or_else(|| format!("inspection is missing {field}"))
}

#[cfg(test)]
fn required_u32(value: Option<u32>, field: &str) -> Result<u32, String> {
    value.ok_or_else(|| format!("inspection is missing {field}"))
}

#[cfg(test)]
fn finite_f64(value: f64) -> Option<f64> {
    value.is_finite().then_some(value)
}

#[cfg(test)]
fn f32_to_wire(value: f32) -> Option<f64> {
    // The compatibility JSON path formats f32 values before the protocol decoder sees them.
    // Preserve that decimal boundary while keeping the inspection model typed internally.
    if !value.is_finite() {
        return None;
    }
    Some(
        value
            .to_string()
            .parse()
            .expect("a finite f32 must have a valid f64 representation"),
    )
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::Emitter;
    use crate::cancellation::CancellationToken;
    use crate::protocol::decode_request;

    const VALID_REQUEST: &str = include_str!(
        "../../../packages/protocol/contracts/uasset-io/v1/fixtures/valid/scan-request.json"
    );

    #[test]
    fn package_text_json_writer_never_retains_bytes_above_its_limit() {
        let value = json!({ "source": "Fixture" });
        let expected = serde_json::to_vec(&value).unwrap();
        let mut frame = super::BoundedJsonFrame {
            bytes: Vec::new(),
            maximum: expected.len(),
            exceeded: false,
        };
        serde_json::to_writer(&mut frame, &value).unwrap();
        assert_eq!(frame.bytes, expected);
        assert!(!frame.exceeded);
        let mut frame = super::BoundedJsonFrame {
            bytes: Vec::new(),
            maximum: expected.len() - 1,
            exceeded: false,
        };
        assert!(serde_json::to_writer(&mut frame, &value).is_err());
        assert!(frame.exceeded);
        assert!(frame.bytes.len() <= frame.maximum);
    }

    #[test]
    fn event_emission_defaults_to_ten_gibibytes_cumulative_output() {
        let mut request = decode_request(VALID_REQUEST.as_bytes()).expect("valid request");
        request.limits.maximum_output_bytes = None;
        let emitter = Emitter::new(&request, CancellationToken::new());

        assert_eq!(emitter.maximum_output_bytes, 10 * 1024 * 1024 * 1024);
    }

    #[test]
    fn event_emission_checks_cancellation_before_writing() {
        let request = decode_request(VALID_REQUEST.as_bytes()).expect("valid request");
        let cancellation = CancellationToken::new();
        cancellation.cancel();
        let mut emitter = Emitter::new(&request, cancellation);
        let error = emitter
            .emit("accepted", json!({ "operation": "scan" }))
            .expect_err("cancelled emission must not write a frame");
        assert!(error.contains("event emission"));
        assert_eq!(emitter.sequence, 0);
    }

    #[test]
    fn event_emission_applies_one_cumulative_budget_to_every_frame() {
        let request = decode_request(VALID_REQUEST.as_bytes()).expect("valid request");
        let cancellation = CancellationToken::new();
        let mut emitter = Emitter::new(&request, cancellation);
        emitter.maximum_output_bytes = 1;

        let error = emitter
            .emit("accepted", json!({ "operation": "scan" }))
            .expect_err("the first frame must consume the shared output budget");

        assert!(error.contains("protocol output exceeded"));
        assert_eq!(emitter.emitted_output_bytes, 0);
        assert_eq!(emitter.sequence, 0);
    }

    /// Clients before v1.25 never see the omitted-diagnostic count or the change total; before
    /// v1.23 they see neither mounts nor the change report.
    #[test]
    fn index_summaries_drop_fields_newer_than_the_client() {
        use crate::protocol::{Event, decode_event};
        use crate::protocol_result::ResultFrame;

        let event = decode_event(include_bytes!(
            "../../../packages/protocol/contracts/uasset-io/v1/fixtures/valid/project-index-incomplete-changes-summary-result-event.json"
        ))
        .expect("valid summary event");
        let Event::Result { result, .. } = event else {
            panic!("expected a result event");
        };
        let result = *result;
        let summary = |minor| match super::index_summary_for_minor(&result, minor) {
            Some(ResultFrame::ProjectIndexSummary { summary }) => summary,
            other => panic!("expected a summary, got {other:?}"),
        };
        let ResultFrame::ProjectIndexSummary { summary: current } = &result else {
            panic!("expected a summary");
        };
        assert_eq!(current.omitted_diagnostics, 6);
        assert_eq!(
            current.changes.as_ref().and_then(|changes| changes.total),
            Some(70_002)
        );
        let before = summary(24);
        assert_eq!(before.omitted_diagnostics, 0);
        let changes = before
            .changes
            .as_ref()
            .expect("v1.23 keeps the change report");
        assert!(!changes.complete);
        assert_eq!(changes.total, None);
        assert!(!before.mounts.is_empty());
        let oldest = summary(22);
        assert!(oldest.changes.is_none() && oldest.mounts.is_empty());
        // v1.26 adds the inventory digest; v1.25 clients keep everything else.
        let mut digested = result.clone();
        if let ResultFrame::ProjectIndexSummary { summary } = &mut digested {
            summary.inventory_digest = Some("ab".repeat(32));
        }
        let v25 = match super::index_summary_for_minor(&digested, 25) {
            Some(ResultFrame::ProjectIndexSummary { summary }) => summary,
            other => panic!("expected a summary, got {other:?}"),
        };
        assert_eq!(v25.inventory_digest, None);
        assert_eq!(v25.omitted_diagnostics, 6);
        assert_eq!(
            v25.changes.as_ref().and_then(|changes| changes.total),
            Some(70_002)
        );
        assert!(
            serde_json::to_value(&v25)
                .unwrap()
                .get("inventoryDigest")
                .is_none()
        );
        let json = serde_json::to_value(&before).unwrap();
        assert!(json.get("omittedDiagnostics").is_none());
        assert!(json["changes"].get("total").is_none());
    }
}
