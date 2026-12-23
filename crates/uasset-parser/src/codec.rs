//! Semantic property decoding seam.

use std::borrow::Cow;
use std::fmt;

mod failed_reads;
mod legacy_structs;
mod locators;
pub(crate) mod native_values;
mod optionals;
mod text_formats;
pub(crate) use legacy_structs::object_containers;
pub(crate) use text_formats::{append as append_rendered_text, rendered_text_limit};

use self::failed_reads::{DeclaredLayout, FailedReads, Reading};
use crate::archive::{Guid, NameRef, Reader, Span};
use crate::asset::PropertyDecodeFilter;
use crate::package::{Package, PackageIndex};
use crate::property::{
    ColorValue, DataTableRowHandleValue, FrameRangeBound, FrameRangeValue, IntPointValue,
    LinearColorValue, MapEntry, PropertyError, PropertyRecord, PropertyStream, PropertyTagFlags,
    PropertyTypeName, PropertyValue, RangeBoundKind, RawReason, RotatorValue, TaggedStreamReplay,
    TextHistory, TextValue, VectorValue, read_tagged_property_stream,
};

/// UE `INDEX_NONE` marks a full container replace in map property payloads.
const INDEX_NONE: i32 = -1;
const MAX_PROPERTY_DECODE_DEPTH: usize = 64;
const RICH_CURVE_KEY_SERIALIZED_BYTES: u64 = 27;

const MAX_SESSION_STRUCT_REPLAY_TYPES: usize = 64;

/// What a session's replays are learned for.
#[derive(Clone, Copy, Eq, Hash, PartialEq)]
pub(crate) enum StreamKey {
    /// The members of a tagged struct with this type name.
    Struct(crate::archive::NameRef),
    /// The type definition inside every native Niagara variable.
    NiagaraType,
}

/// Session-scoped tagged-stream replays keyed by what they were learned for, holding at most
/// [`MAX_SESSION_STRUCT_REPLAY_TYPES`] types. A struct being read takes its entry out, so nested
/// reads of the same type do not alias it; taken entries still count toward the limit.
#[derive(Default)]
pub(crate) struct StructReplayCache<'a> {
    replays: std::collections::HashMap<
        StreamKey,
        ElementReplays<'a>,
        std::hash::BuildHasherDefault<crate::asset::FnvHasher>,
    >,
    taken: usize,
}

impl<'a> StructReplayCache<'a> {
    /// The replays for `key`, or new learning replays when the limit leaves room for its type.
    /// Every entry taken must be passed back to [`Self::restore`].
    fn take(&mut self, key: StreamKey) -> Option<ElementReplays<'a>> {
        let replays = match self.replays.remove(&key) {
            Some(replays) => replays,
            None if self.replays.len() + self.taken < MAX_SESSION_STRUCT_REPLAY_TYPES => {
                ElementReplays {
                    learning: true,
                    ..ElementReplays::default()
                }
            }
            None => return None,
        };
        self.taken += 1;
        Some(replays)
    }

    /// Returns a taken entry. A nested read of the same type may have restored one first; that
    /// one is kept.
    fn restore(&mut self, key: StreamKey, replays: ElementReplays<'a>) {
        self.taken -= 1;
        self.replays.entry(key).or_insert(replays);
    }
}

#[derive(Clone, Copy)]
pub(crate) struct DecodeScope<'f, 'a> {
    pub(crate) depth: usize,
    pub(crate) filter: Option<&'a dyn PropertyDecodeFilter>,
    /// How much text saved as named or ordered formats may still render. Without one, such text is
    /// kept as a gap that [`text_formats::retry_record`] looks at once more.
    text_budget: Option<&'f text_formats::TextBudget>,
    /// The filter's [`PropertyDecodeFilter::omit_unrequested_records`] answer, asked once.
    omit_unrequested: bool,
    /// Whether each package name is one of [`crate::asset::DECODER_READ_PROPERTIES`], indexed by
    /// name-map entry. A session builds it once for its package; without it, names are compared.
    decoder_read_names: Option<&'f [bool]>,
    /// Optional session-level replay table for nested tagged structs across exports/containers.
    struct_replays: Option<&'f std::cell::RefCell<StructReplayCache<'a>>>,
    /// What needn't be tried again while the same bytes are read a second time.
    failed_reads: Option<&'f FailedReads>,
    is_reread: bool,
}

impl<'f, 'a> DecodeScope<'f, 'a> {
    pub(crate) fn root(filter: Option<&'a dyn PropertyDecodeFilter>) -> Self {
        Self::root_with_names(filter, None)
    }

    /// A root scope that answers decoder-owned name checks from `decoder_read_names`, which must
    /// be [`decoder_read_name_table`] of the package being decoded.
    pub(crate) fn root_with_names(
        filter: Option<&'a dyn PropertyDecodeFilter>,
        decoder_read_names: Option<&'f [bool]>,
    ) -> Self {
        Self::root_with_session(filter, decoder_read_names, None)
    }

    pub(crate) fn root_with_session(
        filter: Option<&'a dyn PropertyDecodeFilter>,
        decoder_read_names: Option<&'f [bool]>,
        struct_replays: Option<&'f std::cell::RefCell<StructReplayCache<'a>>>,
    ) -> Self {
        Self {
            depth: 0,
            filter,
            text_budget: None,
            omit_unrequested: filter.is_some_and(|filter| filter.omit_unrequested_records()),
            decoder_read_names,
            struct_replays,
            failed_reads: None,
            is_reread: false,
        }
    }

    /// Whether this decode's filter allows omitting declined records.
    #[inline]
    pub(crate) fn omits_unrequested(self) -> bool {
        self.omit_unrequested
    }

    fn nested(self) -> Self {
        // A filter that judges top-level properties only leaves every nested stream whole.
        let keep_filter = self
            .filter
            .is_none_or(|filter| filter.applies_to_nested_streams());
        Self {
            depth: self.depth + 1,
            filter: self.filter.filter(|_| keep_filter),
            omit_unrequested: self.omit_unrequested && keep_filter,
            ..self
        }
    }

    /// [`is_decoder_read_property`], from the session's name table when it has one.
    #[inline]
    fn is_decoder_read(self, package: &Package, record: &PropertyRecord) -> bool {
        self.is_decoder_read_name(package, record.name)
    }

    /// Whether the parser's own decoders read properties named `name`.
    #[inline]
    fn is_decoder_read_name(self, package: &Package, name: crate::archive::NameRef) -> bool {
        match self.decoder_read_names {
            Some(names) => {
                name.number() == 0
                    && usize::try_from(name.index().get())
                        .ok()
                        .and_then(|index| names.get(index))
                        .is_some_and(|read| *read)
            }
            None => is_decoder_read_name(package, name),
        }
    }
}

/// Skips the tags a filter that omits declined records can never request, judged from the tag's
/// name and top-level type before its record is built. A skipped record would have been decoded
/// as `RawReason::NotRequested` and then omitted, so the decoded stream is unchanged.
struct UnrequestedTags<'s, 'a> {
    package: &'s Package,
    filter: &'s dyn PropertyDecodeFilter,
    scope: DecodeScope<'s, 'a>,
}

impl<'s, 'a> UnrequestedTags<'s, 'a> {
    /// The skipper for tagged streams decoded under `scope`, when its filter omits declined
    /// records. Otherwise every declined record stays in the stream and must be built.
    #[inline]
    fn of(package: &'s Package, scope: DecodeScope<'s, 'a>) -> Option<Self> {
        let filter = scope.filter.filter(|_| scope.omit_unrequested)?;
        Some(Self {
            package,
            filter,
            scope,
        })
    }
}

impl crate::property::TagSkip for UnrequestedTags<'_, '_> {
    const ACTIVE: bool = true;

    #[inline]
    fn skips(&self, name: crate::archive::NameRef, top_type: crate::archive::NameRef) -> bool {
        !self.filter.may_decode_tag(self.package, name, top_type)
            && !self.scope.is_decoder_read_name(self.package, name)
    }
}

/// Reads a struct or row tagged stream whose records will be decoded under `scope`. When the
/// scope omits declined records, tags its filter can never request are validated and stepped
/// over without building records; modern ones are appended to `skipped` for replay learning.
///
/// The result, once decoded under `scope`, equals that of [`read_tagged_property_stream`].
pub(crate) fn read_tagged_stream_for_scope(
    reader: &mut Reader<'_>,
    package: &Package,
    scope: DecodeScope<'_, '_>,
    path: &(impl fmt::Display + ?Sized),
    skipped: Option<&mut Vec<crate::property::SkippedTag>>,
) -> Result<PropertyStream, PropertyError> {
    let versions = &package.summary.versions;
    match UnrequestedTags::of(package, scope) {
        Some(tags) => crate::property::read_tagged_property_stream_with(
            reader,
            versions,
            &package.names,
            path,
            &tags,
            skipped,
        ),
        None => read_tagged_property_stream(reader, versions, &package.names, path),
    }
}

/// [`read_tagged_stream_for_scope`] for a root UObject stream.
pub(crate) fn read_uobject_tagged_stream_for_scope(
    reader: &mut Reader<'_>,
    package: &Package,
    scope: DecodeScope<'_, '_>,
    path: &(impl fmt::Display + ?Sized),
    skipped: Option<&mut Vec<crate::property::SkippedTag>>,
) -> Result<PropertyStream, PropertyError> {
    let versions = &package.summary.versions;
    match UnrequestedTags::of(package, scope) {
        Some(tags) => crate::property::read_uobject_tagged_property_stream_with(
            reader,
            versions,
            &package.names,
            path,
            &tags,
            skipped,
        ),
        None => crate::property::read_uobject_tagged_property_stream(
            reader,
            versions,
            &package.names,
            path,
        ),
    }
}

/// One flag per package name: whether the parser's own decoders read properties of that name.
/// Numbered names never match, as [`Package::resolve_name_str`] does not resolve them.
pub(crate) fn decoder_read_name_table(package: &Package) -> Vec<bool> {
    package
        .names
        .iter()
        .map(|name| crate::asset::DECODER_READ_PROPERTIES.contains(&name.as_str()))
        .collect()
}

/// Whether a decoded record holds only the host filter's refusal.
#[inline]
pub(crate) fn is_not_requested(record: &PropertyRecord) -> bool {
    matches!(
        record.value,
        PropertyValue::Raw {
            reason: RawReason::NotRequested
        }
    )
}

#[derive(Clone, Copy)]
struct TypeSpec<'a> {
    name: &'a str,
    tree: &'a PropertyTypeName,
    struct_guid: Option<Guid>,
}

impl TypeSpec<'_> {
    fn is_user_defined_struct(self) -> bool {
        self.name == "StructProperty" && self.struct_guid.is_some_and(|guid| !guid.is_zero())
    }
}

/// Pure type resolution shared by every element of a container.
struct StructFacts<'a> {
    struct_name: Option<Cow<'a, str>>,
    math_name: Option<Cow<'a, str>>,
    type_path: Option<&'static str>,
    unknown_layout_name: Option<Cow<'a, str>>,
    tagged_fallback: bool,
    user_defined_identity: bool,
    niagara_identity: bool,
    fixed_size: Option<usize>,
}

fn struct_facts<'a>(package: &'a Package, type_spec: TypeSpec<'_>) -> StructFacts<'a> {
    let mut facts = StructFacts {
        struct_name: None,
        math_name: None,
        type_path: None,
        unknown_layout_name: None,
        tagged_fallback: false,
        user_defined_identity: false,
        niagara_identity: false,
        fixed_size: fixed_serialized_size(type_spec.name, type_spec.tree),
    };
    if type_spec.name == "StructProperty" {
        let identity = type_spec.tree.parameters.first();
        let name = identity.and_then(|identity| package.resolve_name_cow(identity.name));
        let module_ref = identity.and_then(|identity| identity.parameters.first());
        let module = module_ref.and_then(|module| package.resolve_name_cow(module.name));
        facts.type_path = module
            .as_deref()
            .zip(name.as_deref())
            .and_then(|(module, name)| native_values::property_type_path(module, name));
        facts.math_name =
            if module_ref.is_none() || module.as_deref() == Some("/Script/CoreUObject") {
                name.clone()
            } else {
                None
            };
        facts.tagged_fallback =
            module
                .as_deref()
                .zip(name.as_deref())
                .is_some_and(|(module, name)| {
                    TAGGED_FALLBACK_NATIVE_STRUCTS
                        .iter()
                        .any(|(known_module, known_name)| {
                            module == *known_module && name == *known_name
                        })
                });
        facts.user_defined_identity = module
            .as_deref()
            .is_some_and(|module| module.starts_with('/') && !module.starts_with("/Script/"));
        facts.niagara_identity = module.as_deref() == Some("/Script/Niagara");
        facts.unknown_layout_name = name
            .as_ref()
            .filter(|name| {
                facts.type_path.is_none() && !native_values::is_known_struct(name, package)
            })
            .cloned();
        facts.struct_name = name;
    }
    facts
}

/// Scalar array elements whose values cannot fail once their bytes are available.
#[derive(Clone, Copy)]
enum ScalarKind {
    Int8,
    Int16,
    Int32,
    Int64,
    UInt8,
    UInt16,
    UInt32,
    UInt64,
    Float,
    Double,
    ObjectRef,
    Guid,
}

impl ScalarKind {
    fn from_type(type_spec: TypeSpec<'_>) -> Option<Self> {
        Some(match type_spec.name {
            "Int8Property" => Self::Int8,
            "Int16Property" => Self::Int16,
            "IntProperty" | "Int32Property" => Self::Int32,
            "Int64Property" => Self::Int64,
            "UInt8Property" => Self::UInt8,
            "ByteProperty" if type_spec.tree.parameters.is_empty() => Self::UInt8,
            "UInt16Property" => Self::UInt16,
            "UInt32Property" => Self::UInt32,
            "UInt64Property" => Self::UInt64,
            "FloatProperty" => Self::Float,
            "DoubleProperty" => Self::Double,
            "ObjectProperty" | "ClassProperty" | "WeakObjectProperty" | "InterfaceProperty" => {
                Self::ObjectRef
            }
            "LazyObjectProperty" => Self::Guid,
            _ => return None,
        })
    }

    fn decode(self, bytes: &[u8]) -> PropertyValue {
        // chunks_exact uses this kind's fixed serialized size, so all byte indices exist.
        match self {
            Self::Int8 => PropertyValue::Int(i64::from(i8::from_le_bytes([bytes[0]]))),
            Self::Int16 => PropertyValue::Int(i64::from(i16::from_le_bytes(std::array::from_fn(
                |index| bytes[index],
            )))),
            Self::Int32 => PropertyValue::Int(i64::from(i32::from_le_bytes(std::array::from_fn(
                |index| bytes[index],
            )))),
            Self::Int64 => PropertyValue::Int(i64::from_le_bytes(std::array::from_fn(|index| {
                bytes[index]
            }))),
            Self::UInt8 => PropertyValue::UInt(u64::from(bytes[0])),
            Self::UInt16 => PropertyValue::UInt(u64::from(u16::from_le_bytes(
                std::array::from_fn(|index| bytes[index]),
            ))),
            Self::UInt32 => PropertyValue::UInt(u64::from(u32::from_le_bytes(
                std::array::from_fn(|index| bytes[index]),
            ))),
            Self::UInt64 => PropertyValue::UInt(u64::from_le_bytes(std::array::from_fn(|index| {
                bytes[index]
            }))),
            Self::Float => PropertyValue::Float(f32::from_le_bytes(std::array::from_fn(|index| {
                bytes[index]
            }))),
            Self::Double => {
                PropertyValue::Double(f64::from_le_bytes(std::array::from_fn(|index| {
                    bytes[index]
                })))
            }
            Self::ObjectRef => PropertyValue::ObjectRef(PackageIndex::from_raw(
                i32::from_le_bytes(std::array::from_fn(|index| bytes[index])),
            )),
            Self::Guid => PropertyValue::Guid(Guid {
                a: u32::from_le_bytes(std::array::from_fn(|index| bytes[index])),
                b: u32::from_le_bytes(std::array::from_fn(|index| bytes[4 + index])),
                c: u32::from_le_bytes(std::array::from_fn(|index| bytes[8 + index])),
                d: u32::from_le_bytes(std::array::from_fn(|index| bytes[12 + index])),
            }),
        }
    }
}

/// Lazily renders the `Property.<name>` breadcrumb used in decode error
/// messages. The property name is resolved from the package name map only when
/// the value is actually formatted — i.e. on the error path — so the happy path
/// pays no allocation for a breadcrumb it never prints.
#[derive(Clone, Copy)]
struct PropertyPath<'a> {
    package: &'a Package,
    name: crate::archive::NameRef,
}

impl fmt::Display for PropertyPath<'_> {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("Property.")?;
        match self.package.resolve_name_cow(self.name) {
            Some(name) => formatter.write_str(&name),
            None => formatter.write_str("Property"),
        }
    }
}

/// Decodes supported property payloads in place.
///
/// Unsupported property types and legacy codec failures retain their bounded raw spans.
/// Malformed supported payloads in modern records return an error.
///
/// # Errors
///
/// Returns an error for malformed supported modern payloads, primitive-read failures,
/// or resource limits. Legacy failures retain their record boundary as raw values.
pub fn decode_property_stream_values(
    source: &[u8],
    stream: &mut PropertyStream,
    package: &Package,
) -> Result<(), PropertyError> {
    decode_property_stream_values_at_depth(source, stream, package, DecodeScope::root(None))
}

/// Applies the host filter to every tagged stream, keeping parser-owned reads materialized.
pub(crate) fn decode_property_stream_values_at_depth<'a>(
    source: &'a [u8],
    stream: &mut PropertyStream,
    package: &'a Package,
    scope: DecodeScope<'_, 'a>,
) -> Result<(), PropertyError> {
    for record in &mut stream.records {
        decode_property_record_filtered(source, record, package, scope)?;
    }
    if scope.omit_unrequested {
        // Every header was read and validated above; only the refusals are dropped.
        stream.records.retain(|record| !is_not_requested(record));
    }
    Ok(())
}

#[inline]
pub(crate) fn decode_property_record_filtered<'a>(
    source: &'a [u8],
    record: &mut PropertyRecord,
    package: &'a Package,
    scope: DecodeScope<'_, 'a>,
) -> Result<(), PropertyError> {
    let requested = scope.filter.is_none_or(|filter| {
        scope.is_decoder_read(package, record) || filter.decode(package, record)
    });
    if requested {
        decode_property_record(source, record, package, scope)?;
    } else {
        record.value = PropertyValue::Raw {
            reason: RawReason::NotRequested,
        };
    }
    Ok(())
}

/// Whether the parser's own decoders read this property, whatever the host filter decides.
#[inline]
fn is_decoder_read_property(package: &Package, record: &PropertyRecord) -> bool {
    is_decoder_read_name(package, record.name)
}

#[inline]
fn is_decoder_read_name(package: &Package, name: crate::archive::NameRef) -> bool {
    package
        .resolve_name_str(name)
        .is_some_and(|name| crate::asset::DECODER_READ_PROPERTIES.contains(&name))
}

/// Semantic work resolved once for a layout whose serialized headers match exactly.
#[derive(Clone, Copy)]
pub(crate) enum ReplayDecodePlan {
    Ordinary,
    Int32,
    Float,
    Double,
    ObjectRef,
    Bool,
    Vector,
    Rotator,
    Guid,
    LinearColor,
    Color,
    IntPoint,
    DateTime,
    ObjectRefArray,
    Name,
    Enum,
    String,
    UInt8,
    UInt32,
    Int64,
    UInt64,
    /// A host filter whose answer depends only on the header declined this record, and the
    /// parser reads none of its own properties from it.
    NotRequested,
}

impl ReplayDecodePlan {
    /// [`ReplayDecodePlan::prepare`], also settling the host filter's answer once when the filter
    /// declares it depends only on the record header, which every replay of a layout repeats.
    pub(crate) fn prepare_filtered(
        package: &Package,
        record: &PropertyRecord,
        filter: Option<&dyn PropertyDecodeFilter>,
    ) -> Self {
        if let Some(filter) = filter
            && filter.depends_only_on_record_header()
            && !is_decoder_read_property(package, record)
            && !filter.decode(package, record)
        {
            return Self::NotRequested;
        }
        Self::prepare(package, record)
    }

    pub(crate) fn prepare(package: &Package, record: &PropertyRecord) -> Self {
        if record.flags.is_skipped() {
            return Self::Ordinary;
        }
        let type_name = package.resolve_name_cow(record.type_name.name);
        if type_name.as_deref() == Some("StructProperty")
            && !record.struct_guid.is_some_and(|guid| !guid.is_zero())
        {
            if package.summary.versions.is_at_least_ue5(1004) && record.payload.len() == 24 {
                match resolve_math_struct_name(package, &record.type_name).as_deref() {
                    Some("Vector") => return Self::Vector,
                    Some("Rotator") => return Self::Rotator,
                    _ => {}
                }
            }
            if record.flags.is_binary_or_native() {
                match (
                    resolve_math_struct_name(package, &record.type_name).as_deref(),
                    record.payload.len(),
                ) {
                    (Some("Guid"), 16) => return Self::Guid,
                    (Some("LinearColor"), 16) => return Self::LinearColor,
                    (Some("Color"), 4) => return Self::Color,
                    (Some("IntPoint"), 8) => return Self::IntPoint,
                    (Some("DateTime"), 8) => return Self::DateTime,
                    _ => return Self::Ordinary,
                }
            }
        }
        if record.flags.is_binary_or_native() {
            return Self::Ordinary;
        }
        match (type_name.as_deref(), record.payload.len()) {
            (Some("IntProperty" | "Int32Property"), 4) => Self::Int32,
            (Some("FloatProperty"), 4) => Self::Float,
            (Some("DoubleProperty"), 8) => Self::Double,
            (
                Some(
                    "ObjectProperty" | "ClassProperty" | "WeakObjectProperty" | "InterfaceProperty",
                ),
                4,
            ) => Self::ObjectRef,
            (Some("BoolProperty"), 0) => Self::Bool,
            (Some("NameProperty"), 8) => Self::Name,
            (Some("EnumProperty" | "ByteProperty"), 8) => Self::Enum,
            // `decode_typed_value` reads a one-byte `ByteProperty` payload as a plain byte.
            (Some("UInt8Property" | "ByteProperty"), 1) => Self::UInt8,
            (Some("UInt32Property"), 4) => Self::UInt32,
            (Some("Int64Property"), 8) => Self::Int64,
            (Some("UInt64Property"), 8) => Self::UInt64,
            (Some("StrProperty"), _) => Self::String,
            (Some("ArrayProperty"), _)
                if !package.summary.versions.uses_legacy_property_tags()
                    && record.type_name.parameters.len() == 1
                    && record.type_name.parameters[0].parameters.is_empty()
                    && matches!(
                        package.resolve_name_str(record.type_name.parameters[0].name),
                        Some(
                            "ObjectProperty"
                                | "ClassProperty"
                                | "WeakObjectProperty"
                                | "InterfaceProperty"
                        )
                    ) =>
            {
                Self::ObjectRefArray
            }
            _ => Self::Ordinary,
        }
    }
}

// Every shortcut checks its current payload. A miss uses the ordinary diagnostic path.
#[inline]
pub(crate) fn decode_replayed_property_record<'a>(
    source: &'a [u8],
    record: &mut PropertyRecord,
    package: &'a Package,
    scope: DecodeScope<'_, 'a>,
    plan: ReplayDecodePlan,
) -> Result<(), PropertyError> {
    // A prepared `NotRequested` already holds this filter's answer for this header.
    let requested = !matches!(plan, ReplayDecodePlan::NotRequested)
        && scope.filter.is_none_or(|filter| {
            scope.is_decoder_read(package, record) || filter.decode(package, record)
        });
    if !requested {
        record.value = PropertyValue::Raw {
            reason: RawReason::NotRequested,
        };
        return Ok(());
    }
    let value = match plan {
        ReplayDecodePlan::Ordinary | ReplayDecodePlan::NotRequested => None,
        ReplayDecodePlan::Name | ReplayDecodePlan::Enum | ReplayDecodePlan::String => (|| {
            let mut payload = Reader::new(source)
                .bounded(record.payload, "Property.Payload")
                .ok()?;
            let path = PropertyPath {
                package,
                name: record.name,
            };
            let value = match plan {
                ReplayDecodePlan::Name => {
                    PropertyValue::Name(payload.read_name_ref(&format_args!("{path}.Name")).ok()?)
                }
                ReplayDecodePlan::Enum => {
                    PropertyValue::Enum(payload.read_name_ref(&format_args!("{path}.Enum")).ok()?)
                }
                _ => PropertyValue::String(
                    payload.read_fstring(&format_args!("{path}.String")).ok()?,
                ),
            };
            (payload.remaining() == 0).then_some(value)
        })(),
        ReplayDecodePlan::Vector | ReplayDecodePlan::Rotator
            if scope.depth < MAX_PROPERTY_DECODE_DEPTH || record.flags.is_binary_or_native() =>
        {
            exact_scalar_bytes::<24>(source, record.payload).map(|bytes| {
                let (values, _) = bytes.as_chunks::<8>();
                let [x, y, z] = [
                    f64::from_le_bytes(values[0]),
                    f64::from_le_bytes(values[1]),
                    f64::from_le_bytes(values[2]),
                ];
                if matches!(plan, ReplayDecodePlan::Vector) {
                    PropertyValue::Vector(VectorValue { x, y, z })
                } else {
                    PropertyValue::Rotator(RotatorValue {
                        pitch: x,
                        yaw: y,
                        roll: z,
                    })
                }
            })
        }
        ReplayDecodePlan::Vector | ReplayDecodePlan::Rotator => None,
        ReplayDecodePlan::Guid => exact_scalar_bytes::<16>(source, record.payload).map(|bytes| {
            let (words, _) = bytes.as_chunks::<4>();
            PropertyValue::Guid(Guid {
                a: u32::from_le_bytes(words[0]),
                b: u32::from_le_bytes(words[1]),
                c: u32::from_le_bytes(words[2]),
                d: u32::from_le_bytes(words[3]),
            })
        }),
        ReplayDecodePlan::LinearColor => {
            exact_scalar_bytes::<16>(source, record.payload).map(|bytes| {
                let (words, _) = bytes.as_chunks::<4>();
                PropertyValue::LinearColor(LinearColorValue {
                    r: f32::from_le_bytes(words[0]),
                    g: f32::from_le_bytes(words[1]),
                    b: f32::from_le_bytes(words[2]),
                    a: f32::from_le_bytes(words[3]),
                })
            })
        }
        ReplayDecodePlan::Color => exact_scalar_bytes::<4>(source, record.payload).map(|bytes| {
            PropertyValue::Color(ColorValue {
                b: bytes[0],
                g: bytes[1],
                r: bytes[2],
                a: bytes[3],
            })
        }),
        ReplayDecodePlan::IntPoint => {
            exact_scalar_bytes::<8>(source, record.payload).map(|bytes| {
                let (words, _) = bytes.as_chunks::<4>();
                PropertyValue::IntPoint(IntPointValue {
                    x: i32::from_le_bytes(words[0]),
                    y: i32::from_le_bytes(words[1]),
                })
            })
        }
        ReplayDecodePlan::DateTime => exact_scalar_bytes::<8>(source, record.payload)
            .map(|bytes| PropertyValue::DateTime(i64::from_le_bytes(bytes))),
        ReplayDecodePlan::ObjectRefArray => (|| {
            let start = usize::try_from(record.payload.offset()).ok()?;
            let len = usize::try_from(record.payload.len()).ok()?;
            if len < 4 {
                return None;
            }
            let slice = source.get(start..start.checked_add(len)?)?;
            let count = i32::from_le_bytes(slice[..4].try_into().ok()?);
            let count = usize::try_from(count).ok()?;
            if count.checked_mul(4)?.checked_add(4)? != len {
                return None;
            }
            // The ordinary reader's limits; a count beyond either takes its diagnostic path.
            let limits = crate::archive::ArchiveLimits::default();
            if count > limits.max_array_elements
                || count.checked_mul(std::mem::size_of::<PropertyValue>())?
                    > limits.max_allocation_bytes
            {
                return None;
            }
            let mut values = Vec::with_capacity(count);
            let (chunks, _) = slice[4..].as_chunks::<4>();
            for chunk in chunks {
                values.push(PropertyValue::ObjectRef(PackageIndex::from_raw(
                    i32::from_le_bytes(*chunk),
                )));
            }
            Some(PropertyValue::Array(values))
        })(),
        ReplayDecodePlan::Int32 => exact_scalar_bytes::<4>(source, record.payload)
            .map(|bytes| PropertyValue::Int(i64::from(i32::from_le_bytes(bytes)))),
        ReplayDecodePlan::Float => exact_scalar_bytes::<4>(source, record.payload)
            .map(|bytes| PropertyValue::Float(f32::from_le_bytes(bytes))),
        ReplayDecodePlan::Double => exact_scalar_bytes::<8>(source, record.payload)
            .map(|bytes| PropertyValue::Double(f64::from_le_bytes(bytes))),
        ReplayDecodePlan::ObjectRef => {
            exact_scalar_bytes::<4>(source, record.payload).map(|bytes| {
                PropertyValue::ObjectRef(PackageIndex::from_raw(i32::from_le_bytes(bytes)))
            })
        }
        ReplayDecodePlan::Bool => exact_scalar_bytes::<0>(source, record.payload)
            .map(|_| PropertyValue::Bool(record.flags.bool_value())),
        ReplayDecodePlan::UInt8 => exact_scalar_bytes::<1>(source, record.payload)
            .map(|bytes| PropertyValue::UInt(u64::from(bytes[0]))),
        ReplayDecodePlan::UInt32 => exact_scalar_bytes::<4>(source, record.payload)
            .map(|bytes| PropertyValue::UInt(u64::from(u32::from_le_bytes(bytes)))),
        ReplayDecodePlan::Int64 => exact_scalar_bytes::<8>(source, record.payload)
            .map(|bytes| PropertyValue::Int(i64::from_le_bytes(bytes))),
        ReplayDecodePlan::UInt64 => exact_scalar_bytes::<8>(source, record.payload)
            .map(|bytes| PropertyValue::UInt(u64::from_le_bytes(bytes))),
    };
    if let Some(value) = value {
        record.value = value;
        Ok(())
    } else {
        decode_property_record(source, record, package, scope)
    }
}

fn decode_property_record<'a>(
    source: &'a [u8],
    record: &mut PropertyRecord,
    package: &'a Package,
    scope: DecodeScope<'_, 'a>,
) -> Result<(), PropertyError> {
    if let Some(reason) = scope.known_gap(record) {
        record.value = PropertyValue::Raw { reason };
        return Ok(());
    }
    if let Err(error) = decode_property_record_inner(source, record, package, scope) {
        if !package.summary.versions.uses_legacy_property_tags() && error.raw_reason().is_none() {
            return Err(error);
        }
        let reason = error.raw_reason().cloned().unwrap_or_else(|| {
            if error.kind() == crate::property::PropertyErrorKind::UnsupportedVersion {
                RawReason::FeatureUnavailableForEngineVersion(error.to_string().into())
            } else {
                RawReason::LegacyDecoderRejected(error.to_string().into())
            }
        });
        record.value = PropertyValue::Raw { reason };
    }
    // Retry only an actual unsupported history, after the original decoder has
    // established its raw result. A failed whole-record probe retains that result,
    // even when an earlier container element decoded successfully in the probe.
    if scope.text_budget.is_none()
        && matches!(
            record.value,
            PropertyValue::Raw {
                reason: RawReason::UnsupportedTextHistory(1 | 2)
            }
        )
        && let Some(value) = text_formats::retry_record(source, record, package, scope)
    {
        record.value = value;
    }
    scope.remember_gap(record);
    Ok(())
}

// An unexpected width or source range falls back to the ordinary reader, which
// owns malformed/trailing-byte diagnostics and legacy raw-value behavior.
#[inline]
fn exact_scalar_bytes<const N: usize>(
    source: &[u8],
    span: crate::archive::Span,
) -> Option<[u8; N]> {
    if span.len() != crate::convert::u64_from_usize(N) {
        return None;
    }
    let start = usize::try_from(span.offset()).ok()?;
    source.get(start..start.checked_add(N)?)?.try_into().ok()
}

fn decode_property_record_inner<'a>(
    source: &'a [u8],
    record: &mut PropertyRecord,
    package: &'a Package,
    scope: DecodeScope<'_, 'a>,
) -> Result<(), PropertyError> {
    if record.flags.is_skipped() {
        record.value = PropertyValue::Raw {
            reason: RawReason::DecoderRejected(
                "property serialization was skipped".to_owned().into(),
            ),
        };
        return Ok(());
    }

    let type_tree = &record.type_name;
    let Some(type_name) = package.resolve_name_cow(type_tree.name) else {
        record.value = PropertyValue::Raw {
            reason: RawReason::DecoderRejected("unresolved property type name".to_owned().into()),
        };
        return Ok(());
    };

    if !record.flags.is_binary_or_native() {
        let value = match type_name.as_ref() {
            "IntProperty" | "Int32Property" => exact_scalar_bytes::<4>(source, record.payload)
                .map(|bytes| PropertyValue::Int(i64::from(i32::from_le_bytes(bytes)))),
            "FloatProperty" => exact_scalar_bytes::<4>(source, record.payload)
                .map(|bytes| PropertyValue::Float(f32::from_le_bytes(bytes))),
            "DoubleProperty" => exact_scalar_bytes::<8>(source, record.payload)
                .map(|bytes| PropertyValue::Double(f64::from_le_bytes(bytes))),
            "ObjectProperty" | "ClassProperty" | "WeakObjectProperty" | "InterfaceProperty" => {
                exact_scalar_bytes::<4>(source, record.payload).map(|bytes| {
                    PropertyValue::ObjectRef(PackageIndex::from_raw(i32::from_le_bytes(bytes)))
                })
            }
            "BoolProperty" => exact_scalar_bytes::<0>(source, record.payload)
                .map(|_| PropertyValue::Bool(record.flags.bool_value())),
            _ => None,
        };
        if let Some(value) = value {
            record.value = value;
            return Ok(());
        }
    }

    let reader = Reader::new(source);
    let mut payload = reader.bounded(record.payload, "Property.Payload")?;
    // The name map outlives the whole decode, so resolve names by borrow and
    // render the error breadcrumb lazily — nothing here allocates unless a
    // reader actually fails.
    let path = PropertyPath {
        package,
        name: record.name,
    };

    let legacy = package.summary.versions.uses_legacy_property_tags();
    let decoded = if let Some(value) = legacy_byte_enum_array(record, &mut payload, package, &path)
    {
        value
    } else if record.flags.is_binary_or_native() || (legacy && type_name == "StructProperty") {
        match decode_binary_or_native_value(
            source,
            scope,
            TypeSpec {
                name: type_name.as_ref(),
                tree: type_tree,
                struct_guid: record.struct_guid,
            },
            &mut payload,
            package,
            &path,
        ) {
            Ok(Some(value)) => value,
            Ok(None)
                if matches!(
                    type_name.as_ref(),
                    "ArrayProperty" | "SetProperty" | "MapProperty"
                ) || (type_name == "StructProperty"
                    && (legacy || is_tagged_fallback_native_struct(package, type_tree))) =>
            {
                match decode_typed_value(
                    source,
                    TypeSpec {
                        name: type_name.as_ref(),
                        tree: type_tree,
                        struct_guid: record.struct_guid,
                    },
                    record.flags,
                    &mut payload,
                    package,
                    &path,
                    scope,
                ) {
                    Ok(Some(value)) => value,
                    Ok(None) => {
                        record.value = PropertyValue::Raw {
                            reason: RawReason::UnsupportedType,
                        };
                        return Ok(());
                    }
                    Err(error)
                        if type_name == "StructProperty"
                            && is_tagged_fallback_native_struct(package, type_tree)
                            && resolve_struct_type_name(package, type_tree).as_deref()
                                != Some("AnimNotifyEvent") =>
                    {
                        record.value = PropertyValue::Raw {
                            reason: RawReason::DecoderRejected(error.to_string().into()),
                        };
                        return Ok(());
                    }
                    Err(error) => return Err(error),
                }
            }
            Ok(None) => {
                record.value = PropertyValue::Raw {
                    reason: RawReason::UnsupportedType,
                };
                return Ok(());
            }
            Err(error) => return Err(error),
        }
    } else {
        match decode_typed_value(
            source,
            TypeSpec {
                name: type_name.as_ref(),
                tree: type_tree,
                struct_guid: record.struct_guid,
            },
            record.flags,
            &mut payload,
            package,
            &path,
            scope,
        ) {
            Ok(Some(value)) => value,
            Ok(None) => {
                record.value = PropertyValue::Raw {
                    reason: RawReason::UnsupportedType,
                };
                return Ok(());
            }
            Err(error) => return Err(error),
        }
    };

    if payload.remaining() != 0 {
        record.value = PropertyValue::Raw {
            reason: RawReason::DecoderRejected(
                format!(
                    "{} trailing bytes left in decoded {type_name} payload",
                    payload.remaining()
                )
                .into(),
            ),
        };
        return Ok(());
    }

    record.value = decoded;
    Ok(())
}

fn decode_typed_value<'a>(
    source: &'a [u8],
    type_spec: TypeSpec<'_>,
    flags: PropertyTagFlags,
    payload: &mut Reader<'_>,
    package: &'a Package,
    path: &dyn fmt::Display,
    scope: DecodeScope<'_, 'a>,
) -> Result<Option<PropertyValue>, PropertyError> {
    // Every arm passes its error breadcrumb lazily: readers and nested decoders only
    // stringify `path` when they actually fail, so the happy path is allocation-free.
    match type_spec.name {
        "OptionalProperty" => Ok(optionals::decode(
            source,
            type_spec.tree,
            payload,
            package,
            path,
            scope,
            ContainerSerializer::from_tag(package, flags),
        )),
        "BoolProperty" => Ok(Some(PropertyValue::Bool(flags.bool_value()))),
        "Int8Property" => Ok(Some(PropertyValue::Int(i64::from(
            payload.read_i8(&format_args!("{path}.Int8"))?,
        )))),
        "Int16Property" => Ok(Some(PropertyValue::Int(i64::from(
            payload.read_i16(&format_args!("{path}.Int16"))?,
        )))),
        "IntProperty" | "Int32Property" => Ok(Some(PropertyValue::Int(i64::from(
            payload.read_i32(&format_args!("{path}.Int32"))?,
        )))),
        "Int64Property" => Ok(Some(PropertyValue::Int(
            payload.read_i64(&format_args!("{path}.Int64"))?,
        ))),
        "UInt8Property" => Ok(Some(PropertyValue::UInt(u64::from(
            payload.read_u8(&format_args!("{path}.UInt8"))?,
        )))),
        // A `ByteProperty` backed by a `UEnum` serializes its value as the enum
        // entry `FName` (8 bytes); a plain byte serializes as a single `u8`
        // (`UByteProperty::SerializeItem`). The payload size disambiguates.
        "ByteProperty" if payload.remaining() != 1 => Ok(Some(PropertyValue::Enum(
            payload.read_name_ref(&format_args!("{path}.Enum"))?,
        ))),
        "ByteProperty" => Ok(Some(PropertyValue::UInt(u64::from(
            payload.read_u8(&format_args!("{path}.UInt8"))?,
        )))),
        "UInt16Property" => Ok(Some(PropertyValue::UInt(u64::from(
            payload.read_u16(&format_args!("{path}.UInt16"))?,
        )))),
        "UInt32Property" => Ok(Some(PropertyValue::UInt(u64::from(
            payload.read_u32(&format_args!("{path}.UInt32"))?,
        )))),
        "UInt64Property" => Ok(Some(PropertyValue::UInt(
            payload.read_u64(&format_args!("{path}.UInt64"))?,
        ))),
        "FloatProperty" => Ok(Some(PropertyValue::Float(
            payload.read_f32(&format_args!("{path}.Float"))?,
        ))),
        "DoubleProperty" => Ok(Some(PropertyValue::Double(
            payload.read_f64(&format_args!("{path}.Double"))?,
        ))),
        "NameProperty" => Ok(Some(PropertyValue::Name(
            payload.read_name_ref(&format_args!("{path}.Name"))?,
        ))),
        "EnumProperty" => Ok(Some(PropertyValue::Enum(
            payload.read_name_ref(&format_args!("{path}.Enum"))?,
        ))),
        "StrProperty" => Ok(Some(PropertyValue::String(
            payload.read_fstring(&format_args!("{path}.String"))?,
        ))),
        "FieldPathProperty" => Ok(native_values::field_path(payload, package, path)),
        "DelegateProperty"
        | "MulticastDelegateProperty"
        | "MulticastInlineDelegateProperty"
        | "MulticastSparseDelegateProperty" => Ok(native_values::delegates::optional(
            type_spec.name,
            payload,
            package,
            path,
        )),
        "TextProperty" => {
            if let Some(budget) = scope.text_budget {
                let mut probe = payload.clone();
                if let Some(text) = text_formats::read_text(&mut probe, package, path, 0, budget) {
                    *payload = probe;
                    return Ok(Some(PropertyValue::Text(Box::new(text))));
                }
            }
            decode_text_value(payload, package, path)
                .map(|text| text.map(|text| PropertyValue::Text(Box::new(text))))
        }
        "ObjectProperty" | "ClassProperty" | "WeakObjectProperty" | "InterfaceProperty" => {
            Ok(Some(PropertyValue::ObjectRef(PackageIndex::from_raw(
                payload.read_i32(&format_args!("{path}.ObjectRef"))?,
            ))))
        }
        "LazyObjectProperty" => Ok(Some(PropertyValue::Guid(
            payload.read_guid(&format_args!("{path}.Guid"))?,
        ))),
        "SoftObjectProperty" | "SoftClassProperty" => Ok(Some(PropertyValue::SoftObjectPath(
            decode_soft_object_path(payload, path, package)?,
        ))),
        "ArrayProperty" => {
            let serializer = ContainerSerializer::from_tag(package, flags);
            decode_array_value(
                source,
                type_spec.tree,
                payload,
                package,
                path,
                scope,
                serializer,
            )
            .map(Some)
        }
        "SetProperty" => {
            let serializer = ContainerSerializer::from_tag(package, flags);
            decode_set_value(
                source,
                type_spec.tree,
                payload,
                package,
                path,
                scope,
                serializer,
            )
            .map(Some)
        }
        "MapProperty" => {
            let serializer = ContainerSerializer::from_tag(package, flags);
            decode_map_value(
                source,
                type_spec.tree,
                payload,
                package,
                path,
                scope,
                serializer,
            )
            .map(Some)
        }
        "StructProperty" => {
            let facts = struct_facts(package, type_spec);
            decode_struct_value(
                source, type_spec, &facts, payload, package, path, scope, None,
            )
            .map(Some)
        }
        _ => Ok(None),
    }
}

/// Decodes `FSoftObjectPath` / `TSoftObjectPtr` wire format.
///
/// Editor packages with a package-level soft object path table store a 4-byte
/// index into that table. Inline paths use one asset FName before 1007 and
/// package/asset FNames from 1007, followed by the subpath string.
pub(super) fn decode_soft_object_path(
    payload: &mut Reader<'_>,
    path: &dyn std::fmt::Display,
    package: &Package,
) -> Result<String, PropertyError> {
    // UE 5.7 LinkerLoad.cpp, ADD_SOFTOBJECTPATH_LIST (1008).
    if package.summary.versions.is_at_least_ue5(1008) && !package.soft_object_paths.is_empty() {
        if payload.remaining() != 4 {
            return Err(PropertyError::new(
                crate::property::PropertyErrorKind::MalformedData,
                Some(payload.tell()),
                path,
                format!(
                    "table-backed soft object path payload must be exactly 4 bytes, got {}",
                    payload.remaining()
                ),
            ));
        }
        let index = payload.read_i32(&format_args!("{path}.SoftObjectPathIndex"))?;
        if index < 0 {
            return Err(PropertyError::new(
                crate::property::PropertyErrorKind::MalformedData,
                Some(payload.tell() - 4),
                path,
                format!("soft object path index must be non-negative, got {index}"),
            ));
        }
        let index = usize::try_from(index).map_err(|error| {
            PropertyError::new(
                crate::property::PropertyErrorKind::MalformedData,
                Some(payload.tell()),
                path,
                format!("soft object path index does not fit in usize: {error}"),
            )
        })?;
        return package
            .soft_object_paths
            .get(index)
            .cloned()
            .ok_or_else(|| {
                PropertyError::new(
                    crate::property::PropertyErrorKind::MalformedData,
                    Some(payload.tell()),
                    path,
                    format!(
                        "soft object path index {index} is out of range (table size {})",
                        package.soft_object_paths.len()
                    ),
                )
            });
    }

    // UE 5.3 SoftObjectPath.cpp, FSOFTOBJECTPATH_REMOVE_ASSET_PATH_FNAMES (1007).
    if !package.summary.versions.is_at_least_ue5(1007) {
        let asset = payload.read_name_ref(&format_args!("{path}.AssetPathName"))?;
        let asset = package.resolve_name(asset).ok_or_else(|| {
            unsupported_container_type(payload, path, "soft path", "unresolved asset name")
        })?;
        let subpath = payload.read_fstring(&format_args!("{path}.SubPath"))?;
        return Ok(if asset == "None" {
            String::new()
        } else if subpath.is_empty() {
            asset
        } else {
            format!("{asset}:{subpath}")
        });
    }
    let package_name = payload.read_name_ref(&format_args!("{path}.PackageName"))?;
    let asset_name = payload.read_name_ref(&format_args!("{path}.AssetName"))?;
    let resolve = |name| {
        package.resolve_name(name).ok_or_else(|| {
            unsupported_container_type(payload, path, "soft path", "unresolved name")
        })
    };
    let package_name = resolve(package_name)?;
    let asset_name = resolve(asset_name)?;
    let subpath = if package.summary.versions.uses_legacy_property_tags() {
        payload.read_fstring(&format_args!("{path}.SubPath"))?
    } else {
        payload.read_soft_object_subpath(&format_args!("{path}.SubPath"))?
    };
    if package_name == "None" {
        return Ok(String::new());
    }
    let asset = if asset_name == "None" {
        package_name
    } else {
        format!("{package_name}.{asset_name}")
    };
    Ok(if subpath.is_empty() {
        asset
    } else {
        format!("{asset}:{subpath}")
    })
}

fn decode_binary_or_native_value<'a>(
    source: &'a [u8],
    scope: DecodeScope<'_, 'a>,
    type_spec: TypeSpec<'_>,
    payload: &mut Reader<'_>,
    package: &'a Package,
    path: &dyn fmt::Display,
) -> Result<Option<PropertyValue>, PropertyError> {
    if type_spec.name == "OptionalProperty" {
        return Ok(optionals::decode(
            source,
            type_spec.tree,
            payload,
            package,
            path,
            scope,
            ContainerSerializer::BinaryOrNative,
        ));
    }
    // Legacy UUserDefinedStruct tags retain a custom GUID even when their short
    // name collides with a native type. Their payload is a tagged field stream.
    if type_spec.is_user_defined_struct() {
        return Ok(None);
    }
    if matches!(
        type_spec.name,
        "DelegateProperty"
            | "MulticastDelegateProperty"
            | "MulticastInlineDelegateProperty"
            | "MulticastSparseDelegateProperty"
    ) {
        return Ok(native_values::delegates::optional(
            type_spec.name,
            payload,
            package,
            path,
        ));
    }
    let type_tree = type_spec.tree;
    if type_spec.name == "StructProperty" {
        if let Some(value) = locators::decode(source, type_tree, payload, package, path, scope) {
            return Ok(Some(value));
        }
        if let Some(value) = native_values::optional_struct(type_tree, payload, package, path) {
            return Ok(Some(value));
        }
        if let Some(value) = native_values::math_struct(
            resolve_math_struct_name(package, type_tree)
                .as_deref()
                .unwrap_or(""),
            payload,
            package,
            path,
        )? {
            return Ok(Some(value));
        }
        if let Some(type_path) = resolve_struct_type_path(package, type_tree)
            && let Some(value) =
                native_values::generated_value(source, type_path, payload, package, path, scope)?
        {
            return Ok(Some(value));
        }
        let struct_name = resolve_struct_type_name(package, type_tree);
        if let Some(name) = &struct_name
            && (package.summary.versions.ue5 == 0
                || !is_niagara_variable(name)
                || has_niagara_identity(package, type_tree))
            && let Some(value) =
                native_values::known_struct(source, name, payload, package, path, scope)?
        {
            return Ok(Some(value));
        }
        match struct_name.as_deref() {
            Some("IntPoint") => {
                return Ok(Some(PropertyValue::IntPoint(decode_int_point_value(
                    payload, path,
                )?)));
            }
            Some("Guid") => {
                return Ok(Some(PropertyValue::Guid(decode_guid_value(payload, path)?)));
            }
            Some("Color") => {
                return Ok(Some(PropertyValue::Color(decode_color_value(
                    payload, path,
                )?)));
            }
            Some("LinearColor") => {
                return Ok(Some(PropertyValue::LinearColor(decode_linear_color_value(
                    payload, path,
                )?)));
            }
            Some("DateTime") => {
                return Ok(Some(PropertyValue::DateTime(decode_date_time_value(
                    payload, path,
                )?)));
            }
            Some("MovieSceneFrameRange") => {
                return Ok(Some(PropertyValue::FrameRange(decode_frame_range_value(
                    payload, path,
                )?)));
            }
            _ => {}
        }
    }

    Ok(None)
}

fn decode_date_time_value(
    payload: &mut Reader<'_>,
    path: &dyn std::fmt::Display,
) -> Result<i64, PropertyError> {
    if payload.remaining() != 8 {
        return Err(PropertyError::new(
            crate::property::PropertyErrorKind::MalformedData,
            Some(payload.tell()),
            path,
            format!("unsupported FDateTime payload size {}", payload.remaining()),
        ));
    }
    payload
        .read_i64(&format_args!("{path}.Ticks"))
        .map_err(PropertyError::from)
}

fn decode_int_point_value(
    payload: &mut Reader<'_>,
    path: &dyn std::fmt::Display,
) -> Result<IntPointValue, PropertyError> {
    if payload.remaining() != 8 {
        return Err(PropertyError::new(
            crate::property::PropertyErrorKind::MalformedData,
            Some(payload.tell()),
            path,
            format!("unsupported FIntPoint payload size {}", payload.remaining()),
        ));
    }

    Ok(IntPointValue {
        x: payload.read_i32(&format_args!("{path}.X"))?,
        y: payload.read_i32(&format_args!("{path}.Y"))?,
    })
}

/// Only a tagged property's exact span proves the stride; nested container readers may
/// include subsequent elements. Probe without changing the existing fallback on rejection.
fn legacy_byte_enum_array(
    record: &PropertyRecord,
    payload: &mut Reader<'_>,
    package: &Package,
    path: &(impl fmt::Display + ?Sized),
) -> Option<PropertyValue> {
    // UE 4.27 / 5.7 / 5.8 PropertyByte.cpp FByteProperty::SerializeItem saves an enum
    // as an FName, but a plain byte as uint8. Legacy array tags save only InnerType,
    // omitting the enum identity (PropertyTag.cpp). The complete bounded array size
    // distinguishes these homogeneous layouts for non-empty arrays.
    if !package.summary.versions.uses_legacy_property_tags()
        || package.resolve_name_str(record.type_name.name) != Some("ArrayProperty")
        || record.type_name.parameters.len() != 1
    {
        return None;
    }
    let inner = record.type_name.parameters.first()?;
    if package.resolve_name_str(inner.name) != Some("ByteProperty") || !inner.parameters.is_empty()
    {
        return None;
    }
    let mut probe = payload.clone();
    let count = probe.read_count(&format_args!("{path}.Count")).ok()?;
    if count == 0 || (count as u64).checked_mul(8) != Some(probe.remaining()) {
        return None;
    }
    let capacity = probe
        .checked_vec_capacity::<PropertyValue>(count, 8, path)
        .ok()?;
    let mut values = Vec::with_capacity(capacity);
    for _ in 0..count {
        let name = probe.read_name_ref(path).ok()?;
        package.resolve_name_cow(name)?;
        values.push(PropertyValue::Enum(name));
    }
    *payload = probe;
    Some(PropertyValue::Array(values))
}

fn decode_array_value<'a>(
    source: &'a [u8],
    type_tree: &PropertyTypeName,
    payload: &mut Reader<'_>,
    package: &'a Package,
    path: &dyn std::fmt::Display,
    scope: DecodeScope<'_, 'a>,
    serializer: ContainerSerializer,
) -> Result<PropertyValue, PropertyError> {
    let (inner_type, inner_name) = resolve_inner_type(package, type_tree, path, "ArrayProperty")?;

    let count = payload.read_count(&format_args!("{path}.Count"))?;
    // UE 4.27/5.3 PropertyArray.cpp, VER_UE4_INNER_ARRAY_TAG_INFO;
    // UE 5.7 removes this inner envelope at PROPERTY_TAG_COMPLETE_TYPE_NAME (1012).
    if package.summary.versions.uses_legacy_property_tags() && inner_name == "StructProperty" {
        let name = payload.read_name_ref(&format_args!("{path}.InnerTag.Name"))?;
        let inner_tag = crate::property::read_legacy_property_tag(
            payload,
            &package.summary.versions,
            &package.names,
            name,
            path,
        )?;
        if package.resolve_name(inner_tag.type_name.name).as_deref() != Some("StructProperty") {
            return Err(unsupported_container_type(
                payload,
                path,
                "array inner tag",
                "non-struct",
            ));
        }
        let mut inner_payload = Reader::new(source).bounded(inner_tag.payload, path)?;
        let value = decode_array_elements(
            source,
            TypeSpec {
                name: &inner_name,
                tree: &inner_tag.type_name,
                struct_guid: inner_tag.struct_guid,
            },
            &mut inner_payload,
            package,
            path,
            scope,
            count,
            serializer,
        )?;
        if inner_payload.remaining() != 0 {
            return Err(unsupported_container_type(
                &inner_payload,
                path,
                "array inner payload",
                "trailing bytes",
            ));
        }
        return Ok(value);
    }
    decode_array_elements(
        source,
        TypeSpec {
            name: &inner_name,
            tree: inner_type,
            struct_guid: None,
        },
        payload,
        package,
        path,
        scope,
        count,
        serializer,
    )
}

#[allow(clippy::too_many_arguments)]
fn decode_array_elements<'a>(
    source: &'a [u8],
    inner: TypeSpec<'_>,
    payload: &mut Reader<'_>,
    package: &'a Package,
    path: &dyn std::fmt::Display,
    scope: DecodeScope<'_, 'a>,
    count: usize,
    serializer: ContainerSerializer,
) -> Result<PropertyValue, PropertyError> {
    let facts = struct_facts(package, inner);
    let mut decoded_new_layout = false;
    let is_new_layout = speculative_container_struct(package, inner.tree, serializer);
    let mut replays = ElementReplays::default();
    replays.learn_for(ElementReplays::eligible(package, inner, scope), count);
    let result = (|| {
        let capacity = payload.checked_vec_capacity::<PropertyValue>(
            count,
            minimum_serialized_size(inner.name, inner.tree),
            &format_args!("{path}.Count"),
        )?;
        let mut values = Vec::with_capacity(capacity);
        // Fixed-size scalars take decode_container_element's fixed-size branch with nothing
        // before it applying; the element breadcrumb is rendered only if an element fails.
        if !inner.is_user_defined_struct()
            && inner.name != "StructProperty"
            && let Some(byte_count) = facts.fixed_size
        {
            if let Some(kind) = ScalarKind::from_type(inner) {
                // checked_vec_capacity already validated count * byte_count against remaining
                // bytes and integer overflow; no element decoding in this branch can fail.
                let bytes = payload.read_bytes(count * byte_count, path)?;
                for element in bytes.chunks_exact(byte_count) {
                    values.push(kind.decode(element));
                    decoded_new_layout |= is_new_layout;
                }
                return Ok(PropertyValue::Array(values));
            }
            for index in 0..count {
                let element_path = ElementPath::new(path, "", index, "");
                let mut element_payload = payload
                    .take_bounded(crate::convert::u64_from_usize(byte_count), &element_path)?;
                let value = decode_typed_value(
                    source,
                    inner,
                    PropertyTagFlags::default(),
                    &mut element_payload,
                    package,
                    &element_path,
                    scope,
                )?
                .ok_or_else(|| {
                    unsupported_container_type(payload, &element_path, "array element", inner.name)
                })?;
                values.push(value);
                decoded_new_layout |= is_new_layout;
            }
            return Ok(PropertyValue::Array(values));
        }
        for index in 0..count {
            let element_path = ElementPath::new(path, "", index, "");
            values.push(
                decode_container_element(
                    source,
                    inner,
                    &facts,
                    payload,
                    package,
                    &element_path,
                    scope,
                    serializer,
                    Some(&mut replays),
                )?
                .ok_or_else(|| {
                    unsupported_container_type(payload, &element_path, "array element", inner.name)
                })?,
            );
            decoded_new_layout |= is_new_layout;
        }
        Ok(PropertyValue::Array(values))
    })();
    result.map_err(|error| preserve_opaque_container(error, decoded_new_layout))
}

/// The `{path}{field}[{index}]{suffix}` breadcrumb of a container element, formatted only when
/// an error needs it.
struct ElementPath<'a> {
    path: &'a dyn fmt::Display,
    field: &'static str,
    index: usize,
    suffix: &'static str,
}

impl<'a> ElementPath<'a> {
    fn new(
        path: &'a dyn fmt::Display,
        field: &'static str,
        index: usize,
        suffix: &'static str,
    ) -> Self {
        Self {
            path,
            field,
            index,
            suffix,
        }
    }
}

impl fmt::Display for ElementPath<'_> {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            formatter,
            "{}{}[{}]{}",
            self.path, self.field, self.index, self.suffix
        )
    }
}

fn decode_set_value<'a>(
    source: &'a [u8],
    type_tree: &PropertyTypeName,
    payload: &mut Reader<'_>,
    package: &'a Package,
    path: &dyn std::fmt::Display,
    scope: DecodeScope<'_, 'a>,
    serializer: ContainerSerializer,
) -> Result<PropertyValue, PropertyError> {
    let mut decoded_new_layout = false;
    let result = (|| {
        let (element_type, element_name) =
            resolve_inner_type(package, type_tree, path, "SetProperty")?;

        let element_spec = TypeSpec {
            name: &element_name,
            tree: element_type,
            struct_guid: None,
        };
        let facts = struct_facts(package, element_spec);

        let is_new_layout = speculative_container_struct(package, element_type, serializer);
        let eligible = ElementReplays::eligible(package, element_spec, scope);
        let mut replays = ElementReplays::default();
        let remove_count = payload.read_i32(&format_args!("{path}.ElementsToRemove.Count"))?;
        if remove_count < 0 {
            return Err(PropertyError::new(
                crate::property::PropertyErrorKind::MalformedData,
                Some(payload.tell()),
                path,
                format!("set ElementsToRemove count must be non-negative, got {remove_count}"),
            ));
        }
        payload.checked_vec_capacity::<PropertyValue>(
            crate::convert::usize_from_checked(remove_count),
            minimum_serialized_size(&element_name, element_type),
            &format_args!("{path}.ElementsToRemove.Count"),
        )?;
        replays.learn_for(eligible, crate::convert::usize_from_checked(remove_count));
        for index in 0..crate::convert::usize_from_checked(remove_count) {
            let element_path = ElementPath::new(path, ".ElementsToRemove", index, "");
            decode_container_element(
                source,
                element_spec,
                &facts,
                payload,
                package,
                &element_path,
                scope,
                serializer,
                Some(&mut replays),
            )?
            .ok_or_else(|| {
                unsupported_container_type(payload, &element_path, "set element", &element_name)
            })?;
            decoded_new_layout |= is_new_layout;
        }

        let count = payload.read_count(&format_args!("{path}.Elements.Count"))?;
        let capacity = payload.checked_vec_capacity::<PropertyValue>(
            count,
            minimum_serialized_size(&element_name, element_type),
            &format_args!("{path}.Elements.Count"),
        )?;
        let mut values = Vec::with_capacity(capacity);
        replays.learn_for(eligible, count);
        for index in 0..count {
            let element_path = ElementPath::new(path, ".Elements", index, "");
            values.push(
                decode_container_element(
                    source,
                    element_spec,
                    &facts,
                    payload,
                    package,
                    &element_path,
                    scope,
                    serializer,
                    Some(&mut replays),
                )?
                .ok_or_else(|| {
                    unsupported_container_type(payload, &element_path, "set element", &element_name)
                })?,
            );
            decoded_new_layout |= is_new_layout;
        }
        Ok(PropertyValue::Set(values))
    })();
    result.map_err(|error| preserve_opaque_container(error, decoded_new_layout))
}

fn decode_map_value<'a>(
    source: &'a [u8],
    type_tree: &PropertyTypeName,
    payload: &mut Reader<'_>,
    package: &'a Package,
    path: &dyn std::fmt::Display,
    scope: DecodeScope<'_, 'a>,
    serializer: ContainerSerializer,
) -> Result<PropertyValue, PropertyError> {
    let mut decoded_new_layout = false;
    let result = (|| {
        let (key_type, key_name) = resolve_map_key_type(package, type_tree, path)?;
        let (value_type, value_name) = resolve_map_value_type(package, type_tree, path)?;

        let key_spec = TypeSpec {
            name: &key_name,
            tree: key_type,
            struct_guid: None,
        };
        let key_facts = struct_facts(package, key_spec);
        let value_spec = TypeSpec {
            name: &value_name,
            tree: value_type,
            struct_guid: None,
        };
        let value_facts = struct_facts(package, value_spec);

        let new_key_layout = speculative_container_struct(package, key_type, serializer);
        let new_value_layout = speculative_container_struct(package, value_type, serializer);
        let keys_eligible = ElementReplays::eligible(package, key_spec, scope);
        let values_eligible = ElementReplays::eligible(package, value_spec, scope);
        let mut key_replays = ElementReplays::default();
        let mut value_replays = ElementReplays::default();
        let keys_to_remove = payload.read_i32(&format_args!("{path}.KeysToRemove.Count"))?;
        if keys_to_remove > 0 {
            payload.checked_vec_capacity::<PropertyValue>(
                crate::convert::usize_from_checked(keys_to_remove),
                minimum_serialized_size(&key_name, key_type),
                &format_args!("{path}.KeysToRemove.Count"),
            )?;
            key_replays.learn_for(
                keys_eligible,
                crate::convert::usize_from_checked(keys_to_remove),
            );
            for index in 0..crate::convert::usize_from_checked(keys_to_remove) {
                let element_path = ElementPath::new(path, ".KeysToRemove", index, "");
                decode_container_element(
                    source,
                    key_spec,
                    &key_facts,
                    payload,
                    package,
                    &element_path,
                    scope,
                    serializer,
                    Some(&mut key_replays),
                )?
                .ok_or_else(|| {
                    unsupported_container_type(payload, &element_path, "map key", &key_name)
                })?;
                decoded_new_layout |= new_key_layout;
            }
        } else if keys_to_remove != 0 && keys_to_remove != INDEX_NONE {
            return Err(PropertyError::new(
                crate::property::PropertyErrorKind::MalformedData,
                Some(payload.tell()),
                path,
                format!("unexpected map KeysToRemove count {keys_to_remove}"),
            ));
        }

        let count = payload.read_count(&format_args!("{path}.Entries.Count"))?;
        let entry_minimum = minimum_serialized_size(&key_name, key_type)
            .saturating_add(minimum_serialized_size(&value_name, value_type));
        let capacity = payload.checked_vec_capacity::<MapEntry>(
            count,
            entry_minimum,
            &format_args!("{path}.Entries.Count"),
        )?;
        let mut entries = Vec::with_capacity(capacity);
        key_replays.learn_for(keys_eligible, count);
        value_replays.learn_for(values_eligible, count);
        for index in 0..count {
            let element_path = ElementPath::new(path, ".Entries", index, ".Key");
            let key = decode_container_element(
                source,
                key_spec,
                &key_facts,
                payload,
                package,
                &element_path,
                scope,
                serializer,
                Some(&mut key_replays),
            )?
            .ok_or_else(|| {
                unsupported_container_type(payload, &element_path, "map key", &key_name)
            })?;
            decoded_new_layout |= new_key_layout;
            let element_path = ElementPath::new(path, ".Entries", index, ".Value");
            let value = decode_container_element(
                source,
                value_spec,
                &value_facts,
                payload,
                package,
                &element_path,
                scope,
                serializer,
                Some(&mut value_replays),
            )?
            .ok_or_else(|| {
                unsupported_container_type(payload, &element_path, "map value", &value_name)
            })?;
            decoded_new_layout |= new_value_layout;
            entries.push(MapEntry { key, value });
        }
        Ok(PropertyValue::Map(entries))
    })();
    result.map_err(|error| preserve_opaque_container(error, decoded_new_layout))
}

/// Decodes one container element. `element` is the container's replay of its tagged struct
/// elements; it is `Some` exactly when the value occupies an array, set or map slot.
#[allow(clippy::too_many_arguments)]
fn decode_container_element<'a>(
    source: &'a [u8],
    type_spec: TypeSpec<'_>,
    facts: &StructFacts<'_>,
    payload: &mut Reader<'_>,
    package: &'a Package,
    path: &dyn std::fmt::Display,
    scope: DecodeScope<'_, 'a>,
    serializer: ContainerSerializer,
    element: Option<&mut ElementReplays<'a>>,
) -> Result<Option<PropertyValue>, PropertyError> {
    if type_spec.name == "OptionalProperty" {
        return Ok(optionals::decode(
            source,
            type_spec.tree,
            payload,
            package,
            path,
            scope,
            serializer,
        ));
    }
    if type_spec.is_user_defined_struct() {
        return decode_struct_value(
            source, type_spec, facts, payload, package, path, scope, element,
        )
        .map(Some);
    }
    if type_spec.name == "StructProperty" {
        let math_name = &facts.math_name;
        if serializer != ContainerSerializer::Tagged
            && let Some(value) =
                locators::decode(source, type_spec.tree, payload, package, path, scope)
        {
            return Ok(Some(value));
        }
        if let Some(value) =
            native_values::math_struct(math_name.as_deref().unwrap_or(""), payload, package, path)?
        {
            return Ok(Some(value));
        }
        if matches!(
            facts.struct_name.as_deref(),
            Some("SoftObjectPath" | "SoftClassPath")
        ) && package.summary.versions.is_at_least_ue5(1008)
            && !package.soft_object_paths.is_empty()
        {
            let mut element = payload.take_bounded(4, path)?;
            return decode_soft_object_path(&mut element, path, package)
                .map(PropertyValue::SoftObjectPath)
                .map(Some);
        }
        if let Some(value) =
            decode_container_binary_struct(math_name.as_deref().unwrap_or(""), payload, path)?
        {
            return Ok(Some(value));
        }
        // UE5 recipes probe only qualified native values. On rejection, decode restores
        // the reader and the unchanged tagged/opaque container path below still applies.
        if (package.summary.versions.ue5 == 0
            || (serializer != ContainerSerializer::Tagged && facts.niagara_identity))
            && let Some(name) = &facts.struct_name
            && is_niagara_variable(name)
            && let Some(value) =
                native_values::niagara::decode(source, name, payload, package, path, scope)?
        {
            return Ok(Some(value));
        }
        // UE 4.27/5.3 PropertyMap.cpp and PropertySet.cpp omit struct identities.
        if package.summary.versions.uses_legacy_property_tags()
            && type_spec.tree.parameters.is_empty()
        {
            return decode_struct_value(
                source, type_spec, facts, payload, package, path, scope, element,
            )
            .map(Some)
            .map_err(|error| {
                error.with_raw_reason(RawReason::LegacyContainerElementWithoutTypeInformation)
            });
        }
    }
    // FBoolProperty::SerializeItem writes uint8 in containers (UE 5.7/5.8).
    // Scalar tagged booleans instead carry their value in the tag flags.
    if type_spec.name == "BoolProperty" {
        return Ok(Some(PropertyValue::Bool(payload.read_u8(path)? != 0)));
    }
    if type_spec.name == "StructProperty" && facts.struct_name.as_deref() == Some("RichCurveKey") {
        let mut element = payload.take_bounded(RICH_CURVE_KEY_SERIALIZED_BYTES, path)?;
        return native_values::known_struct(
            source,
            "RichCurveKey",
            &mut element,
            package,
            path,
            scope,
        );
    }

    if type_spec.name == "StructProperty" && facts.struct_name.as_deref() == Some("Guid") {
        let mut element_payload = payload.take_bounded(16, path)?;
        return Ok(Some(PropertyValue::Guid(
            element_payload.read_guid(&format_args!("{path}.Value"))?,
        )));
    }

    if type_spec.name == "FrameNumber"
        || (type_spec.name == "StructProperty"
            && facts.struct_name.as_deref() == Some("FrameNumber"))
    {
        let mut element_payload = payload.take_bounded(4, path)?;
        return Ok(Some(PropertyValue::Int(i64::from(
            element_payload.read_i32(&format_args!("{path}.Value"))?,
        ))));
    }

    if matches!(type_spec.name, "SoftObjectProperty" | "SoftClassProperty")
        && package.summary.versions.is_at_least_ue5(1008)
        && !package.soft_object_paths.is_empty()
    {
        let mut element_payload = payload.take_bounded(4, path)?;
        return decode_typed_value(
            source,
            type_spec,
            PropertyTagFlags::default(),
            &mut element_payload,
            package,
            path,
            scope,
        );
    }

    if let Some(byte_count) = facts.fixed_size {
        let mut element_payload =
            payload.take_bounded(crate::convert::u64_from_usize(byte_count), path)?;
        return decode_typed_value(
            source,
            type_spec,
            PropertyTagFlags::default(),
            &mut element_payload,
            package,
            path,
            scope,
        );
    }

    if type_spec.name == "StructProperty"
        && serializer != ContainerSerializer::Tagged
        && !type_spec.is_user_defined_struct()
        && let Some(value) = native_values::optional_struct(type_spec.tree, payload, package, path)
    {
        return Ok(Some(value));
    }

    if type_spec.name == "StructProperty"
        && let Some(struct_name) = &facts.unknown_layout_name
    {
        match serializer {
            // The owning tag (or a content-package struct identity) proves a tagged stream, so a
            // failure below is malformed data and propagates like any other modern payload.
            ContainerSerializer::Tagged => {}
            _ if facts.tagged_fallback && struct_name != "AnimNotifyEvent" => {
                return decode_struct_value(
                    source, type_spec, facts, payload, package, path, scope, element,
                )
                .map(Some)
                .map_err(|error| {
                    let detail = error.to_string();
                    error.with_raw_reason(RawReason::DecoderRejected(detail.into()))
                });
            }
            _ if facts.user_defined_identity || facts.tagged_fallback => {}
            // Some element type is binary or native and this one has no recipe. A tagged parse
            // could succeed on native bytes by accident (an int64 equal to the `None` name index
            // reads as an empty struct), so the property is skipped without guessing.
            ContainerSerializer::BinaryOrNative => {
                return Err(PropertyError::new(
                    crate::property::PropertyErrorKind::UnsupportedCapability,
                    Some(payload.tell()),
                    path,
                    format!("struct {struct_name} has no known binary or native layout"),
                )
                .with_raw_reason(RawReason::DecoderRejected(
                    format!(
                        "skipped: struct {struct_name} in a container is binary or native \
                     serialized and has no known layout"
                    )
                    .into(),
                )));
            }
            // Legacy tags carry no serializer evidence. Keep the tagged attempt they always had,
            // but a failure marks the owning property as skipped instead of failing the export.
            ContainerSerializer::Unknown => {
                return decode_struct_value(
                    source, type_spec, facts, payload, package, path, scope, element,
                )
                .map(Some)
                .map_err(|error| {
                    if error.raw_reason().is_some()
                        || error.kind() == crate::property::PropertyErrorKind::ResourceLimit
                    {
                        return error;
                    }
                    let reason = RawReason::DecoderRejected(format!(
                    "skipped: struct {struct_name} in a container has no known layout and did not \
                 decode as a tagged stream ({error})"
                ).into());
                    error.with_raw_reason(reason)
                });
            }
        }
    }

    if type_spec.name == "StructProperty" {
        return decode_struct_value(
            source, type_spec, facts, payload, package, path, scope, element,
        )
        .map(Some);
    }
    decode_typed_value(
        source,
        type_spec,
        PropertyTagFlags::default(),
        payload,
        package,
        path,
        scope,
    )
}

/// How a container's struct elements were written, as recorded by the container's own tag.
///
/// UE 5.7/5.8 `FArrayProperty`, `FSetProperty` and `FMapProperty::UseBinaryOrNativeSerialization`
/// delegate to the inner, element, key and value properties, and `FPropertyTag` saves the result
/// as `HasBinaryOrNativeSerialize` from `PROPERTY_TAG_COMPLETE_TYPE_NAME` (1012). Scalars never
/// set it, so a clear flag proves every struct element is a tagged stream. A set flag does not
/// prove the opposite: a native `Serialize` may return `false` and fall back to tagged data.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum ContainerSerializer {
    /// Complete-type-name tag without the flag.
    Tagged,
    /// The flag is set: some element type (for maps, the key or the value) is binary or native.
    BinaryOrNative,
    /// Legacy tags record no serializer evidence.
    Unknown,
}

impl ContainerSerializer {
    fn from_tag(package: &Package, flags: PropertyTagFlags) -> Self {
        if package.summary.versions.uses_legacy_property_tags() {
            Self::Unknown
        } else if flags.is_binary_or_native() {
            Self::BinaryOrNative
        } else {
            Self::Tagged
        }
    }
}

/// A successful new element must not make a later malformed value/count discard
/// an export that previously retained the entire binary container as an opaque gap.
fn preserve_opaque_container(error: PropertyError, decoded_new_layout: bool) -> PropertyError {
    if decoded_new_layout && error.raw_reason().is_none() {
        let detail = error.to_string();
        error.with_raw_reason(RawReason::DecoderRejected(detail.into()))
    } else {
        error
    }
}

fn speculative_container_struct(
    package: &Package,
    ty: &PropertyTypeName,
    serializer: ContainerSerializer,
) -> bool {
    if serializer != ContainerSerializer::BinaryOrNative
        || package.resolve_name_cow(ty.name).as_deref() != Some("StructProperty")
    {
        return false;
    }
    let Some(identity) = ty.parameters.first() else {
        return false;
    };
    let Some(name) = package.resolve_name_cow(identity.name) else {
        return false;
    };
    if name != "AnimNotifyEvent" && is_tagged_fallback_native_struct(package, ty) {
        return true;
    }
    if native_values::materials::applies(ty, package) {
        return true;
    }
    if native_values::niagara_gpu::applies(ty, package) {
        return true;
    }
    if locators::applies(ty, package) {
        return true;
    }
    if package.summary.versions.ue5 != 0
        && is_niagara_variable(&name)
        && has_niagara_identity(package, ty)
        && native_values::niagara::applies(package)
    {
        return true;
    }
    let module = identity
        .parameters
        .first()
        .and_then(|module| package.resolve_name_cow(module.name));
    match (module.as_deref(), name.as_ref()) {
        (Some("/Script/CoreUObject"), "Vector3f" | "Vector4f" | "IntVector2" | "Box2f") => true,
        (Some("/Script/Engine"), "KeyHandleMap" | "SkeletalMeshSamplingLODBuiltData") => {
            matches!(package.summary.versions.ue5, 1000..=1018)
        }
        (Some("/Script/Engine"), "Spline") => matches!(package.summary.versions.ue5, 1017..=1018),
        (
            Some("/Script/Engine" | "/Script/CoreUObject"),
            "PerPlatformFloat" | "PerPlatformInt" | "PerPlatformBool",
        )
        | (Some("/Script/CoreUObject"), "PerPlatformFrameRate") => {
            matches!(package.summary.versions.ue5, 1000..=1018)
        }
        _ => false,
    }
}

fn is_niagara_variable(name: &str) -> bool {
    matches!(
        name,
        "NiagaraVariable" | "NiagaraVariableBase" | "NiagaraVariableWithOffset"
    )
}

fn has_niagara_identity(package: &Package, ty: &PropertyTypeName) -> bool {
    ty.parameters
        .first()
        .and_then(|identity| identity.parameters.first())
        .and_then(|module| package.resolve_name_cow(module.name))
        .is_some_and(|module| module == "/Script/Niagara")
}

/// Structs whose native flag still saves tagged fields, either by returning `false` from
/// `Serialize` or by calling `SerializeTaggedProperties` explicitly. Each entry is
/// checked against the UE 5.7 and 5.8 source; the bytes alone cannot show the fallback.
///
/// - `FAnimNotifyEvent::Serialize` (AnimTypes.cpp) only records a custom version.
const TAGGED_FALLBACK_NATIVE_STRUCTS: &[(&str, &str)] = &[
    ("/Script/Engine", "AnimNotifyEvent"),
    // UE 5.6–5.8 Scene.cpp / HLODSetup.cpp / SlateFontInfo.cpp:
    // these serializers only register versions and return false.
    ("/Script/Engine", "PostProcessSettings"),
    ("/Script/Engine", "HierarchicalSimplification"),
    ("/Script/SlateCore", "FontOutlineSettings"),
    // UE 5.6–5.8 NiagaraVariant.h has reflected fields and no native serializer.
    // A map's binary flag may come from its NiagaraVariableBase key alone.
    ("/Script/Niagara", "NiagaraVariant"),
    // UE4.27 NiagaraModule.cpp returns false. UE5.7/5.8 explicitly save tagged
    // fields and return true; LWC conversion and index caching happen after load.
    ("/Script/Niagara", "NiagaraTypeDefinition"),
    // UE4.27/5.7/5.8 NiagaraCommon.cpp calls SerializeTaggedProperties explicitly.
    ("/Script/Niagara", "VMExternalFunctionBindingInfo"),
    // UE4.27/5.7/5.8 LandscapeComponent.h: reflected fields, no native serializer.
    // A LayersData map's binary flag comes from its FGuid key.
    ("/Script/Landscape", "LandscapeLayerComponentData"),
    // UE4.27/5.7/5.8 ConstraintInstance.cpp: records Framework/AnimPhys
    // versions and returns false. PostSerialize changes loaded state only.
    ("/Script/Engine", "ConstraintInstance"),
];

fn is_tagged_fallback_native_struct(package: &Package, type_tree: &PropertyTypeName) -> bool {
    let Some(identity) = type_tree.parameters.first() else {
        return false;
    };
    let name = package.resolve_name_cow(identity.name);
    let module = identity
        .parameters
        .first()
        .and_then(|module| package.resolve_name_cow(module.name));
    match (module, name) {
        (Some(module), Some(name)) => TAGGED_FALLBACK_NATIVE_STRUCTS
            .iter()
            .any(|(known_module, known_name)| module == *known_module && name == *known_name),
        _ => false,
    }
}

/// Whether a complete struct identity names a struct saved in a content package. Only
/// `UserDefinedStruct`s live outside `/Script/` modules, and they always serialize tagged.
#[cfg(test)]
fn is_user_defined_struct_identity(package: &Package, type_tree: &PropertyTypeName) -> bool {
    type_tree
        .parameters
        .first()
        .and_then(|identity| identity.parameters.first())
        .and_then(|module| package.resolve_name_cow(module.name))
        .is_some_and(|module| module.starts_with('/') && !module.starts_with("/Script/"))
}

/// Decodes `/Script/CoreUObject` structs that have no per-element tag inside containers.
///
/// FIntPoint, FColor and FLinearColor are `immutable` in UE 5.7/5.8 NoExportTypes.h, so
/// UScriptStruct::SerializeItem writes them with SerializeBin: X/Y as `int32`, B/G/R/A bytes,
/// and R/G/B/A `float`. A top-level tag says so with its binary flag; container elements do not.
fn decode_container_binary_struct(
    name: &str,
    payload: &mut Reader<'_>,
    path: &dyn std::fmt::Display,
) -> Result<Option<PropertyValue>, PropertyError> {
    let size = match name {
        "IntPoint" => 8,
        "Color" => 4,
        "LinearColor" => 16,
        _ => return Ok(None),
    };
    let mut element = payload.take_bounded(size, path)?;
    Ok(Some(match name {
        "IntPoint" => PropertyValue::IntPoint(decode_int_point_value(&mut element, path)?),
        "Color" => PropertyValue::Color(decode_color_value(&mut element, path)?),
        _ => PropertyValue::LinearColor(decode_linear_color_value(&mut element, path)?),
    }))
}

/// Returns the struct name of a container element whose layout the reader has no recipe for.
///
/// Math and core binary structs, source-generated layouts and handwritten native structs are
/// known; anything else is attempted as a tagged stream.
#[cfg(test)]
fn unknown_layout_struct_name<'a>(
    package: &'a Package,
    type_tree: &PropertyTypeName,
) -> Option<Cow<'a, str>> {
    let name = resolve_struct_type_name(package, type_tree)?;
    if resolve_struct_type_path(package, type_tree).is_some()
        || native_values::is_known_struct(&name, package)
    {
        return None;
    }
    Some(name)
}

fn unsupported_container_type(
    payload: &Reader<'_>,
    path: &dyn std::fmt::Display,
    role: &str,
    type_name: &str,
) -> PropertyError {
    PropertyError::new(
        crate::property::PropertyErrorKind::MalformedData,
        Some(payload.tell()),
        path,
        format!("unsupported {role} type {type_name}"),
    )
}

fn minimum_serialized_size(type_name: &str, type_tree: &PropertyTypeName) -> usize {
    fixed_serialized_size(type_name, type_tree).unwrap_or(1)
}

fn fixed_serialized_size(type_name: &str, type_tree: &PropertyTypeName) -> Option<usize> {
    match type_name {
        "Int8Property" | "UInt8Property" => Some(1),
        "ByteProperty" => Some(if type_tree.parameters.is_empty() {
            1
        } else {
            8
        }),
        "Int16Property" | "UInt16Property" => Some(2),
        "IntProperty" | "Int32Property" | "UInt32Property" | "FloatProperty" | "ObjectProperty"
        | "ClassProperty" | "WeakObjectProperty" | "InterfaceProperty" => Some(4),
        "Int64Property" | "UInt64Property" | "DoubleProperty" | "NameProperty" | "EnumProperty" => {
            Some(8)
        }
        "LazyObjectProperty" => Some(16),
        _ => None,
    }
}

fn resolve_inner_type<'a>(
    package: &'a Package,
    type_tree: &'a PropertyTypeName,
    path: &dyn std::fmt::Display,
    property_kind: &str,
) -> Result<(&'a PropertyTypeName, Cow<'a, str>), PropertyError> {
    let Some(inner_type) = type_tree.parameters.first() else {
        return Err(PropertyError::new(
            crate::property::PropertyErrorKind::MalformedData,
            Some(0),
            path,
            format!("{property_kind} is missing its inner type parameter"),
        ));
    };
    let Some(inner_name) = package.resolve_name_cow(inner_type.name) else {
        return Err(PropertyError::new(
            crate::property::PropertyErrorKind::MalformedData,
            Some(0),
            path,
            format!("{property_kind} has an unresolved inner type name"),
        ));
    };
    Ok((inner_type, inner_name))
}

fn resolve_map_key_type<'a>(
    package: &'a Package,
    type_tree: &'a PropertyTypeName,
    path: &dyn std::fmt::Display,
) -> Result<(&'a PropertyTypeName, Cow<'a, str>), PropertyError> {
    let Some(key_type) = type_tree.parameters.first() else {
        return Err(PropertyError::new(
            crate::property::PropertyErrorKind::MalformedData,
            Some(0),
            path,
            "MapProperty is missing its key type parameter",
        ));
    };
    let Some(key_name) = package.resolve_name_cow(key_type.name) else {
        return Err(PropertyError::new(
            crate::property::PropertyErrorKind::MalformedData,
            Some(0),
            path,
            "MapProperty has an unresolved key type name",
        ));
    };
    Ok((key_type, key_name))
}

fn resolve_map_value_type<'a>(
    package: &'a Package,
    type_tree: &'a PropertyTypeName,
    path: &dyn std::fmt::Display,
) -> Result<(&'a PropertyTypeName, Cow<'a, str>), PropertyError> {
    let Some(value_type) = type_tree.parameters.get(1) else {
        return Err(PropertyError::new(
            crate::property::PropertyErrorKind::MalformedData,
            Some(0),
            path,
            "MapProperty is missing its value type parameter",
        ));
    };
    let Some(value_name) = package.resolve_name_cow(value_type.name) else {
        return Err(PropertyError::new(
            crate::property::PropertyErrorKind::MalformedData,
            Some(0),
            path,
            "MapProperty has an unresolved value type name",
        ));
    };
    Ok((value_type, value_name))
}

/// Decodes a struct value. `element` is `Some` for an array, set or map element, and replays the
/// container's earlier tagged element layouts before the ordinary tagged reader.
#[allow(clippy::too_many_arguments)]
fn decode_struct_value<'a>(
    source: &'a [u8],
    type_spec: TypeSpec<'_>,
    facts: &StructFacts<'_>,
    payload: &mut Reader<'_>,
    package: &'a Package,
    path: &dyn std::fmt::Display,
    scope: DecodeScope<'_, 'a>,
    element: Option<&mut ElementReplays<'a>>,
) -> Result<PropertyValue, PropertyError> {
    if scope.depth >= MAX_PROPERTY_DECODE_DEPTH {
        return Err(PropertyError::new(
            crate::property::PropertyErrorKind::MalformedData,
            Some(payload.tell()),
            path,
            format!("property value nesting exceeds depth limit {MAX_PROPERTY_DECODE_DEPTH}"),
        ));
    }
    let type_tree = type_spec.tree;
    let struct_name = &facts.struct_name;
    if !type_spec.is_user_defined_struct() {
        if let Some(value) = native_values::math_struct(
            facts.math_name.as_deref().unwrap_or(""),
            payload,
            package,
            path,
        )? {
            return Ok(value);
        }
        if let Some(type_path) = facts.type_path
            && let Some(value) =
                native_values::generated_value(source, type_path, payload, package, path, scope)?
        {
            return Ok(value);
        }
        if let Some(name) = struct_name
            && !(package.summary.versions.ue5 != 0
                && matches!(
                    name.as_ref(),
                    "NiagaraVariable" | "NiagaraVariableBase" | "NiagaraVariableWithOffset"
                ))
            && let Some(value) =
                native_values::known_struct(source, name, payload, package, path, scope)?
        {
            return Ok(value);
        }
    }
    let failed_reads = FailedReads::default();
    let nested = scope.nested().remembering(package, &failed_reads);
    let is_element = element.is_some();
    let (mut stream, decoded) = match element {
        Some(replays) if replays.learning || !replays.replays.is_empty() => {
            replays.read(source, payload, package, nested, path)?
        }
        _ => read_struct_with_session_replay(source, type_tree, payload, package, nested, path)?,
    };
    if !decoded {
        decode_property_stream_values_at_depth(source, &mut stream, package, nested)?;
    }
    if package.summary.versions.uses_legacy_property_tags() && !type_spec.is_user_defined_struct() {
        legacy_structs::declared_containers(source, &mut stream, type_tree, package, nested);
    }
    if !type_spec.is_user_defined_struct() && struct_name.as_deref() == Some("DataTableRowHandle") {
        return decode_data_table_row_handle(&stream, package, path);
    }
    // With omission allowed, an element whose saved properties were all declined keeps only
    // its slot, so container indices are unchanged and nothing is boxed for it.
    if is_element
        && scope.omit_unrequested
        && stream.records.is_empty()
        && stream.class_extensions.is_none()
    {
        return Ok(PropertyValue::Raw {
            reason: RawReason::NotRequested,
        });
    }
    Ok(PropertyValue::Struct(Box::new(stream)))
}

// Test hooks: disable element replay on this thread to decode a reference, and count hits.
#[cfg(test)]
thread_local! {
    static ELEMENT_REPLAY_DISABLED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    static ELEMENT_REPLAY_HITS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

fn read_struct_with_session_replay<'a>(
    source: &'a [u8],
    type_tree: &PropertyTypeName,
    payload: &mut Reader<'_>,
    package: &'a Package,
    scope: DecodeScope<'_, 'a>,
    path: &dyn fmt::Display,
) -> Result<(PropertyStream, bool), PropertyError> {
    match type_tree.parameters.first() {
        Some(identity) => {
            let key = StreamKey::Struct(identity.name);
            read_stream_with_session_replay(source, key, payload, package, scope, path)
        }
        None => Ok((
            read_tagged_stream_for_scope(payload, package, scope, path, None)?,
            false,
        )),
    }
}

/// Reads one nested tagged stream, replaying the session's saved layouts for `key`. The flag
/// tells whether its values are decoded as well.
fn read_stream_with_session_replay<'a>(
    source: &'a [u8],
    key: StreamKey,
    payload: &mut Reader<'_>,
    package: &'a Package,
    scope: DecodeScope<'_, 'a>,
    path: &dyn fmt::Display,
) -> Result<(PropertyStream, bool), PropertyError> {
    #[cfg(test)]
    if ELEMENT_REPLAY_DISABLED.with(std::cell::Cell::get) {
        return Ok((
            read_tagged_stream_for_scope(payload, package, scope, path, None)?,
            false,
        ));
    }
    if let Some(cache) = scope.struct_replays
        && !package.summary.versions.uses_legacy_property_tags()
    {
        // Neither borrow is held across the read, which may re-enter this function.
        let taken = cache.borrow_mut().take(key);
        if let Some(mut replays) = taken {
            let result = replays.read(source, payload, package, scope, path);
            cache.borrow_mut().restore(key, replays);
            return result;
        }
    }
    Ok((
        read_tagged_stream_for_scope(payload, package, scope, path, None)?,
        false,
    ))
}

/// Replays of one container's tagged struct elements, which usually repeat a few saved layouts.
/// Bounded as DataTable rows are: four layouts, and learning stops after eight straight misses.
/// Every match is checked against the element's own bytes; a miss reads it ordinarily.
#[derive(Default)]
pub(crate) struct ElementReplays<'a> {
    replays: Vec<TaggedStreamReplay<'a>>,
    misses: u8,
    learning: bool,
    exhausted: bool,
    /// Tags the last learning read stepped over, reused across elements.
    skipped: Vec<crate::property::SkippedTag>,
}

impl<'a> ElementReplays<'a> {
    /// Whether elements of this type may reach a replayable tagged stream: modern tagged
    /// structs below the depth limit. Native and binary layouts never reach the tagged reader.
    fn eligible(package: &Package, type_spec: TypeSpec<'_>, scope: DecodeScope<'_, '_>) -> bool {
        type_spec.name == "StructProperty"
            && !package.summary.versions.uses_legacy_property_tags()
            && scope.depth < MAX_PROPERTY_DECODE_DEPTH
    }

    /// Learns layouts only for the next `count` elements when there are at least two of them;
    /// one element has nothing to repeat.
    fn learn_for(&mut self, eligible: bool, count: usize) {
        #[cfg(test)]
        let eligible = eligible && !ELEMENT_REPLAY_DISABLED.with(std::cell::Cell::get);
        self.learning = eligible && count >= 2 && !self.exhausted;
    }

    fn read(
        &mut self,
        source: &'a [u8],
        payload: &mut Reader<'_>,
        package: &'a Package,
        scope: DecodeScope<'_, 'a>,
        path: &dyn fmt::Display,
    ) -> Result<(PropertyStream, bool), PropertyError> {
        if !self.replays.is_empty() {
            let decode = |record: &mut PropertyRecord, plan| {
                decode_replayed_property_record(source, record, package, scope, plan)
            };
            if let Some((slot, stream)) = crate::property::read_with_any(
                &mut self.replays,
                payload,
                path,
                scope.omits_unrequested(),
                decode,
            ) {
                self.replays[..=slot].rotate_right(1);
                self.misses = 0;
                #[cfg(test)]
                ELEMENT_REPLAY_HITS.with(|hits| hits.set(hits.get() + 1));
                return Ok((stream?, true));
            }
        }
        let start = payload.tell();
        self.skipped.clear();
        let stream = read_tagged_stream_for_scope(
            payload,
            package,
            scope,
            path,
            self.learning.then_some(&mut self.skipped),
        )?;
        if self.learning {
            self.misses += 1;
            if self.misses >= 8 {
                self.learning = false;
                self.exhausted = true;
                self.replays.clear();
            } else if let Some(replay) = TaggedStreamReplay::with_skipped(
                source,
                start,
                &package.summary.versions,
                &stream,
                &self.skipped,
            ) {
                if self.replays.len() == 4 {
                    self.replays.pop();
                }
                self.replays
                    .insert(0, replay.with_decode_plans(package, scope.filter));
            }
        }
        Ok((stream, false))
    }
}

fn decode_data_table_row_handle(
    stream: &PropertyStream,
    package: &Package,
    path: &dyn std::fmt::Display,
) -> Result<PropertyValue, PropertyError> {
    let mut table = None;
    let mut row_name = None;
    for record in &stream.records {
        match package.resolve_name(record.name).as_deref() {
            Some("DataTable") => match record.value {
                PropertyValue::ObjectRef(value) => table = Some(value),
                _ => {
                    return Err(PropertyError::new(
                        crate::property::PropertyErrorKind::MalformedData,
                        Some(record.payload.offset()),
                        path,
                        "FDataTableRowHandle.DataTable is not an object reference",
                    ));
                }
            },
            Some("RowName") => match record.value {
                PropertyValue::Name(value) => row_name = Some(value),
                _ => {
                    return Err(PropertyError::new(
                        crate::property::PropertyErrorKind::MalformedData,
                        Some(record.payload.offset()),
                        path,
                        "FDataTableRowHandle.RowName is not a name",
                    ));
                }
            },
            _ => {}
        }
    }
    // UE 4.27 / 5.7 DataTable.h FDataTableRowHandle() initializes null/NAME_None;
    // PropertyStruct.cpp FStructProperty::SerializeItem also passes archetype defaults
    // into UScriptStruct::SerializeItem/SerializeTaggedProperties (Class.cpp). Either
    // field can be elided. Retain saved fields without inventing inherited values.
    let (Some(table), Some(row_name)) = (table, row_name) else {
        return Ok(PropertyValue::Struct(Box::new(stream.clone())));
    };
    Ok(PropertyValue::DataTableRowHandle(DataTableRowHandleValue {
        table,
        row_name,
    }))
}

fn decode_text_value(
    payload: &mut Reader<'_>,
    package: &Package,
    path: &dyn std::fmt::Display,
) -> Result<Option<TextValue>, PropertyError> {
    let _flags = payload.read_i32(&format_args!("{path}.Flags"))?;
    let history_type = payload.read_i8(&format_args!("{path}.HistoryType"))?;

    if history_type == -1 {
        // UE 4.27/5.3 Text.cpp, Dev-Editor CultureInvariantTextSerializationKeyStability (32).
        let has_culture_invariant = package.summary.has_culture_invariant_text()
            && read_archive_bool(payload, &format_args!("{path}.CultureInvariant"))?;
        let source = if has_culture_invariant {
            payload.read_fstring(&format_args!("{path}.CultureInvariantString"))?
        } else {
            String::new()
        };
        return Ok(Some(TextValue {
            source,
            history: TextHistory::None,
        }));
    }

    if history_type == 0 {
        let namespace = payload.read_fstring(&format_args!("{path}.Namespace"))?;
        let key = payload.read_fstring(&format_args!("{path}.Key"))?;
        let source = payload.read_fstring(&format_args!("{path}.SourceString"))?;
        let dev_notes = if package.summary.has_text_dev_notes() {
            payload.read_fstring(&format_args!("{path}.DevNotes"))?
        } else {
            String::new()
        };
        return Ok(Some(TextValue {
            source,
            history: TextHistory::Base {
                namespace,
                key,
                dev_notes,
            },
        }));
    }

    // `ETextHistoryType::StringTableEntry` is index 11 in UE 5.7. Its
    // serializer writes an FName table ID followed by an FString-backed
    // FTextKey. The source/display string belongs to the referenced table and
    // is intentionally not present in this property payload.
    if history_type == 11 {
        let table_id_ref = payload.read_name_ref(&format_args!("{path}.TableId"))?;
        let table_id = package.resolve_name(table_id_ref).ok_or_else(|| {
            PropertyError::new(
                crate::property::PropertyErrorKind::MalformedData,
                Some(payload.tell().saturating_sub(8)),
                path,
                "string-table text has an unresolved table ID",
            )
        })?;
        let key = payload.read_fstring(&format_args!("{path}.Key"))?;
        return Ok(Some(TextValue {
            source: String::new(),
            history: TextHistory::StringTableEntry { table_id, key },
        }));
    }

    Err(PropertyError::new(
        crate::property::PropertyErrorKind::UnsupportedCapability,
        Some(payload.tell() - 1),
        path,
        format!("unsupported text history {history_type}"),
    )
    .with_raw_reason(RawReason::UnsupportedTextHistory(history_type)))
}

fn decode_guid_value(
    payload: &mut Reader<'_>,
    path: &dyn std::fmt::Display,
) -> Result<crate::archive::Guid, PropertyError> {
    if payload.remaining() != 16 {
        return Err(PropertyError::new(
            crate::property::PropertyErrorKind::MalformedData,
            Some(payload.tell()),
            path,
            format!("unsupported FGuid payload size {}", payload.remaining()),
        ));
    }
    payload.read_guid(path).map_err(PropertyError::from)
}

fn decode_frame_range_value(
    payload: &mut Reader<'_>,
    path: &dyn std::fmt::Display,
) -> Result<FrameRangeValue, PropertyError> {
    if payload.remaining() != 10 {
        return Err(PropertyError::new(
            crate::property::PropertyErrorKind::MalformedData,
            Some(payload.tell()),
            path,
            format!(
                "unsupported FMovieSceneFrameRange payload size {}",
                payload.remaining()
            ),
        ));
    }

    Ok(FrameRangeValue {
        lower: decode_frame_range_bound(payload, &format_args!("{path}.LowerBound"))?,
        upper: decode_frame_range_bound(payload, &format_args!("{path}.UpperBound"))?,
    })
}

fn decode_frame_range_bound(
    payload: &mut Reader<'_>,
    path: &dyn std::fmt::Display,
) -> Result<FrameRangeBound, PropertyError> {
    let offset = payload.tell();
    let kind = match payload.read_u8(&format_args!("{path}.Type"))? {
        0 => RangeBoundKind::Exclusive,
        1 => RangeBoundKind::Inclusive,
        2 => RangeBoundKind::Open,
        value => {
            return Err(PropertyError::new(
                crate::property::PropertyErrorKind::MalformedData,
                Some(offset),
                path,
                format!("invalid range-bound type {value}"),
            ));
        }
    };
    let value = payload.read_i32(&format_args!("{path}.Value"))?;
    Ok(FrameRangeBound { kind, value })
}

/// `FColor` serializes its channels in `B, G, R, A` byte order.
fn decode_color_value(
    payload: &mut Reader<'_>,
    path: &dyn std::fmt::Display,
) -> Result<ColorValue, PropertyError> {
    if payload.remaining() != 4 {
        return Err(PropertyError::new(
            crate::property::PropertyErrorKind::MalformedData,
            Some(payload.tell()),
            path,
            format!("unsupported FColor payload size {}", payload.remaining()),
        ));
    }
    let b = payload.read_u8(&format_args!("{path}.B"))?;
    let g = payload.read_u8(&format_args!("{path}.G"))?;
    let r = payload.read_u8(&format_args!("{path}.R"))?;
    let a = payload.read_u8(&format_args!("{path}.A"))?;
    Ok(ColorValue { r, g, b, a })
}

/// `FLinearColor` serializes four `f32` channels in `R, G, B, A` order.
fn decode_linear_color_value(
    payload: &mut Reader<'_>,
    path: &dyn std::fmt::Display,
) -> Result<LinearColorValue, PropertyError> {
    if payload.remaining() != 16 {
        return Err(PropertyError::new(
            crate::property::PropertyErrorKind::MalformedData,
            Some(payload.tell()),
            path,
            format!(
                "unsupported FLinearColor payload size {}",
                payload.remaining()
            ),
        ));
    }
    Ok(LinearColorValue {
        r: payload.read_f32(&format_args!("{path}.R"))?,
        g: payload.read_f32(&format_args!("{path}.G"))?,
        b: payload.read_f32(&format_args!("{path}.B"))?,
        a: payload.read_f32(&format_args!("{path}.A"))?,
    })
}

fn resolve_struct_type_path(
    package: &Package,
    type_tree: &PropertyTypeName,
) -> Option<&'static str> {
    let identity = type_tree.parameters.first()?;
    let name = package.resolve_name_cow(identity.name)?;
    let module = package.resolve_name_cow(identity.parameters.first()?.name)?;
    native_values::property_type_path(&module, &name)
}

fn resolve_math_struct_name<'a>(
    package: &'a Package,
    type_tree: &PropertyTypeName,
) -> Option<std::borrow::Cow<'a, str>> {
    let identity = type_tree.parameters.first()?;
    if let Some(module) = identity.parameters.first()
        && package.resolve_name_cow(module.name).as_deref() != Some("/Script/CoreUObject")
    {
        return None;
    }
    package.resolve_name_cow(identity.name)
}

fn resolve_struct_type_name<'a>(
    package: &'a Package,
    type_tree: &PropertyTypeName,
) -> Option<std::borrow::Cow<'a, str>> {
    package.resolve_name_cow(type_tree.parameters.first()?.name)
}

fn read_archive_bool(
    reader: &mut Reader<'_>,
    path: &dyn std::fmt::Display,
) -> Result<bool, PropertyError> {
    let offset = reader.tell();
    match reader.read_u32(path)? {
        0 => Ok(false),
        1 => Ok(true),
        value => Err(PropertyError::new(
            crate::property::PropertyErrorKind::MalformedData,
            Some(offset),
            path,
            format!("serialized bool must be 0 or 1, got {value}"),
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::archive::{Guid, Reader, Span};
    use crate::package::test_package;
    use crate::property::{
        ColorValue, LinearColorValue, PropertyError, PropertyErrorKind, PropertyRecord,
        PropertyStream, PropertyTagFlags, PropertyTypeName, PropertyValue, RawReason, RotatorValue,
        TextHistory, TextValue, VectorValue, read_tagged_property_stream,
    };
    use crate::test_support::{
        TypeParam, push_f32, push_f64, push_fstring, push_i32, ue5_versions, write_property_tag,
        write_property_terminator,
    };

    #[test]
    fn bool_scalar_shortcut_keeps_flag_precedence_and_trailing_bytes() {
        use crate::test_support::name_ref;
        let package = test_package(vec!["BoolProperty".to_owned(), "Value".to_owned()]);
        for flags in 0..64 {
            for len in [0, 1] {
                let mut record = PropertyRecord {
                    name: name_ref(1, 0),
                    type_name: PropertyTypeName {
                        name: name_ref(0, 0),
                        parameters: vec![].into(),
                    },
                    array_index: 0,
                    flags: PropertyTagFlags(flags),
                    property_guid: None,
                    struct_guid: None,
                    extensions: None,
                    payload: Span::new(0, len).unwrap(),
                    value: PropertyValue::Raw {
                        reason: RawReason::UnsupportedType,
                    },
                };
                decode_property_record(&[0xab], &mut record, &package, DecodeScope::root(None))
                    .unwrap();
                let expected = if flags & 0x20 != 0 {
                    PropertyValue::Raw {
                        reason: RawReason::DecoderRejected(
                            "property serialization was skipped".into(),
                        ),
                    }
                } else if flags & 0x08 != 0 {
                    PropertyValue::Raw {
                        reason: RawReason::UnsupportedType,
                    }
                } else if len != 0 {
                    PropertyValue::Raw {
                        reason: RawReason::DecoderRejected(
                            "1 trailing bytes left in decoded BoolProperty payload".into(),
                        ),
                    }
                } else {
                    PropertyValue::Bool(flags & 0x10 != 0)
                };
                assert_eq!(record.value, expected, "flags={flags:#x}, payload={len}");
            }
        }
    }

    #[test]
    fn filtered_stream_keeps_records_and_spans_and_protects_decoder_reads() {
        struct RejectAll;
        impl crate::asset::PropertyDecodeFilter for RejectAll {
            fn decode(&self, _package: &Package, _record: &PropertyRecord) -> bool {
                false
            }
        }
        let mut names = vec![
            "None".to_owned(),
            "IntProperty".to_owned(),
            "Unrequested".to_owned(),
        ];
        names.extend(
            crate::asset::DECODER_READ_PROPERTIES
                .iter()
                .map(|name| (*name).to_owned()),
        );
        let package = test_package(names);
        let mut bytes = Vec::new();
        for index in 2..package.names.len() {
            write_property_tag(
                &mut bytes,
                index as i32,
                &TypeParam {
                    type_index: 1,
                    parameters: vec![],
                },
                0,
                &42_i32.to_le_bytes(),
            );
        }
        write_property_terminator(&mut bytes, 0);
        let original = read_tagged_property_stream(
            &mut Reader::new(&bytes),
            &package.summary.versions,
            &package.names,
            "Filter",
        )
        .unwrap();
        let mut expected = original.clone();
        decode_property_stream_values(&bytes, &mut expected, &package).unwrap();
        let mut unfiltered = original.clone();
        decode_property_stream_values_at_depth(
            &bytes,
            &mut unfiltered,
            &package,
            DecodeScope::root(None),
        )
        .unwrap();
        assert_eq!(unfiltered, expected);
        let mut filtered = original.clone();
        decode_property_stream_values_at_depth(
            &bytes,
            &mut filtered,
            &package,
            DecodeScope::root(Some(&RejectAll)),
        )
        .unwrap();
        expected.records[0].value = PropertyValue::Raw {
            reason: RawReason::NotRequested,
        };
        assert_eq!(filtered, expected);
        assert_eq!(filtered.records.len(), original.records.len());
        for (actual, original) in filtered.records.iter().zip(&original.records) {
            assert_eq!(actual.payload, original.payload);
        }
        assert_eq!(
            RawReason::NotRequested.detail(),
            "not requested by the decode filter"
        );
    }

    #[test]
    fn filtered_stream_filters_nested_properties_in_decoder_owned_structs() {
        struct RejectAll;
        impl crate::asset::PropertyDecodeFilter for RejectAll {
            fn decode(&self, _package: &Package, _record: &PropertyRecord) -> bool {
                false
            }
        }
        let package = test_package(
            [
                "None",
                "Nodes",
                "StructProperty",
                "IntProperty",
                "Nested",
                "FixtureStruct",
            ]
            .into_iter()
            .map(str::to_owned)
            .collect(),
        );
        let mut nested = Vec::new();
        write_property_tag(
            &mut nested,
            4,
            &TypeParam {
                type_index: 3,
                parameters: vec![],
            },
            0,
            &42_i32.to_le_bytes(),
        );
        write_property_terminator(&mut nested, 0);
        let mut bytes = Vec::new();
        write_property_tag(
            &mut bytes,
            1,
            &TypeParam {
                type_index: 2,
                parameters: vec![TypeParam {
                    type_index: 5,
                    parameters: vec![],
                }],
            },
            0,
            &nested,
        );
        write_property_terminator(&mut bytes, 0);
        let mut stream = read_tagged_property_stream(
            &mut Reader::new(&bytes),
            &package.summary.versions,
            &package.names,
            "Filter",
        )
        .unwrap();
        decode_property_stream_values_at_depth(
            &bytes,
            &mut stream,
            &package,
            DecodeScope::root(Some(&RejectAll)),
        )
        .unwrap();
        let PropertyValue::Struct(nested) = &stream.records[0].value else {
            panic!("decoded nested struct")
        };
        assert_eq!(
            nested.records[0].value,
            PropertyValue::Raw {
                reason: RawReason::NotRequested,
            }
        );
    }

    #[test]
    fn top_level_filter_keeps_accepted_structs_whole() {
        struct TopLevel {
            nested: bool,
        }
        impl crate::asset::PropertyDecodeFilter for TopLevel {
            fn decode(&self, package: &Package, record: &PropertyRecord) -> bool {
                package.resolve_name_str(record.name) == Some("Body")
            }
            fn omit_unrequested_records(&self) -> bool {
                true
            }
            fn applies_to_nested_streams(&self) -> bool {
                self.nested
            }
        }
        let package = test_package(
            [
                "None",
                "Body",
                "StructProperty",
                "FixtureStruct",
                "Count",
                "IntProperty",
                "Other",
            ]
            .into_iter()
            .map(str::to_owned)
            .collect(),
        );
        let mut nested = Vec::new();
        write_property_tag(
            &mut nested,
            4,
            &TypeParam {
                type_index: 5,
                parameters: vec![],
            },
            0,
            &42_i32.to_le_bytes(),
        );
        write_property_terminator(&mut nested, 0);
        let mut bytes = Vec::new();
        write_property_tag(
            &mut bytes,
            1,
            &TypeParam {
                type_index: 2,
                parameters: vec![TypeParam {
                    type_index: 3,
                    parameters: vec![],
                }],
            },
            0,
            &nested,
        );
        write_property_tag(
            &mut bytes,
            6,
            &TypeParam {
                type_index: 5,
                parameters: vec![],
            },
            0,
            &7_i32.to_le_bytes(),
        );
        write_property_terminator(&mut bytes, 0);
        let decode = |filter: &TopLevel| {
            let mut stream = read_tagged_property_stream(
                &mut Reader::new(&bytes),
                &package.summary.versions,
                &package.names,
                "Filter",
            )
            .unwrap();
            decode_property_stream_values_at_depth(
                &bytes,
                &mut stream,
                &package,
                DecodeScope::root(Some(filter)),
            )
            .unwrap();
            stream
        };
        let top_level = decode(&TopLevel { nested: false });
        assert_eq!(
            top_level.records.len(),
            1,
            "the unrequested Other is omitted"
        );
        let PropertyValue::Struct(body) = &top_level.records[0].value else {
            panic!("Body decodes as a struct")
        };
        assert_eq!(body.records.len(), 1);
        assert_eq!(body.records[0].value, PropertyValue::Int(42));
        let everywhere = decode(&TopLevel { nested: true });
        let PropertyValue::Struct(body) = &everywhere.records[0].value else {
            panic!("Body decodes as a struct")
        };
        assert!(
            body.records.is_empty(),
            "a filter applied at every stream drops the member it did not name"
        );
    }

    #[test]
    fn filtered_nested_stream_preserves_text_tags_and_payload_spans() {
        struct TextAndStructs;
        impl PropertyDecodeFilter for TextAndStructs {
            fn decode(&self, package: &Package, record: &PropertyRecord) -> bool {
                matches!(
                    package.resolve_name_str(record.type_name.name),
                    Some("TextProperty" | "StructProperty")
                )
            }
        }
        let package = test_package(
            [
                "None",
                "Root",
                "StructProperty",
                "FixtureStruct",
                "Count",
                "IntProperty",
                "Samples",
                "ArrayProperty",
                "FloatProperty",
                "Label",
                "TextProperty",
            ]
            .into_iter()
            .map(str::to_owned)
            .collect(),
        );
        let mut nested = Vec::new();
        write_property_tag(
            &mut nested,
            4,
            &TypeParam {
                type_index: 5,
                parameters: vec![],
            },
            0,
            &42_i32.to_le_bytes(),
        );
        let mut floats = Vec::new();
        push_i32(&mut floats, 2);
        push_f32(&mut floats, 1.25);
        push_f32(&mut floats, -2.5);
        write_property_tag(
            &mut nested,
            6,
            &TypeParam {
                type_index: 7,
                parameters: vec![TypeParam {
                    type_index: 8,
                    parameters: vec![],
                }],
            },
            0,
            &floats,
        );
        let mut text = Vec::new();
        push_i32(&mut text, 0);
        text.push(0); // Base history
        push_fstring(&mut text, "Fixture");
        push_fstring(&mut text, "Label");
        push_fstring(&mut text, "Nested text");
        write_property_tag(
            &mut nested,
            9,
            &TypeParam {
                type_index: 10,
                parameters: vec![],
            },
            0,
            &text,
        );
        write_property_terminator(&mut nested, 0);
        let mut bytes = Vec::new();
        write_property_tag(
            &mut bytes,
            1,
            &TypeParam {
                type_index: 2,
                parameters: vec![TypeParam {
                    type_index: 3,
                    parameters: vec![],
                }],
            },
            0,
            &nested,
        );
        write_property_terminator(&mut bytes, 0);
        let original = read_tagged_property_stream(
            &mut Reader::new(&bytes),
            &package.summary.versions,
            &package.names,
            "Filter",
        )
        .unwrap();
        let mut expected = original.clone();
        let mut nested_reader = Reader::new(&bytes)
            .bounded(original.records[0].payload, "Nested")
            .unwrap();
        let mut expected_nested = read_tagged_property_stream(
            &mut nested_reader,
            &package.summary.versions,
            &package.names,
            "Nested",
        )
        .unwrap();
        expected_nested.records[0].value = PropertyValue::Int(42);
        expected_nested.records[1].value =
            PropertyValue::Array(vec![PropertyValue::Float(1.25), PropertyValue::Float(-2.5)]);
        expected_nested.records[2].value = PropertyValue::Text(Box::new(TextValue {
            source: "Nested text".to_owned(),
            history: TextHistory::Base {
                namespace: "Fixture".to_owned(),
                key: "Label".to_owned(),
                dev_notes: String::new(),
            },
        }));
        expected.records[0].value = PropertyValue::Struct(Box::new(expected_nested));
        let mut unfiltered = original.clone();
        decode_property_stream_values(&bytes, &mut unfiltered, &package).unwrap();
        assert_eq!(unfiltered, expected);
        let mut unfiltered_scope = original.clone();
        decode_property_stream_values_at_depth(
            &bytes,
            &mut unfiltered_scope,
            &package,
            DecodeScope::root(None),
        )
        .unwrap();
        assert_eq!(unfiltered_scope, expected);
        let mut filtered = original;
        decode_property_stream_values_at_depth(
            &bytes,
            &mut filtered,
            &package,
            DecodeScope::root(Some(&TextAndStructs)),
        )
        .unwrap();
        let PropertyValue::Struct(nested) = &mut expected.records[0].value else {
            panic!("expected nested struct")
        };
        for record in &mut nested.records[..2] {
            record.value = PropertyValue::Raw {
                reason: RawReason::NotRequested,
            };
        }
        // Full equality also checks every original tag, payload span and stream boundary.
        assert_eq!(filtered, expected);
    }

    #[test]
    fn scalar_arrays_match_bounded_typed_decoding() {
        for name in [
            "Int8Property",
            "Int16Property",
            "IntProperty",
            "Int32Property",
            "Int64Property",
            "UInt8Property",
            "UInt16Property",
            "UInt32Property",
            "UInt64Property",
            "FloatProperty",
            "DoubleProperty",
            "ObjectProperty",
            "ClassProperty",
            "WeakObjectProperty",
            "InterfaceProperty",
            "LazyObjectProperty",
            "ByteProperty",
        ] {
            let tree = PropertyTypeName {
                name: crate::test_support::name_ref(0, 0),
                parameters: vec![].into(),
            };
            let spec = TypeSpec {
                name,
                tree: &tree,
                struct_guid: None,
            };
            let size = fixed_serialized_size(name, &tree).unwrap();
            let bytes: Vec<u8> = match name {
                "FloatProperty" => [0.0_f32, -2.25, f32::MAX]
                    .into_iter()
                    .flat_map(f32::to_le_bytes)
                    .collect(),
                "DoubleProperty" => [0.0_f64, -2.25, f64::MAX]
                    .into_iter()
                    .flat_map(f64::to_le_bytes)
                    .collect(),
                _ => [vec![0; size], vec![0xff; size], (0..size as u8).collect()].concat(),
            };
            let package = test_package(vec![]);
            let mut reference = Reader::new(&bytes);
            let mut expected = Vec::new();
            for index in 0..3 {
                let path = ElementPath::new(&"Array", "", index, "");
                let mut element = reference.take_bounded(size as u64, &path).unwrap();
                expected.push(
                    decode_typed_value(
                        &bytes,
                        spec,
                        PropertyTagFlags::default(),
                        &mut element,
                        &package,
                        &path,
                        DecodeScope::root(None),
                    )
                    .unwrap()
                    .unwrap(),
                );
                assert_eq!(element.remaining(), 0, "{name}");
            }
            // Scalar tags must agree with the existing bounded typed decoder, including
            // relocated payload spans; the scalar shortcut is independent of array decoding.
            let tagged_package = test_package(vec![name.to_owned(), "Value".to_owned()]);
            for (index, expected_value) in expected.iter().enumerate() {
                let mut record = PropertyRecord {
                    name: crate::test_support::name_ref(1, 0),
                    type_name: tree.clone(),
                    array_index: 0,
                    flags: PropertyTagFlags::default(),
                    property_guid: None,
                    struct_guid: None,
                    extensions: None,
                    payload: Span::new((index * size) as u64, size as u64).unwrap(),
                    value: PropertyValue::Raw {
                        reason: RawReason::UnsupportedType,
                    },
                };
                decode_property_record(
                    &bytes,
                    &mut record,
                    &tagged_package,
                    DecodeScope::root(None),
                )
                .unwrap();
                assert_eq!(&record.value, expected_value, "tagged {name}: {index}");
            }
            for serializer in [
                ContainerSerializer::Tagged,
                ContainerSerializer::BinaryOrNative,
                ContainerSerializer::Unknown,
            ] {
                let mut payload = Reader::new(&bytes);
                assert_eq!(
                    decode_array_elements(
                        &bytes,
                        spec,
                        &mut payload,
                        &package,
                        &"Array",
                        DecodeScope::root(None),
                        3,
                        serializer
                    )
                    .unwrap(),
                    PropertyValue::Array(expected.clone()),
                    "{name}: {serializer:?}"
                );
                assert_eq!(payload.tell(), reference.tell(), "{name}");
                let mut empty = Reader::new(&[]);
                assert_eq!(
                    decode_array_elements(
                        &[],
                        spec,
                        &mut empty,
                        &package,
                        &"Array",
                        DecodeScope::root(None),
                        0,
                        serializer
                    )
                    .unwrap(),
                    PropertyValue::Array(vec![]),
                    "{name}: empty"
                );
            }
        }
    }

    #[test]
    fn validated_name_arrays_keep_per_element_errors() {
        for name in ["NameProperty", "EnumProperty", "ByteProperty"] {
            let tree = PropertyTypeName {
                name: crate::test_support::name_ref(0, 0),
                parameters: if name == "ByteProperty" {
                    vec![PropertyTypeName {
                        name: crate::test_support::name_ref(1, 0),
                        parameters: vec![].into(),
                    }]
                } else {
                    vec![]
                }
                .into(),
            };
            let spec = TypeSpec {
                name,
                tree: &tree,
                struct_guid: None,
            };
            assert!(ScalarKind::from_type(spec).is_none());
            let package = test_package(vec![]);
            let bytes = [0xff; 8];
            let mut reference = Reader::new(&bytes);
            let expected = decode_typed_value(
                &bytes,
                spec,
                PropertyTagFlags::default(),
                &mut reference,
                &package,
                &ElementPath::new(&"Array", "", 0, ""),
                DecodeScope::root(None),
            )
            .unwrap_err();
            let mut payload = Reader::new(&bytes);
            let actual = decode_array_elements(
                &bytes,
                spec,
                &mut payload,
                &package,
                &"Array",
                DecodeScope::root(None),
                1,
                ContainerSerializer::Tagged,
            )
            .unwrap_err();
            assert_eq!(actual.kind(), expected.kind(), "{name}");
            assert_eq!(actual.to_string(), expected.to_string(), "{name}");
            assert_eq!(actual.raw_reason(), expected.raw_reason(), "{name}");
        }
    }

    #[test]
    fn wide_strings_keep_utf16_values_and_errors() {
        let text = "Wide \u{732b} \u{1f680}";
        let units: Vec<u16> = text.encode_utf16().chain([0]).collect();
        let mut bytes = (-(units.len() as i32)).to_le_bytes().to_vec();
        bytes.extend(units.iter().flat_map(|unit| unit.to_le_bytes()));
        let mut reader = Reader::new(&bytes);
        assert_eq!(reader.read_fstring("Text").unwrap(), text);
        assert_eq!(reader.remaining(), 0);

        for units in [[0xd800_u16, 0], [0xdc00, 0]] {
            let mut bytes = (-2_i32).to_le_bytes().to_vec();
            bytes.extend(units.into_iter().flat_map(u16::to_le_bytes));
            let mut reader = Reader::new(&bytes);
            let error = reader.read_fstring("Text").unwrap_err();
            assert_eq!(
                error.kind(),
                crate::archive::ArchiveErrorKind::InvalidString
            );
            assert_eq!(error.offset(), 0);
            assert_eq!(error.path(), "Text");
            assert_eq!(
                error.detail(),
                "wide FString is invalid UTF-16: invalid utf-16: lone surrogate found"
            );
            assert_eq!(reader.remaining(), 0);
        }
    }

    fn decode_record(
        names: Vec<String>,
        type_index: i32,
        type_params: Vec<PropertyTypeName>,
        flags: PropertyTagFlags,
        payload: &[u8],
    ) -> PropertyValue {
        decode_record_result(names, type_index, type_params, flags, payload).expect("decode record")
    }

    fn decode_record_result(
        names: Vec<String>,
        type_index: i32,
        type_params: Vec<PropertyTypeName>,
        flags: PropertyTagFlags,
        payload: &[u8],
    ) -> Result<PropertyValue, PropertyError> {
        decode_record_with_package(test_package(names), type_index, type_params, flags, payload)
    }

    fn decode_record_with_package(
        package: Package,
        type_index: i32,
        type_params: Vec<PropertyTypeName>,
        flags: PropertyTagFlags,
        payload: &[u8],
    ) -> Result<PropertyValue, PropertyError> {
        let source = payload.to_vec();
        let record = PropertyRecord {
            name: crate::test_support::name_ref(0, 0),
            type_name: PropertyTypeName {
                name: crate::test_support::name_ref(type_index, 0),
                parameters: type_params.into(),
            },
            array_index: 0,
            flags,
            property_guid: None,
            struct_guid: None,
            extensions: None,
            payload: Span::new(0, source.len() as u64).expect("payload span"),
            value: PropertyValue::Raw {
                reason: RawReason::UnsupportedType,
            },
        };
        let mut record = record;
        decode_property_record(&source, &mut record, &package, DecodeScope::root(None))?;
        Ok(record.value)
    }

    fn decode_stream(payload: &[u8]) -> PropertyStream {
        let bytes = payload.to_vec();
        let names = vec![
            "None".into(),
            "NestedInt".into(),
            "IntProperty".into(),
            "NestedVector".into(),
            "StructProperty".into(),
            "Vector".into(),
        ];
        let mut reader = Reader::new(&bytes);
        let mut stream =
            read_tagged_property_stream(&mut reader, &ue5_versions(), &names, "Test.Struct")
                .expect("parse struct stream");
        let package = test_package(names);
        decode_property_stream_values(&bytes, &mut stream, &package).expect("decode struct");
        stream
    }

    fn versioned_package(names: &[&str], ue5: i32) -> Package {
        let mut package = test_package(names.iter().map(|name| (*name).to_owned()).collect());
        package.summary.versions.ue5 = ue5;
        package
    }

    fn legacy_extras(parameters: &[i32], struct_tag: bool, ue5: i32) -> Vec<u8> {
        let mut extras = Vec::new();
        for parameter in parameters {
            push_i32(&mut extras, *parameter);
            push_i32(&mut extras, 0);
        }
        if struct_tag {
            extras.extend_from_slice(&[0; 16]);
        }
        extras.push(0);
        if ue5 >= 1011 {
            extras.push(0);
        }
        extras
    }

    #[test]
    fn legacy_codec_failure_keeps_the_next_record_at_its_boundary() {
        use crate::test_support::write_legacy_property_tag;
        for ue5 in [0, 1000, 1010, 1011] {
            let package = versioned_package(&["None", "Value", "IntProperty"], ue5);
            let mut bytes = Vec::new();
            let extras = legacy_extras(&[], false, ue5);
            write_legacy_property_tag(&mut bytes, 1, 2, &extras, &[0xFF]);
            write_legacy_property_tag(&mut bytes, 1, 2, &extras, &42_i32.to_le_bytes());
            write_property_terminator(&mut bytes, 0);
            let mut reader = Reader::new(&bytes);
            let mut stream = read_tagged_property_stream(
                &mut reader,
                &package.summary.versions,
                &package.names,
                "Test",
            )
            .unwrap();
            decode_property_stream_values(&bytes, &mut stream, &package).unwrap();
            assert!(matches!(
                &stream.records[0].value,
                PropertyValue::Raw { reason } if matches!(reason, RawReason::LegacyDecoderRejected(_))
            ));
            assert_eq!(stream.records[0].payload.len(), 1);
            assert_eq!(stream.records[1].value, PropertyValue::Int(42));
            assert_eq!(reader.tell(), bytes.len() as u64);
        }
    }

    #[test]
    fn legacy_byte_arrays_recover_enum_names_only_from_the_exact_bounded_stride() {
        let inner = PropertyTypeName {
            name: crate::test_support::name_ref(2, 0),
            parameters: vec![].into(),
        };
        for ue5 in [0, 1000, 1004, 1009, 1011, 1012] {
            let package = versioned_package(
                &[
                    "Value",
                    "ArrayProperty",
                    "ByteProperty",
                    "Fixture::One",
                    "Fixture::Two",
                ],
                ue5,
            );
            let decode = |payload: &[u8]| {
                decode_record_with_package(
                    package.clone(),
                    1,
                    vec![inner.clone()],
                    PropertyTagFlags::default(),
                    payload,
                )
            };
            // Plain byte arrays (including an eight-byte array) retain the uint8 layout.
            for bytes in [vec![], vec![3], vec![0, 1, 2, 3, 4, 5, 6, 7]] {
                let mut payload = (bytes.len() as i32).to_le_bytes().to_vec();
                payload.extend(&bytes);
                assert_eq!(
                    decode(&payload).unwrap(),
                    PropertyValue::Array(
                        bytes
                            .into_iter()
                            .map(|value| PropertyValue::UInt(u64::from(value)))
                            .collect()
                    )
                );
            }
            let mut payload = 2_i32.to_le_bytes().to_vec();
            for name in [3_i32, 4] {
                push_i32(&mut payload, name);
                push_i32(&mut payload, 0);
            }
            let decoded = decode(&payload).unwrap();
            if ue5 < 1012 {
                assert_eq!(
                    decoded,
                    PropertyValue::Array(vec![
                        PropertyValue::Enum(crate::test_support::name_ref(3, 0)),
                        PropertyValue::Enum(crate::test_support::name_ref(4, 0))
                    ])
                );
            } else {
                // Complete type names are authoritative; omitted enum identity means uint8.
                assert!(matches!(decoded, PropertyValue::Raw { .. }));
            }
            for end in [5, 11, 12, 19] {
                assert!(matches!(
                    decode(&payload[..end]),
                    Ok(PropertyValue::Raw { .. }) | Err(_)
                ));
            }
            let mut bad = payload.clone();
            bad[4..8].copy_from_slice(&i32::MAX.to_le_bytes());
            assert!(matches!(decode(&bad).unwrap(), PropertyValue::Raw { .. }));
            payload.push(0);
            assert!(matches!(
                decode(&payload).unwrap(),
                PropertyValue::Raw { .. }
            ));
        }
    }

    #[test]
    fn math_struct_components_and_array_strides_follow_lwc_and_inner_tag_gates() {
        use crate::test_support::write_legacy_property_tag;
        for ue5 in [0, 1003, 1004, 1005, 1011, 1012, 1013, 1017, 1018] {
            for (name, components) in [
                ("Vector", 3),
                ("Vector3f", 3),
                ("Vector4f", 4),
                ("Box2f", 4),
                ("IntVector2", 2),
                ("Vector2D", 2),
                ("Vector4", 4),
                ("Rotator", 3),
                ("Quat", 4),
                ("Plane", 4),
                ("Box", 6),
                ("Box2D", 4),
                ("Matrix", 16),
            ] {
                let fixed_float = matches!(name, "Vector3f" | "Vector4f" | "Box2f");
                if ue5 == 0 && (fixed_float || name == "IntVector2") {
                    continue;
                }
                let package = versioned_package(
                    &["None", "Value", "StructProperty", "ArrayProperty", name],
                    ue5,
                );
                let mut element = Vec::new();
                for index in 0..components {
                    if name == "IntVector2" {
                        push_i32(&mut element, if index == 0 { i32::MIN } else { i32::MAX });
                    } else if ue5 >= 1004 && !fixed_float {
                        push_f64(&mut element, f64::from(index) + 0.25);
                    } else {
                        push_f32(&mut element, index as f32 + 0.25);
                    }
                }
                if matches!(name, "Box" | "Box2D" | "Box2f") {
                    element.push(1);
                }
                let struct_type = PropertyTypeName {
                    name: crate::test_support::name_ref(2, 0),
                    parameters: vec![PropertyTypeName {
                        name: crate::test_support::name_ref(4, 0),
                        parameters: vec![].into(),
                    }]
                    .into(),
                };
                let scalar = decode_record_with_package(
                    package.clone(),
                    2,
                    struct_type.parameters.to_vec(),
                    PropertyTagFlags(0),
                    &element,
                )
                .unwrap();
                assert!(
                    !matches!(scalar, PropertyValue::Raw { .. }),
                    "{name}, {ue5}"
                );
                let mut array = Vec::new();
                push_i32(&mut array, 2);
                let mut elements = element.clone();
                elements.extend_from_slice(&element);
                if ue5 < 1012 {
                    write_legacy_property_tag(
                        &mut array,
                        1,
                        2,
                        &legacy_extras(&[4], true, ue5),
                        &elements,
                    );
                } else {
                    array.extend_from_slice(&elements);
                }
                let inner = if ue5 < 1012 {
                    PropertyTypeName {
                        name: crate::test_support::name_ref(2, 0),
                        parameters: vec![].into(),
                    }
                } else {
                    struct_type
                };
                let value = decode_record_with_package(
                    package.clone(),
                    3,
                    vec![inner.clone()],
                    PropertyTagFlags(0),
                    &array,
                )
                .unwrap();
                assert_eq!(
                    value,
                    PropertyValue::Array(vec![scalar.clone(), scalar]),
                    "{name}, {ue5}"
                );
                array.pop();
                let malformed = decode_record_with_package(
                    package,
                    3,
                    vec![inner],
                    PropertyTagFlags(0),
                    &array,
                );
                if ue5 < 1012 {
                    assert!(matches!(malformed.unwrap(), PropertyValue::Raw { .. }));
                } else {
                    assert!(malformed.is_err());
                }
            }
        }
    }

    #[test]
    fn ue4_vector3f_short_names_are_not_claimed_as_builtin_math() {
        let package = versioned_package(&["StructProperty", "Vector3f"], 0);
        let bytes = [1.25_f32, -2.5, 3.75]
            .into_iter()
            .flat_map(f32::to_le_bytes)
            .collect::<Vec<_>>();
        assert!(matches!(
            decode_record_with_package(
                package,
                0,
                vec![PropertyTypeName {
                    name: crate::test_support::name_ref(1, 0),
                    parameters: vec![].into(),
                }],
                PropertyTagFlags(0),
                &bytes,
            )
            .unwrap(),
            PropertyValue::Raw { .. }
        ));
    }

    #[test]
    fn vector3f_preserves_float_bits_and_rejects_inexact_property_spans() {
        for ue5 in [1003, 1004, 1011, 1012, 1017, 1018] {
            let package =
                versioned_package(&["StructProperty", "Vector3f", "/Script/CoreUObject"], ue5);
            let identity = PropertyTypeName {
                name: crate::test_support::name_ref(1, 0),
                parameters: vec![PropertyTypeName {
                    name: crate::test_support::name_ref(2, 0),
                    parameters: vec![].into(),
                }]
                .into(),
            };
            let values = [-0.0_f32, f32::from_bits(1), f32::MAX];
            let bytes: Vec<_> = values.into_iter().flat_map(f32::to_le_bytes).collect();
            let decode = |bytes: &[u8]| {
                decode_record_with_package(
                    package.clone(),
                    0,
                    vec![identity.clone()],
                    PropertyTagFlags(0x08),
                    bytes,
                )
            };
            let PropertyValue::NativeStruct { fields } = decode(&bytes).unwrap() else {
                panic!("Vector3f was not decoded at version {ue5}");
            };
            for ((field, name), expected) in fields.iter().zip(["X", "Y", "Z"]).zip(values) {
                assert_eq!(field.name, name);
                let PropertyValue::Float(value) = field.value else {
                    panic!("Vector3f component lost its float width");
                };
                assert_eq!(value.to_bits(), expected.to_bits());
            }
            assert_eq!(fields.len(), 3);
            for end in 0..bytes.len() {
                assert!(matches!(
                    decode(&bytes[..end]),
                    Err(_) | Ok(PropertyValue::Raw { .. })
                ));
            }
            let mut trailing = bytes.clone();
            trailing.push(0);
            assert!(matches!(
                decode(&trailing).unwrap(),
                PropertyValue::Raw { .. }
            ));
            let mut reader = Reader::new(&trailing);
            assert!(
                native_values::generated_value(
                    &trailing,
                    "/Script/CoreUObject.Vector3f",
                    &mut reader,
                    &package,
                    &"Fixture",
                    DecodeScope::root(None),
                )
                .unwrap()
                .is_some()
            );
            assert_eq!(reader.tell(), 12);
            assert_eq!(reader.read_u8("FollowingField").unwrap(), 0);
        }
    }

    #[test]
    fn binary_vector3f_map_keys_preserve_entry_boundaries_and_opaque_fallback() {
        for ue5 in [1012, 1017, 1018] {
            let package = versioned_package(
                &[
                    "StructProperty",
                    "Vector3f",
                    "/Script/CoreUObject",
                    "MapProperty",
                    "IntProperty",
                    "OpaqueStruct",
                    "/Script/Fixture",
                ],
                ue5,
            );
            let vector = PropertyTypeName {
                name: crate::test_support::name_ref(0, 0),
                parameters: vec![PropertyTypeName {
                    name: crate::test_support::name_ref(1, 0),
                    parameters: vec![PropertyTypeName {
                        name: crate::test_support::name_ref(2, 0),
                        parameters: vec![].into(),
                    }]
                    .into(),
                }]
                .into(),
            };
            let integer = PropertyTypeName {
                name: crate::test_support::name_ref(4, 0),
                parameters: vec![].into(),
            };
            let mut bytes = vec![];
            push_i32(&mut bytes, 0);
            push_i32(&mut bytes, 2);
            for (x, value) in [(1.25_f32, 7), (-4.5_f32, -13)] {
                for component in [x, 2.5, -3.75] {
                    push_f32(&mut bytes, component);
                }
                push_i32(&mut bytes, value);
            }
            let decode = |value_type, bytes: &[u8]| {
                decode_record_with_package(
                    package.clone(),
                    3,
                    vec![vector.clone(), value_type],
                    PropertyTagFlags(0x08),
                    bytes,
                )
            };
            let PropertyValue::Map(entries) = decode(integer.clone(), &bytes).unwrap() else {
                panic!("Vector3f map was not decoded");
            };
            assert_eq!(entries.len(), 2);
            for (entry, (x, value)) in entries.iter().zip([(1.25, 7), (-4.5, -13)]) {
                let PropertyValue::NativeStruct { fields } = &entry.key else {
                    panic!("Vector3f map key was not decoded");
                };
                assert_eq!(
                    fields
                        .iter()
                        .find(|field| field.name == "X")
                        .map(|field| &field.value),
                    Some(&PropertyValue::Float(x))
                );
                assert_eq!(entry.value, PropertyValue::Int(value));
            }
            // Before Vector3f support this binary container stayed opaque. A later
            // truncation or unsupported value must still preserve that entire property.
            bytes.pop();
            assert!(matches!(
                decode(integer, &bytes).unwrap(),
                PropertyValue::Raw { .. }
            ));
            let opaque = PropertyTypeName {
                name: crate::test_support::name_ref(0, 0),
                parameters: vec![PropertyTypeName {
                    name: crate::test_support::name_ref(5, 0),
                    parameters: vec![PropertyTypeName {
                        name: crate::test_support::name_ref(6, 0),
                        parameters: vec![].into(),
                    }]
                    .into(),
                }]
                .into(),
            };
            assert!(matches!(
                decode(opaque, &bytes).unwrap(),
                PropertyValue::Raw { .. }
            ));
        }
    }

    #[test]
    fn math_alias_native_widths_validity_and_map_failure_boundaries() {
        for ue5 in [1003, 1004, 1012, 1017, 1018] {
            for (name, mut bytes) in [
                (
                    "IntVector2",
                    [i32::MIN, i32::MAX]
                        .into_iter()
                        .flat_map(i32::to_le_bytes)
                        .collect::<Vec<_>>(),
                ),
                (
                    "Vector4f",
                    [-0.0_f32, f32::from_bits(1), f32::MAX, -7.25]
                        .into_iter()
                        .flat_map(f32::to_le_bytes)
                        .collect(),
                ),
                (
                    "Box2f",
                    [-8.5_f32, -4.25, 2.5, 16.0]
                        .into_iter()
                        .flat_map(f32::to_le_bytes)
                        .chain([1])
                        .collect(),
                ),
            ] {
                let package = versioned_package(
                    &[
                        "StructProperty",
                        name,
                        "/Script/CoreUObject",
                        "MapProperty",
                        "IntProperty",
                    ],
                    ue5,
                );
                let identity = PropertyTypeName {
                    name: crate::test_support::name_ref(1, 0),
                    parameters: vec![PropertyTypeName {
                        name: crate::test_support::name_ref(2, 0),
                        parameters: vec![].into(),
                    }]
                    .into(),
                };
                let decode = |payload: &[u8]| {
                    decode_record_with_package(
                        package.clone(),
                        0,
                        vec![identity.clone()],
                        PropertyTagFlags(8),
                        payload,
                    )
                };
                let scalar = decode(&bytes).unwrap();
                assert!(!matches!(scalar, PropertyValue::Raw { .. }));
                if let PropertyValue::NativeStruct { fields } = &scalar {
                    if name == "IntVector2" {
                        assert_eq!(fields[0].value, PropertyValue::Int(i64::from(i32::MIN)));
                        assert_eq!(fields[1].value, PropertyValue::Int(i64::from(i32::MAX)));
                    } else if name == "Vector4f" {
                        let PropertyValue::Float(x) = fields[0].value else {
                            panic!("float width lost")
                        };
                        assert_eq!(x.to_bits(), (-0.0_f32).to_bits());
                        assert_eq!(fields[1].value, PropertyValue::Float(f32::from_bits(1)));
                        assert_eq!(fields[2].value, PropertyValue::Float(f32::MAX));
                    } else {
                        assert_eq!(fields[2].value, PropertyValue::UInt(1));
                    }
                }
                for end in 0..bytes.len() {
                    assert!(matches!(
                        decode(&bytes[..end]),
                        Err(_) | Ok(PropertyValue::Raw { .. })
                    ));
                }
                let mut map = vec![0; 4];
                push_i32(&mut map, 2);
                for value in [7, -13] {
                    map.extend_from_slice(&bytes);
                    push_i32(&mut map, value);
                }
                let decode_map = |payload: &[u8]| {
                    decode_record_with_package(
                        package.clone(),
                        3,
                        vec![
                            PropertyTypeName {
                                name: crate::test_support::name_ref(0, 0),
                                parameters: vec![identity.clone()].into(),
                            },
                            PropertyTypeName {
                                name: crate::test_support::name_ref(4, 0),
                                parameters: vec![].into(),
                            },
                        ],
                        PropertyTagFlags(8),
                        payload,
                    )
                };
                assert_eq!(
                    decode_map(&map).unwrap(),
                    PropertyValue::Map(vec![
                        MapEntry {
                            key: scalar.clone(),
                            value: PropertyValue::Int(7)
                        },
                        MapEntry {
                            key: scalar,
                            value: PropertyValue::Int(-13)
                        }
                    ])
                );
                map.pop();
                assert!(matches!(
                    decode_map(&map).unwrap(),
                    PropertyValue::Raw { .. }
                ));
                bytes.push(0);
                assert!(matches!(decode(&bytes).unwrap(), PropertyValue::Raw { .. }));
                if name == "Box2f" {
                    bytes.pop();
                    bytes[16] = 2;
                    assert!(matches!(
                        decode(&bytes),
                        Err(_) | Ok(PropertyValue::Raw { .. })
                    ));
                }
                let mut older = package.clone();
                older.summary.versions.ue5 = 0;
                assert!(
                    native_values::math_struct(name, &mut Reader::new(&bytes), &older, &"Fixture")
                        .unwrap()
                        .is_none()
                );
            }
        }
    }

    #[test]
    fn complete_math_identities_do_not_match_a_project_module() {
        for (name, size) in [
            ("Vector", 24),
            ("Vector3f", 12),
            ("Vector4f", 16),
            ("IntVector2", 8),
            ("Box2f", 17),
            ("Quat", 32),
            ("Box", 49),
            ("Box2D", 33),
            ("Matrix", 128),
        ] {
            let package = versioned_package(&["StructProperty", name, "/Script/Fixture"], 1012);
            let value = decode_record_with_package(
                package,
                0,
                vec![PropertyTypeName {
                    name: crate::test_support::name_ref(1, 0),
                    parameters: vec![PropertyTypeName {
                        name: crate::test_support::name_ref(2, 0),
                        parameters: vec![].into(),
                    }]
                    .into(),
                }],
                PropertyTagFlags(0x08),
                &vec![0; size],
            )
            .unwrap();
            assert_eq!(
                value,
                PropertyValue::Raw {
                    reason: RawReason::UnsupportedType
                }
            );
        }
    }

    #[test]
    fn legacy_user_defined_guids_preserve_colliding_scalar_and_array_text() {
        use crate::test_support::write_legacy_property_tag;
        for ue5 in [0, 1000, 1009, 1011] {
            for name in [
                "Vector",
                "Vector3f",
                "Vector2D",
                "Quat",
                "Guid",
                "RichCurveKey",
                "DataTableRowHandle",
                "PerPlatformFloat",
                "SkeletalMeshSamplingLODBuiltData",
                "GameplayTagContainer",
                "ExpressionInput",
                "ScalarMaterialInput",
                "ColorMaterialInput",
                "NiagaraDataInterfaceGPUParamInfo",
                "NiagaraDataInterfaceGeneratedFunction",
            ] {
                let mut package = versioned_package(
                    &[
                        "None",
                        "Value",
                        "StructProperty",
                        "ArrayProperty",
                        name,
                        "Caption",
                        "TextProperty",
                        "IntProperty",
                    ],
                    ue5,
                );
                package
                    .summary
                    .custom_versions
                    .push(crate::package::CustomVersion {
                        key: Guid {
                            a: 0x375EC13C,
                            b: 0x06E448FB,
                            c: 0xB50084F0,
                            d: 0x262A717E,
                        },
                        version: 1,
                        friendly_name: None,
                    });
                let mut text = Vec::new();
                push_i32(&mut text, 0);
                text.push(0); // FTextHistory::Base
                for value in ["Fixture", "Caption", "Hello"] {
                    push_fstring(&mut text, value);
                }
                if package.summary.has_text_dev_notes() {
                    push_fstring(&mut text, "Translator note");
                }
                let mut fields = Vec::new();
                write_legacy_property_tag(
                    &mut fields,
                    5,
                    6,
                    &legacy_extras(&[], false, ue5),
                    &text,
                );
                write_property_terminator(&mut fields, 0);
                let mut struct_extras = legacy_extras(&[4], true, ue5);
                struct_extras[8..24].fill(1); // UUserDefinedStruct::GetCustomGuid
                for array in [false, true] {
                    let mut bytes = Vec::new();
                    if array {
                        let mut payload = Vec::new();
                        push_i32(&mut payload, 2);
                        let mut elements = fields.clone();
                        elements.extend_from_slice(&fields);
                        write_legacy_property_tag(&mut payload, 1, 2, &struct_extras, &elements);
                        write_legacy_property_tag(
                            &mut bytes,
                            1,
                            3,
                            &legacy_extras(&[2], false, ue5),
                            &payload,
                        );
                    } else {
                        write_legacy_property_tag(&mut bytes, 1, 2, &struct_extras, &fields);
                    }
                    write_legacy_property_tag(
                        &mut bytes,
                        1,
                        7,
                        &legacy_extras(&[], false, ue5),
                        &42_i32.to_le_bytes(),
                    );
                    write_property_terminator(&mut bytes, 0);
                    let mut reader = Reader::new(&bytes);
                    let mut stream = read_tagged_property_stream(
                        &mut reader,
                        &package.summary.versions,
                        &package.names,
                        "Test",
                    )
                    .unwrap();
                    decode_property_stream_values(&bytes, &mut stream, &package).unwrap();
                    let values = match &stream.records[0].value {
                        PropertyValue::Array(values) if array => values.iter().collect::<Vec<_>>(),
                        value if !array => vec![value],
                        value => panic!("{name}, {ue5}: expected struct array, got {value:?}"),
                    };
                    assert_eq!(values.len(), if array { 2 } else { 1 });
                    for value in values {
                        let PropertyValue::Struct(nested) = value else {
                            panic!("{name}, {ue5}: expected tagged struct, got {value:?}");
                        };
                        assert_eq!(nested.records.len(), 1);
                        assert_eq!(
                            nested.records[0].value,
                            PropertyValue::Text(Box::new(TextValue {
                                source: "Hello".into(),
                                history: TextHistory::Base {
                                    namespace: "Fixture".into(),
                                    key: "Caption".into(),
                                    dev_notes: if package.summary.has_text_dev_notes() {
                                        "Translator note".into()
                                    } else {
                                        String::new()
                                    }
                                }
                            })),
                            "{name}, {ue5}, array={array}"
                        );
                    }
                    assert_eq!(stream.records[1].value, PropertyValue::Int(42));
                    assert_eq!(reader.tell(), bytes.len() as u64);
                }
            }
        }
    }

    #[test]
    fn legacy_transform_members_keep_tagged_framing_and_versioned_components() {
        use crate::test_support::write_legacy_property_tag;
        for ue5 in [0, 1003, 1004, 1005] {
            let package = versioned_package(
                &[
                    "None",
                    "Value",
                    "StructProperty",
                    "Transform",
                    "Quat",
                    "Vector",
                    "Rotation",
                    "Translation",
                    "Scale3D",
                ],
                ue5,
            );
            let mut bytes = Vec::new();
            for (field, kind, count) in [(6, 4, 4), (7, 5, 3), (8, 5, 3)] {
                let mut payload = Vec::new();
                for _ in 0..count {
                    if ue5 >= 1004 {
                        push_f64(&mut payload, 1.25);
                    } else {
                        push_f32(&mut payload, 1.25);
                    }
                }
                write_legacy_property_tag(
                    &mut bytes,
                    field,
                    2,
                    &legacy_extras(&[kind], true, ue5),
                    &payload,
                );
            }
            write_property_terminator(&mut bytes, 0);
            let value = decode_record_with_package(
                package,
                2,
                vec![PropertyTypeName {
                    name: crate::test_support::name_ref(3, 0),
                    parameters: vec![].into(),
                }],
                PropertyTagFlags(0),
                &bytes,
            )
            .unwrap();
            let PropertyValue::Struct(stream) = value else {
                panic!("Transform must stay tagged");
            };
            assert_eq!(stream.records.len(), 3);
            assert!(matches!(
                stream.records[0].value,
                PropertyValue::NativeStruct { .. }
            ));
            for record in &stream.records[1..] {
                assert_eq!(
                    record.value,
                    PropertyValue::Vector(VectorValue {
                        x: 1.25,
                        y: 1.25,
                        z: 1.25,
                    })
                );
            }
        }
    }

    #[test]
    fn legacy_edited_document_arrays_decode_soft_path_structs() {
        use crate::test_support::write_legacy_property_tag;
        // SoftObjectPath.cpp FSoftObjectPath::SerializePath; Blueprint.h FEditedDocumentInfo.
        for ue5 in [0, 1000, 1007] {
            let package = versioned_package(
                &[
                    "None",
                    "LastEditedDocuments",
                    "ArrayProperty",
                    "StructProperty",
                    "EditedDocumentInfo",
                    "EditedObjectPath",
                    "SoftObjectPath",
                    "/Game/Fixture.Asset",
                    "Child",
                ],
                ue5,
            );
            let mut path = Vec::new();
            if ue5 >= 1007 {
                // FTopLevelAssetPath's two FNames, introduced in UE 5.1.
                push_i32(&mut path, 7);
                push_i32(&mut path, 0);
                push_i32(&mut path, 0);
                push_i32(&mut path, 0);
            } else {
                push_i32(&mut path, 7);
                push_i32(&mut path, 0);
            }
            push_fstring(&mut path, "Child");
            let mut document = Vec::new();
            write_legacy_property_tag(&mut document, 5, 3, &legacy_extras(&[6], true, ue5), &path);
            write_property_terminator(&mut document, 0);
            let mut elements = document.clone();
            elements.extend_from_slice(&document);
            let mut payload = Vec::new();
            push_i32(&mut payload, 2);
            write_legacy_property_tag(
                &mut payload,
                1,
                3,
                &legacy_extras(&[4], true, ue5),
                &elements,
            );
            let mut bytes = Vec::new();
            write_legacy_property_tag(&mut bytes, 1, 2, &legacy_extras(&[3], false, ue5), &payload);
            write_property_terminator(&mut bytes, 0);
            let mut reader = Reader::new(&bytes);
            let mut stream = read_tagged_property_stream(
                &mut reader,
                &package.summary.versions,
                &package.names,
                "Fixture",
            )
            .unwrap();
            decode_property_stream_values(&bytes, &mut stream, &package).unwrap();
            let PropertyValue::Array(documents) = &stream.records[0].value else {
                panic!("expected array");
            };
            assert_eq!(documents.len(), 2);
            for document in documents {
                let PropertyValue::Struct(fields) = document else {
                    panic!("expected document");
                };
                assert_eq!(
                    fields.records[0].value,
                    PropertyValue::SoftObjectPath("/Game/Fixture.Asset:Child".into())
                );
            }
        }
    }

    #[test]
    fn frame_numbers_and_slate_view_offsets_use_their_fixed_numeric_layouts() {
        for ue5 in [0, 1003, 1017] {
            let package = versioned_package(&["StructProperty", "FrameNumber"], ue5);
            let value = decode_record_with_package(
                package,
                0,
                vec![PropertyTypeName {
                    name: crate::test_support::name_ref(1, 0),
                    parameters: vec![].into(),
                }],
                PropertyTagFlags(0),
                &42_i32.to_le_bytes(),
            )
            .unwrap();
            assert_eq!(value, PropertyValue::Int(42));
        }
        let package = versioned_package(&["StructProperty", "DeprecateSlateVector2D"], 1017);
        let bytes = [1.25_f32.to_le_bytes(), (-2.5_f32).to_le_bytes()].concat();
        let value = decode_record_with_package(
            package,
            0,
            vec![PropertyTypeName {
                name: crate::test_support::name_ref(1, 0),
                parameters: vec![].into(),
            }],
            PropertyTagFlags(0),
            &bytes,
        )
        .unwrap();
        let PropertyValue::NativeStruct { fields } = value else {
            panic!("view offset");
        };
        assert_eq!(fields[0].value, PropertyValue::Float(1.25));
        assert_eq!(fields[1].value, PropertyValue::Float(-2.5));
    }

    #[test]
    fn soft_path_name_and_table_gates_include_empty_tables() {
        for ue5 in [0, 1006, 1007, 1008, 1009] {
            for table in [false, true] {
                let mut package = versioned_package(
                    &[
                        "SoftObjectProperty",
                        "/Game/Fixture.Asset",
                        "/Game/Fixture",
                        "Asset",
                        "None",
                    ],
                    ue5,
                );
                if table {
                    package.soft_object_paths = vec!["/Game/Fixture.Asset:Child".into()];
                }
                let mut bytes = Vec::new();
                if ue5 >= 1008 && table {
                    push_i32(&mut bytes, 0);
                } else {
                    let names = if ue5 < 1007 {
                        vec![1, 0]
                    } else {
                        vec![2, 0, 3, 0]
                    };
                    for word in names {
                        push_i32(&mut bytes, word);
                    }
                    push_fstring(&mut bytes, "Child");
                }
                let value = decode_record_with_package(
                    package.clone(),
                    0,
                    vec![],
                    PropertyTagFlags(0),
                    &bytes,
                )
                .unwrap();
                assert_eq!(
                    value,
                    PropertyValue::SoftObjectPath("/Game/Fixture.Asset:Child".into())
                );
                if ue5 >= 1008 && table {
                    let invalid = decode_record_with_package(
                        package,
                        0,
                        vec![],
                        PropertyTagFlags(0),
                        &(-1_i32).to_le_bytes(),
                    )
                    .unwrap();
                    assert!(matches!(
                        invalid,
                        PropertyValue::Raw { reason } if matches!(reason, RawReason::LegacyDecoderRejected(_))
                    ));
                }
            }
        }
    }

    #[test]
    fn culture_invariant_text_uses_editor_custom_versions_in_both_legacy_lanes() {
        use crate::test_support::editor_text_version;
        for ue5 in [0, 1009] {
            for version in [None, Some(31), Some(32), Some(33)] {
                for invariant in [false, true] {
                    let mut package = versioned_package(&["TextProperty"], ue5);
                    editor_text_version(&mut package, version);
                    let gated = version.is_some_and(|version| version >= 32);
                    let mut bytes = vec![0, 0, 0, 0, 255];
                    if gated {
                        push_i32(&mut bytes, i32::from(invariant));
                        if invariant {
                            push_fstring(&mut bytes, "Invariant");
                        }
                    }
                    let value =
                        decode_record_with_package(package, 0, vec![], PropertyTagFlags(0), &bytes)
                            .unwrap();
                    assert_eq!(
                        value,
                        PropertyValue::Text(Box::new(TextValue {
                            source: if gated && invariant {
                                "Invariant".into()
                            } else {
                                String::new()
                            },
                            history: TextHistory::None,
                        }))
                    );
                }
            }
        }
    }

    #[test]
    fn legacy_map_and_set_structs_attempt_tagged_streams_and_never_guess_widths() {
        use crate::test_support::write_legacy_property_tag;
        for ue5 in [0, 1009, 1010, 1011] {
            for (kind, parameters) in [(4, vec![2]), (5, vec![2, 3]), (5, vec![3, 2])] {
                let package = versioned_package(
                    &[
                        "None",
                        "Value",
                        "StructProperty",
                        "IntProperty",
                        "SetProperty",
                        "MapProperty",
                    ],
                    ue5,
                );
                for tagged in [true, false] {
                    let mut nested = Vec::new();
                    if tagged {
                        write_legacy_property_tag(
                            &mut nested,
                            1,
                            3,
                            &legacy_extras(&[], false, ue5),
                            &7_i32.to_le_bytes(),
                        );
                        write_property_terminator(&mut nested, 0);
                    } else {
                        nested.extend_from_slice(&[0xFF; 24]);
                    }
                    let mut payload = Vec::new();
                    push_i32(&mut payload, 0);
                    push_i32(&mut payload, 1);
                    for parameter in &parameters {
                        if *parameter == 2 {
                            payload.extend_from_slice(&nested);
                        } else {
                            push_i32(&mut payload, 42);
                        }
                    }
                    let mut bytes = Vec::new();
                    write_legacy_property_tag(
                        &mut bytes,
                        1,
                        kind,
                        &legacy_extras(&parameters, false, ue5),
                        &payload,
                    );
                    write_legacy_property_tag(
                        &mut bytes,
                        1,
                        3,
                        &legacy_extras(&[], false, ue5),
                        &99_i32.to_le_bytes(),
                    );
                    write_property_terminator(&mut bytes, 0);
                    let mut reader = Reader::new(&bytes);
                    let mut stream = read_tagged_property_stream(
                        &mut reader,
                        &package.summary.versions,
                        &package.names,
                        "Test",
                    )
                    .unwrap();
                    decode_property_stream_values(&bytes, &mut stream, &package).unwrap();
                    if tagged {
                        assert!(!matches!(
                            stream.records[0].value,
                            PropertyValue::Raw { .. }
                        ));
                    } else {
                        assert_eq!(
                            stream.records[0].value,
                            PropertyValue::Raw {
                                reason: RawReason::LegacyContainerElementWithoutTypeInformation
                            }
                        );
                    }
                    assert_eq!(stream.records[1].value, PropertyValue::Int(99));
                    assert_eq!(reader.tell(), bytes.len() as u64);
                }
            }
        }
    }

    #[test]
    fn complete_tags_keep_errors_for_malformed_container_structs() {
        for ue5 in [1012, 1013] {
            let package = versioned_package(&["SetProperty", "StructProperty"], ue5);
            let mut payload = Vec::new();
            push_i32(&mut payload, 0);
            push_i32(&mut payload, 1);
            payload.extend_from_slice(&[0xFF; 24]);
            let error = decode_record_with_package(
                package,
                0,
                vec![PropertyTypeName {
                    name: crate::test_support::name_ref(1, 0),
                    parameters: vec![].into(),
                }],
                PropertyTagFlags(0),
                &payload,
            )
            .unwrap_err();
            assert_eq!(error.kind(), PropertyErrorKind::MalformedData);
        }
    }

    fn type_tree(index: i32, parameters: Vec<PropertyTypeName>) -> PropertyTypeName {
        PropertyTypeName {
            name: crate::test_support::name_ref(index, 0),
            parameters: parameters.into(),
        }
    }

    #[test]
    fn complete_container_elements_decode_core_binary_structs() {
        for ue5 in [1012, 1018] {
            let package = versioned_package(
                &[
                    "SetProperty",
                    "ArrayProperty",
                    "MapProperty",
                    "StructProperty",
                    "IntPoint",
                    "Color",
                    "LinearColor",
                    "/Script/CoreUObject",
                    "IntProperty",
                ],
                ue5,
            );
            let core = |index| type_tree(3, vec![type_tree(index, vec![type_tree(7, vec![])])]);
            let decode = |kind, parameters, payload: &[u8]| {
                decode_record_with_package(
                    package.clone(),
                    kind,
                    parameters,
                    PropertyTagFlags(0),
                    payload,
                )
            };

            // TSet<FIntPoint>: ElementsToRemove, Elements, then 8 bytes per element.
            let mut set = Vec::new();
            for value in [0, 2, 1, -2, 3, 4] {
                push_i32(&mut set, value);
            }
            assert_eq!(
                decode(0, vec![core(4)], &set).unwrap(),
                PropertyValue::Set(vec![
                    PropertyValue::IntPoint(IntPointValue { x: 1, y: -2 }),
                    PropertyValue::IntPoint(IntPointValue { x: 3, y: 4 }),
                ])
            );
            set.pop();
            assert!(decode(0, vec![core(4)], &set).is_err(), "truncated set");

            // TArray<FColor> keeps the B, G, R, A byte order.
            let mut colors = Vec::new();
            push_i32(&mut colors, 1);
            colors.extend_from_slice(&[1, 2, 3, 4]);
            assert_eq!(
                decode(1, vec![core(5)], &colors).unwrap(),
                PropertyValue::Array(vec![PropertyValue::Color(ColorValue {
                    r: 3,
                    g: 2,
                    b: 1,
                    a: 4
                })])
            );

            // TArray<FLinearColor> is four floats per element, never a tagged stream.
            let mut linear = Vec::new();
            push_i32(&mut linear, 2);
            for value in [0.25_f32, 0.5, 0.75, 1.0, -1.0, 2.0, 0.0, 0.5] {
                push_f32(&mut linear, value);
            }
            assert_eq!(
                decode(1, vec![core(6)], &linear).unwrap(),
                PropertyValue::Array(vec![
                    PropertyValue::LinearColor(LinearColorValue {
                        r: 0.25,
                        g: 0.5,
                        b: 0.75,
                        a: 1.0
                    }),
                    PropertyValue::LinearColor(LinearColorValue {
                        r: -1.0,
                        g: 2.0,
                        b: 0.0,
                        a: 0.5
                    }),
                ])
            );

            // TMap<FIntPoint, int32>: the binary key leaves the value aligned.
            let mut map = Vec::new();
            for value in [0, 1, 5, 6, 7] {
                push_i32(&mut map, value);
            }
            assert_eq!(
                decode(2, vec![core(4), type_tree(8, vec![])], &map).unwrap(),
                PropertyValue::Map(vec![MapEntry {
                    key: PropertyValue::IntPoint(IntPointValue { x: 5, y: 6 }),
                    value: PropertyValue::Int(7),
                }])
            );

            // The same short names from another module are not guessed as binary.
            let project = versioned_package(
                &[
                    "SetProperty",
                    "StructProperty",
                    "IntPoint",
                    "/Script/Project",
                    "None",
                ],
                ue5,
            );
            let mut set = Vec::new();
            for value in [0, 1, 1, 2] {
                push_i32(&mut set, value);
            }
            let value = decode_record_with_package(
                project,
                0,
                vec![type_tree(1, vec![type_tree(2, vec![type_tree(3, vec![])])])],
                PropertyTagFlags(0x08),
                &set,
            )
            .unwrap();
            assert!(matches!(value, PropertyValue::Raw { .. }), "{value:?}");
        }
    }

    const UNKNOWN_STRUCT_NAMES: &[&str] = &[
        "None",
        "Values",
        "SetProperty",
        "StructProperty",
        "Mystery",
        "/Script/Project",
        "IntProperty",
        "Next",
        "MapProperty",
        "Holder",
        "IntPoint",
        "/Script/CoreUObject",
        "S_Row",
        "/Game/Data/S_Row",
        "AnimNotifyEvent",
        "/Script/Engine",
    ];

    fn struct_param(name: i32, module: i32) -> crate::test_support::TypeParam {
        use crate::test_support::TypeParam;
        TypeParam {
            type_index: 3,
            parameters: vec![TypeParam {
                type_index: name,
                parameters: vec![TypeParam {
                    type_index: module,
                    parameters: vec![],
                }],
            }],
        }
    }

    fn int_param() -> crate::test_support::TypeParam {
        crate::test_support::TypeParam {
            type_index: 6,
            parameters: vec![],
        }
    }

    /// A stream holding one container property `Values` with `flags`, then `Next = 99`.
    fn container_stream(
        container: crate::test_support::TypeParam,
        flags: u8,
        payload: &[u8],
    ) -> (Package, Vec<u8>) {
        let package = versioned_package(UNKNOWN_STRUCT_NAMES, 1018);
        let mut bytes = Vec::new();
        write_property_tag(&mut bytes, 1, &container, flags, payload);
        crate::test_support::write_int_property_tag(&mut bytes, 7, 6, 99);
        write_property_terminator(&mut bytes, 0);
        (package, bytes)
    }

    #[test]
    fn landscape_guid_maps_decode_tagged_values_under_the_shared_binary_flag() {
        use crate::test_support::TypeParam;
        let map_type = || TypeParam {
            type_index: 8,
            parameters: vec![struct_param(10, 11), struct_param(4, 5)],
        };
        let mut payload = vec![];
        push_i32(&mut payload, 0);
        push_i32(&mut payload, 2);
        for count in [5, 6] {
            for word in [count, 20, 30, 40] {
                push_i32(&mut payload, word);
            }
            payload.extend_from_slice(&tagged_int_struct(count));
        }
        let (mut package, bytes) = container_stream(map_type(), 0x08, &payload);
        package.names[4] = "LandscapeLayerComponentData".into();
        package.names[5] = "/Script/Landscape".into();
        package.names[10] = "Guid".into();
        let stream = decode_unknown_struct_stream(&package, &bytes).unwrap();
        let PropertyValue::Map(entries) = &stream.records[0].value else {
            panic!("map stayed raw")
        };
        for (entry, count) in entries.iter().zip([5, 6]) {
            assert_eq!(
                entry.key,
                PropertyValue::Guid(Guid {
                    a: count,
                    b: 20,
                    c: 30,
                    d: 40
                })
            );
            let PropertyValue::Struct(value) = &entry.value else {
                panic!("missing tagged value")
            };
            assert_eq!(value.records[0].value, PropertyValue::Int(count.into()));
        }
        assert_eq!(entries.len(), 2);
        assert_eq!(stream.records[1].value, PropertyValue::Int(99));
        // Once the formerly unknown first value is reached, failed probes retain
        // the entire original map, including failure in a later key or value.
        for end in 24..payload.len() {
            let (_, bytes) = container_stream(map_type(), 0x08, &payload[..end]);
            let stream = decode_unknown_struct_stream(&package, &bytes).unwrap();
            assert!(
                matches!(stream.records[0].value, PropertyValue::Raw { .. }),
                "{end}"
            );
            assert_eq!(stream.records[1].value, PropertyValue::Int(99));
        }
        package.names[5] = "/Script/Fixture".into();
        let stream = decode_unknown_struct_stream(&package, &bytes).unwrap();
        assert!(matches!(stream.records[0].value, PropertyValue::Raw { .. }));
        assert_eq!(stream.records[1].value, PropertyValue::Int(99));
    }

    #[test]
    fn source_declared_tagged_serializers_preserve_fallback_without_new_export_errors() {
        for (name, module) in [
            ("PostProcessSettings", "/Script/Engine"),
            ("HierarchicalSimplification", "/Script/Engine"),
            ("FontOutlineSettings", "/Script/SlateCore"),
            ("NiagaraVariant", "/Script/Niagara"),
            ("NiagaraTypeDefinition", "/Script/Niagara"),
            ("VMExternalFunctionBindingInfo", "/Script/Niagara"),
            ("LandscapeLayerComponentData", "/Script/Landscape"),
            ("ConstraintInstance", "/Script/Engine"),
        ] {
            for version in [1016, 1017, 1018] {
                let (mut package, bytes) = unknown_struct_set(0x08, &[&[0; 8]]);
                package.summary.versions.ue5 = version;
                package.names[4] = name.into();
                package.names[5] = module.into();
                let stream = decode_unknown_struct_stream(&package, &bytes).unwrap();
                assert!(
                    matches!(&stream.records[0].value,PropertyValue::Set(values) if matches!(&values[0],PropertyValue::Struct(_)))
                );
                assert_eq!(stream.records[1].value, PropertyValue::Int(99));
                for end in 1..8 {
                    let (mut package, bytes) = unknown_struct_set(0x08, &[&[0; 8][..end]]);
                    package.names[4] = name.into();
                    package.names[5] = module.into();
                    let stream = decode_unknown_struct_stream(&package, &bytes).unwrap();
                    assert!(matches!(stream.records[0].value, PropertyValue::Raw { .. }));
                    assert_eq!(stream.records[1].value, PropertyValue::Int(99));
                }
                let params = vec![type_tree(4, vec![type_tree(5, vec![])])];
                let value = decode_record_with_package(
                    package.clone(),
                    3,
                    params.clone(),
                    PropertyTagFlags(0x08),
                    &[0; 8],
                )
                .unwrap();
                assert!(matches!(value, PropertyValue::Struct(_)));
                let malformed = decode_record_with_package(
                    package.clone(),
                    3,
                    params,
                    PropertyTagFlags(0x08),
                    &[0xFF; 8],
                )
                .unwrap();
                assert!(matches!(malformed, PropertyValue::Raw { .. }));
                package.names[5] = "/Script/Fixture".into();
                assert!(matches!(
                    decode_unknown_struct_stream(&package, &bytes)
                        .unwrap()
                        .records[0]
                        .value,
                    PropertyValue::Raw { .. }
                ));
            }
        }
    }

    #[test]
    fn successful_optional_map_keys_keep_later_failures_inside_the_original_opaque_property() {
        use crate::test_support::TypeParam;
        // A binary map formerly skipped at its first unknown native key. Decode that
        // key successfully, then reject the value, a later entry, or the entry count.
        for key in [
            "NiagaraVariableBase",
            "NiagaraTypeDefinition",
            "VMExternalFunctionBindingInfo",
            "ConstraintInstance",
            "NiagaraDataInterfaceGPUParamInfo",
            "PostProcessSettings",
            "Spline",
            "PerPlatformFloat",
            "PerPlatformInt",
            "PerPlatformBool",
            "PerPlatformFrameRate",
            "SkeletalMeshSamplingLODBuiltData",
            "ExpressionInput",
        ] {
            let mut native_key = match key {
                "NiagaraVariableBase" => vec![0; 16],
                "Spline" => vec![0; 49],
                "PerPlatformFloat"
                | "PerPlatformInt"
                | "PerPlatformBool"
                | "SkeletalMeshSamplingLODBuiltData" => vec![0; 12],
                "PerPlatformFrameRate" => vec![0; 16],
                "ExpressionInput" => vec![0; 32],
                "NiagaraDataInterfaceGPUParamInfo" => vec![0; 12],
                _ => vec![0; 8],
            };
            if key == "Spline" {
                native_key[0] = 1;
            }

            let mut payload = vec![];
            push_i32(&mut payload, 0);
            push_i32(&mut payload, 1);
            payload.extend_from_slice(&native_key);
            payload.push(255); // insufficient bytes for an int32 map value
            let (mut package, bytes) = container_stream(
                TypeParam {
                    type_index: 8,
                    parameters: vec![struct_param(4, 5), int_param()],
                },
                0x08,
                &payload,
            );
            package.names[4] = key.into();
            package
                .summary
                .custom_versions
                .push(crate::package::CustomVersion {
                    key: Guid {
                        a: 0x375EC13C,
                        b: 0x06E448FB,
                        c: 0xB50084F0,
                        d: 0x262A717E,
                    },
                    version: 1,
                    friendly_name: None,
                });
            package.names[5] = if matches!(
                key,
                "NiagaraVariableBase" | "NiagaraTypeDefinition" | "VMExternalFunctionBindingInfo"
            ) {
                "/Script/Niagara"
            } else if key == "PerPlatformFrameRate" {
                "/Script/CoreUObject"
            } else if key == "NiagaraDataInterfaceGPUParamInfo" {
                "/Script/NiagaraShader"
            } else {
                "/Script/Engine"
            }
            .into();
            package
                .summary
                .custom_versions
                .push(crate::package::CustomVersion {
                    key: Guid {
                        a: 0xFCF57AFA,
                        b: 0x50764283,
                        c: 0xB9A9E658,
                        d: 0xFFA02D32,
                    },
                    version: 64,
                    friendly_name: None,
                });
            let stream = decode_unknown_struct_stream(&package, &bytes).unwrap();
            assert!(
                matches!(stream.records[0].value, PropertyValue::Raw { .. }),
                "{key}"
            );
            assert_eq!(stream.records[1].value, PropertyValue::Int(99));

            // Removal keys are native too; the following count can be truncated.
            let mut payload = vec![];
            push_i32(&mut payload, 1);
            payload.extend_from_slice(&native_key);
            payload.push(255);
            let (_, bytes) = container_stream(
                TypeParam {
                    type_index: 8,
                    parameters: vec![struct_param(4, 5), int_param()],
                },
                0x08,
                &payload,
            );
            let stream = decode_unknown_struct_stream(&package, &bytes).unwrap();
            assert!(matches!(stream.records[0].value, PropertyValue::Raw { .. }));
            assert_eq!(stream.records[1].value, PropertyValue::Int(99));
        }
        let (mut package, _) = unknown_struct_set(0x08, &[]);
        package.names[4] = "NiagaraVariableBase".into();
        package.names[5] = "/Script/Niagara".into();
        package
            .summary
            .custom_versions
            .push(crate::package::CustomVersion {
                key: Guid {
                    a: 0xFCF57AFA,
                    b: 0x50764283,
                    c: 0xB9A9E658,
                    d: 0xFFA02D32,
                },
                version: 64,
                friendly_name: None,
            });
        let mut payload = vec![];
        push_i32(&mut payload, 0);
        push_i32(&mut payload, 2);
        push_i32(&mut payload, 7);
        payload.extend([0; 16]);
        payload.push(255);
        let (_, bytes) = container_stream(
            TypeParam {
                type_index: 8,
                parameters: vec![int_param(), struct_param(4, 5)],
            },
            0x08,
            &payload,
        );
        let stream = decode_unknown_struct_stream(&package, &bytes).unwrap();
        assert!(matches!(stream.records[0].value, PropertyValue::Raw { .. }));
        assert_eq!(stream.records[1].value, PropertyValue::Int(99));
        let mut payload = vec![];
        push_i32(&mut payload, 1);
        payload.extend([0; 16]);
        payload.push(255);
        let (_, bytes) = container_stream(
            TypeParam {
                type_index: 2,
                parameters: vec![struct_param(4, 5)],
            },
            0x08,
            &payload,
        );
        let stream = decode_unknown_struct_stream(&package, &bytes).unwrap();
        assert!(matches!(stream.records[0].value, PropertyValue::Raw { .. }));
        assert_eq!(stream.records[1].value, PropertyValue::Int(99));
        // Failure before reaching a new layout preserves the previous hard error.
        let (mut package, bytes) = container_stream(
            TypeParam {
                type_index: 8,
                parameters: vec![int_param(), struct_param(4, 5)],
            },
            0x08,
            &[0, 0, 0, 0, 1, 0, 0, 0, 255],
        );
        package.names[4] = "PostProcessSettings".into();
        package.names[5] = "/Script/Engine".into();
        assert!(decode_unknown_struct_stream(&package, &bytes).is_err());
    }

    #[test]
    fn ue5_niagara_recipe_cannot_claim_another_modules_struct_with_the_same_name() {
        let (mut package, bytes) = unknown_struct_set(0x08, &[&[0; 20]]);
        package.names[4] = "NiagaraVariable".into();
        package.names[5] = "/Script/Fixture".into();
        package
            .summary
            .custom_versions
            .push(crate::package::CustomVersion {
                key: Guid {
                    a: 0xFCF57AFA,
                    b: 0x50764283,
                    c: 0xB9A9E658,
                    d: 0xFFA02D32,
                },
                version: 64,
                friendly_name: None,
            });
        let stream = decode_unknown_struct_stream(&package, &bytes).unwrap();
        assert!(matches!(stream.records[0].value, PropertyValue::Raw { .. }));
        assert_eq!(stream.records[1].value, PropertyValue::Int(99));
    }

    #[test]
    fn ue5_niagara_container_rejection_keeps_the_preexisting_tagged_or_opaque_result() {
        for version in [63, 64] {
            for flags in [0, 0x08] {
                let (mut package, bytes) = unknown_struct_set(flags, &[&[0; 8]]);
                package.names[4] = "NiagaraVariable".into();
                package.names[5] = "/Script/Niagara".into();
                package
                    .summary
                    .custom_versions
                    .push(crate::package::CustomVersion {
                        key: Guid {
                            a: 0xFCF57AFA,
                            b: 0x50764283,
                            c: 0xB9A9E658,
                            d: 0xFFA02D32,
                        },
                        version,
                        friendly_name: None,
                    });
                let stream = decode_unknown_struct_stream(&package, &bytes).unwrap();
                assert_eq!(stream.records[1].value, PropertyValue::Int(99));
                if flags == 0 {
                    assert!(matches!(stream.records[0].value, PropertyValue::Set(_)));
                } else {
                    assert!(matches!(stream.records[0].value, PropertyValue::Raw { .. }));
                }
            }
        }
    }

    /// `TSet<Mystery>` with the given elements and container tag flags.
    fn unknown_struct_set(flags: u8, elements: &[&[u8]]) -> (Package, Vec<u8>) {
        let mut payload = Vec::new();
        push_i32(&mut payload, 0);
        push_i32(&mut payload, i32::try_from(elements.len()).unwrap());
        for element in elements {
            payload.extend_from_slice(element);
        }
        container_stream(
            crate::test_support::TypeParam {
                type_index: 2,
                parameters: vec![struct_param(4, 5)],
            },
            flags,
            &payload,
        )
    }

    fn tagged_int_struct(value: i32) -> Vec<u8> {
        let mut element = Vec::new();
        crate::test_support::write_int_property_tag(&mut element, 7, 6, value);
        write_property_terminator(&mut element, 0);
        element
    }

    fn decode_unknown_struct_stream(
        package: &Package,
        bytes: &[u8],
    ) -> Result<PropertyStream, PropertyError> {
        let mut reader = Reader::new(bytes);
        let mut stream = read_tagged_property_stream(
            &mut reader,
            &package.summary.versions,
            &package.names,
            "Test",
        )?;
        decode_property_stream_values(bytes, &mut stream, package)?;
        Ok(stream)
    }

    fn assert_skipped(stream: &PropertyStream) {
        let PropertyValue::Raw { reason } = &stream.records[0].value else {
            panic!(
                "expected a skipped property, got {:?}",
                stream.records[0].value
            );
        };
        let RawReason::DecoderRejected(reason) = reason else {
            panic!("expected decoder rejection");
        };
        assert!(reason.starts_with("skipped: struct "), "{reason}");
        assert_eq!(stream.records[1].value, PropertyValue::Int(99));
    }

    #[test]
    fn complete_tags_skip_native_container_structs_without_guessing() {
        // Native bytes that fail as a tagged stream.
        let (package, bytes) = unknown_struct_set(0x08, &[&[0xFF; 24]]);
        assert_skipped(&decode_unknown_struct_stream(&package, &bytes).expect("export survives"));

        // A native int64 equal to the `None` name index is also a valid empty tagged struct.
        // Only the container's binary-or-native flag tells the two apart.
        let native_none = 0_i64.to_le_bytes();
        let (package, bytes) = unknown_struct_set(0x08, &[&native_none]);
        assert_skipped(&decode_unknown_struct_stream(&package, &bytes).expect("export survives"));
        let (package, bytes) = unknown_struct_set(0x00, &[&native_none]);
        let stream = decode_unknown_struct_stream(&package, &bytes).expect("tagged evidence");
        assert!(
            matches!(&stream.records[0].value, PropertyValue::Set(values)
                if matches!(values.as_slice(), [PropertyValue::Struct(inner)] if inner.records.is_empty())),
            "{:?}",
            stream.records[0].value
        );

        // Several native elements: the whole property is skipped, the stream stays aligned.
        let (package, bytes) = unknown_struct_set(0x08, &[&native_none, &7_i64.to_le_bytes()]);
        assert_skipped(&decode_unknown_struct_stream(&package, &bytes).expect("export survives"));
    }

    #[test]
    fn complete_tags_decode_unknown_container_structs_only_with_tagged_evidence() {
        let (first, second) = (tagged_int_struct(5), tagged_int_struct(6));
        let (package, bytes) = unknown_struct_set(0x00, &[&first, &second]);
        let stream = decode_unknown_struct_stream(&package, &bytes).expect("tagged elements");
        let PropertyValue::Set(values) = &stream.records[0].value else {
            panic!("expected a set, got {:?}", stream.records[0].value);
        };
        let ints: Vec<_> = values
            .iter()
            .map(|value| match value {
                PropertyValue::Struct(inner) => inner.records[0].value.clone(),
                other => panic!("expected a tagged struct, got {other:?}"),
            })
            .collect();
        assert_eq!(ints, vec![PropertyValue::Int(5), PropertyValue::Int(6)]);
        assert_eq!(stream.records[1].value, PropertyValue::Int(99));

        // With tagged evidence, bytes that are not a tagged stream are malformed data.
        let (package, bytes) = unknown_struct_set(0x00, &[&[0xFF; 24]]);
        assert!(decode_unknown_struct_stream(&package, &bytes).is_err());

        // A source-checked native struct whose Serialize falls back to tagged data decodes
        // under the binary-or-native flag; the same short name in another module does not.
        let set_of = |name: i32, module: i32| crate::test_support::TypeParam {
            type_index: 2,
            parameters: vec![struct_param(name, module)],
        };
        let mut payload = Vec::new();
        push_i32(&mut payload, 0);
        push_i32(&mut payload, 1);
        payload.extend_from_slice(&tagged_int_struct(5));
        let (package, bytes) = container_stream(set_of(14, 15), 0x08, &payload);
        let stream = decode_unknown_struct_stream(&package, &bytes).expect("tagged fallback");
        assert!(
            matches!(&stream.records[0].value, PropertyValue::Set(values)
                if matches!(values.as_slice(), [PropertyValue::Struct(_)])),
            "{:?}",
            stream.records[0].value
        );
        let (package, bytes) = container_stream(set_of(14, 5), 0x08, &payload);
        assert_skipped(&decode_unknown_struct_stream(&package, &bytes).expect("export survives"));
    }

    #[test]
    fn complete_map_tags_gate_unknown_keys_and_values_on_the_shared_flag() {
        use crate::test_support::TypeParam;
        let map = |key: TypeParam, value: TypeParam| TypeParam {
            type_index: 8,
            parameters: vec![key, value],
        };
        let entries = |pairs: &[(&[u8], &[u8])]| {
            let mut payload = Vec::new();
            push_i32(&mut payload, 0);
            push_i32(&mut payload, i32::try_from(pairs.len()).unwrap());
            for (key, value) in pairs {
                payload.extend_from_slice(key);
                payload.extend_from_slice(value);
            }
            payload
        };
        let decode = |container: TypeParam, flags: u8, payload: &[u8]| {
            let (package, bytes) = container_stream(container, flags, payload);
            decode_unknown_struct_stream(&package, &bytes).expect("export survives")
        };
        let native = 0_i64.to_le_bytes();
        let seven = 7_i32.to_le_bytes();

        // TMap<Mystery, int32>: a set flag can only come from the struct key.
        assert_skipped(&decode(
            map(struct_param(4, 5), int_param()),
            0x08,
            &entries(&[(&native, &seven), (&native, &seven)]),
        ));

        // TMap<FIntPoint, Mystery>: the binary key sets the flag, so the value is unproven.
        let point = [1_i32.to_le_bytes(), 2_i32.to_le_bytes()].concat();
        let value = tagged_int_struct(5);
        assert_skipped(&decode(
            map(struct_param(10, 11), struct_param(4, 5)),
            0x08,
            &entries(&[(&point, &value)]),
        ));

        // A user-defined struct is always tagged, even next to a binary key.
        let stream = decode(
            map(struct_param(10, 11), struct_param(12, 13)),
            0x08,
            &entries(&[(&point, &value)]),
        );
        let PropertyValue::Map(decoded) = &stream.records[0].value else {
            panic!("expected a map, got {:?}", stream.records[0].value);
        };
        assert_eq!(
            decoded[0].key,
            PropertyValue::IntPoint(IntPointValue { x: 1, y: 2 })
        );
        assert!(matches!(&decoded[0].value, PropertyValue::Struct(inner)
            if inner.records[0].value == PropertyValue::Int(5)));

        // TMap<int32, Mystery> without the flag: every value is a tagged stream.
        let (five, six) = (tagged_int_struct(5), tagged_int_struct(6));
        let stream = decode(
            map(int_param(), struct_param(4, 5)),
            0x00,
            &entries(&[(&seven, &five), (&seven, &six)]),
        );
        assert!(
            matches!(&stream.records[0].value, PropertyValue::Map(entries) if entries.len() == 2),
            "{:?}",
            stream.records[0].value
        );
        assert_eq!(stream.records[1].value, PropertyValue::Int(99));
    }

    #[test]
    fn native_container_struct_inside_a_tagged_struct_skips_only_the_inner_property() {
        use crate::test_support::TypeParam;
        // A tagged struct holding a binary-flagged container of a natively serialized struct.
        // Only the container is skipped; the struct and the outer stream survive.
        let (package, inner) = unknown_struct_set(0x08, &[&[0xFF; 24]]);
        let mut bytes = Vec::new();
        write_property_tag(
            &mut bytes,
            9,
            &TypeParam {
                type_index: 3,
                parameters: vec![TypeParam {
                    type_index: 9,
                    parameters: vec![TypeParam {
                        type_index: 5,
                        parameters: vec![],
                    }],
                }],
            },
            0,
            &inner,
        );
        write_property_terminator(&mut bytes, 0);
        let stream = decode_unknown_struct_stream(&package, &bytes).expect("export survives");
        let PropertyValue::Struct(holder) = &stream.records[0].value else {
            panic!(
                "expected the holder struct, got {:?}",
                stream.records[0].value
            );
        };
        assert!(matches!(holder.records[0].value, PropertyValue::Raw { .. }));
        assert_eq!(holder.records[1].value, PropertyValue::Int(99));
    }

    #[test]
    fn legacy_native_features_keep_their_existing_version_messages() {
        for ue5 in [0, 1009, 1011] {
            for (name, message) in [
                ("InstancedStruct", "InstancedStruct"),
                ("InstancedPropertyBag", "property bags"),
                ("EdGraphPinType", "pin type"),
                ("MovieSceneFloatChannel", "native numeric channels"),
            ] {
                let package = versioned_package(&["StructProperty", name], ue5);
                let value = decode_record_with_package(
                    package,
                    0,
                    vec![PropertyTypeName {
                        name: crate::test_support::name_ref(1, 0),
                        parameters: vec![].into(),
                    }],
                    PropertyTagFlags(0),
                    &[],
                )
                .unwrap();
                let PropertyValue::Raw { reason } = value else {
                    panic!("expected version coverage gap for {name}");
                };
                let RawReason::FeatureUnavailableForEngineVersion(detail) = reason else {
                    panic!("expected version coverage gap");
                };
                assert!(detail.contains(message), "{detail}");
            }
        }
    }

    #[test]
    fn legacy_bool_byte_and_enum_payloads_share_the_existing_codecs() {
        use crate::test_support::write_legacy_property_tag;
        for ue5 in [0, 1009, 1011] {
            let package = versioned_package(
                &[
                    "None",
                    "Value",
                    "BoolProperty",
                    "ByteProperty",
                    "EnumProperty",
                    "ExampleEnum",
                    "Choice",
                ],
                ue5,
            );
            let mut bytes = Vec::new();
            for value in [0, 1] {
                let mut extras = vec![value];
                extras.extend_from_slice(&legacy_extras(&[], false, ue5));
                write_legacy_property_tag(&mut bytes, 1, 2, &extras, &[]);
            }
            write_legacy_property_tag(&mut bytes, 1, 3, &legacy_extras(&[0], false, ue5), &[7]);
            let mut enum_value = Vec::new();
            push_i32(&mut enum_value, 6);
            push_i32(&mut enum_value, 0);
            for kind in [3, 4] {
                write_legacy_property_tag(
                    &mut bytes,
                    1,
                    kind,
                    &legacy_extras(&[5], false, ue5),
                    &enum_value,
                );
            }
            write_property_terminator(&mut bytes, 0);
            let mut stream = read_tagged_property_stream(
                &mut Reader::new(&bytes),
                &package.summary.versions,
                &package.names,
                "Test",
            )
            .unwrap();
            decode_property_stream_values(&bytes, &mut stream, &package).unwrap();
            let values: Vec<_> = stream
                .records
                .into_iter()
                .map(|record| record.value)
                .collect();
            assert_eq!(
                values,
                vec![
                    PropertyValue::Bool(false),
                    PropertyValue::Bool(true),
                    PropertyValue::UInt(7),
                    PropertyValue::Enum(crate::test_support::name_ref(6, 0)),
                    PropertyValue::Enum(crate::test_support::name_ref(6, 0)),
                ]
            );
        }
    }

    #[test]
    fn legacy_text_dev_notes_follow_the_custom_version_and_editor_filter() {
        use crate::test_support::text_version;
        use crate::version::PackageFlags;
        for ue5 in [0, 1009] {
            for version in [259, 260, 261] {
                for filtered in [false, true] {
                    let mut package = versioned_package(&["TextProperty"], ue5);
                    let flags = if filtered {
                        PackageFlags::FILTER_EDITOR_ONLY
                    } else {
                        0
                    };
                    text_version(&mut package, Some(version), flags);
                    let notes = version >= 260 && !filtered;
                    let mut payload = vec![0, 0, 0, 0, 0];
                    for value in ["Fixture", "Greeting", "Hello"] {
                        push_fstring(&mut payload, value);
                    }
                    if notes {
                        push_fstring(&mut payload, "Context");
                    }
                    let value = decode_record_with_package(
                        package.clone(),
                        0,
                        vec![],
                        PropertyTagFlags(0),
                        &payload,
                    )
                    .unwrap();
                    assert_eq!(
                        value,
                        PropertyValue::Text(Box::new(TextValue {
                            source: "Hello".into(),
                            history: TextHistory::Base {
                                namespace: "Fixture".into(),
                                key: "Greeting".into(),
                                dev_notes: if notes {
                                    "Context".into()
                                } else {
                                    String::new()
                                },
                            },
                        }))
                    );
                    payload.pop();
                    assert!(matches!(
                        decode_record_with_package(
                            package,
                            0,
                            vec![],
                            PropertyTagFlags(0),
                            &payload,
                        )
                        .unwrap(),
                        PropertyValue::Raw { reason } if matches!(reason, RawReason::LegacyDecoderRejected(_))
                    ));
                }
            }
        }
    }

    #[test]
    fn unsupported_histories_in_text_containers_keep_a_specific_raw_reason() {
        for ue5 in [0, 1009, 1011, 1012] {
            let package = versioned_package(&["ArrayProperty", "TextProperty"], ue5);
            let mut payload = vec![];
            push_i32(&mut payload, 2);
            payload.extend_from_slice(&[0, 0, 0, 0, 12]);
            let value = decode_record_with_package(
                package,
                0,
                vec![PropertyTypeName {
                    name: crate::test_support::name_ref(1, 0),
                    parameters: vec![].into(),
                }],
                PropertyTagFlags(0),
                &payload,
            )
            .unwrap();
            assert_eq!(
                value,
                PropertyValue::Raw {
                    reason: RawReason::UnsupportedTextHistory(12)
                }
            );
        }
    }

    #[test]
    fn boolean_containers_consume_value_bytes_and_reject_truncation() {
        let boolean = PropertyTypeName {
            name: crate::test_support::name_ref(1, 0),
            parameters: vec![].into(),
        };
        for (kind, prefix, params, expected) in [
            (
                "ArrayProperty",
                vec![3],
                vec![boolean.clone()],
                PropertyValue::Array(vec![
                    PropertyValue::Bool(false),
                    PropertyValue::Bool(true),
                    PropertyValue::Bool(true),
                ]),
            ),
            (
                "SetProperty",
                vec![0, 3],
                vec![boolean.clone()],
                PropertyValue::Set(vec![
                    PropertyValue::Bool(false),
                    PropertyValue::Bool(true),
                    PropertyValue::Bool(true),
                ]),
            ),
            (
                "MapProperty",
                vec![-1, 1],
                vec![boolean.clone(), boolean.clone()],
                PropertyValue::Map(vec![MapEntry {
                    key: PropertyValue::Bool(false),
                    value: PropertyValue::Bool(true),
                }]),
            ),
        ] {
            let mut payload = Vec::new();
            for count in prefix {
                push_i32(&mut payload, count);
            }
            payload.extend(if kind == "MapProperty" {
                &[0, 1][..]
            } else {
                &[0, 1, 255][..]
            });
            let names = vec![kind.into(), "BoolProperty".into()];
            assert_eq!(
                decode_record(
                    names.clone(),
                    0,
                    params.clone(),
                    PropertyTagFlags(0),
                    &payload
                ),
                expected,
                "{kind}"
            );
            payload.pop();
            assert!(
                decode_record_result(names, 0, params, PropertyTagFlags(0), &payload).is_err(),
                "{kind}"
            );
        }
        let oversized = i32::MAX.to_le_bytes();
        assert!(
            decode_record_result(
                vec!["ArrayProperty".into(), "BoolProperty".into()],
                0,
                vec![boolean],
                PropertyTagFlags(0),
                &oversized
            )
            .is_err()
        );
    }

    #[test]
    fn decodes_enum_payload_as_name_literal() {
        let names = vec!["None".into(), "EnumProperty".into(), "MyEnum::Alpha".into()];
        let mut payload = Vec::new();
        push_i32(&mut payload, 2);
        push_i32(&mut payload, 0);

        let package = test_package(names.clone());
        let value = decode_record(names, 1, Vec::new(), PropertyTagFlags(0), &payload);
        let PropertyValue::Enum(name) = value else {
            panic!("expected enum, got {value:?}");
        };
        assert_eq!(package.resolve_name(name), Some("MyEnum::Alpha".to_owned()));
    }

    #[test]
    fn decodes_scalar_property_matrix() {
        let cases: Vec<(&str, Vec<u8>, PropertyValue)> = vec![
            (
                "Int8Property",
                (-7_i8).to_le_bytes().to_vec(),
                PropertyValue::Int(-7),
            ),
            (
                "Int16Property",
                (-1234_i16).to_le_bytes().to_vec(),
                PropertyValue::Int(-1234),
            ),
            (
                "Int64Property",
                (-9_876_543_210_i64).to_le_bytes().to_vec(),
                PropertyValue::Int(-9_876_543_210),
            ),
            (
                "UInt8Property",
                250_u8.to_le_bytes().to_vec(),
                PropertyValue::UInt(250),
            ),
            (
                "UInt16Property",
                60_000_u16.to_le_bytes().to_vec(),
                PropertyValue::UInt(60_000),
            ),
            (
                "UInt32Property",
                3_000_000_000_u32.to_le_bytes().to_vec(),
                PropertyValue::UInt(3_000_000_000),
            ),
            (
                "UInt64Property",
                9_000_000_000_u64.to_le_bytes().to_vec(),
                PropertyValue::UInt(9_000_000_000),
            ),
            (
                "FloatProperty",
                1.25_f32.to_le_bytes().to_vec(),
                PropertyValue::Float(1.25),
            ),
            (
                "DoubleProperty",
                (-2.5_f64).to_le_bytes().to_vec(),
                PropertyValue::Double(-2.5),
            ),
        ];

        for (type_name, payload, expected) in cases {
            assert_eq!(
                decode_record(
                    vec![type_name.into()],
                    0,
                    Vec::new(),
                    PropertyTagFlags(0),
                    &payload,
                ),
                expected,
                "{type_name}",
            );
        }

        assert_eq!(
            decode_record(
                vec!["BoolProperty".into()],
                0,
                Vec::new(),
                PropertyTagFlags(0x10),
                &[],
            ),
            PropertyValue::Bool(true)
        );
        assert_eq!(
            decode_record(
                vec!["BoolProperty".into()],
                0,
                Vec::new(),
                PropertyTagFlags(0),
                &[],
            ),
            PropertyValue::Bool(false)
        );

        let mut name_payload = Vec::new();
        push_i32(&mut name_payload, 1);
        push_i32(&mut name_payload, 2);
        assert_eq!(
            decode_record(
                vec!["NameProperty".into(), "Value".into()],
                0,
                Vec::new(),
                PropertyTagFlags(0),
                &name_payload,
            ),
            PropertyValue::Name(crate::test_support::name_ref(1, 2))
        );

        let mut string_payload = Vec::new();
        push_fstring(&mut string_payload, "hello");
        assert_eq!(
            decode_record(
                vec!["StrProperty".into()],
                0,
                Vec::new(),
                PropertyTagFlags(0),
                &string_payload,
            ),
            PropertyValue::String("hello".into())
        );

        for type_name in ["ObjectProperty", "ClassProperty", "InterfaceProperty"] {
            assert_eq!(
                decode_record(
                    vec![type_name.into()],
                    0,
                    Vec::new(),
                    PropertyTagFlags(0),
                    &(-3_i32).to_le_bytes(),
                ),
                PropertyValue::ObjectRef(PackageIndex::from_raw(-3)),
                "{type_name}",
            );
        }
    }

    #[test]
    fn decodes_weak_object_payload_as_package_index() {
        let names = vec!["WeakObjectProperty".into()];
        let payload = (-2_i32).to_le_bytes();

        let value = decode_record(names, 0, Vec::new(), PropertyTagFlags(0), &payload);

        assert_eq!(value, PropertyValue::ObjectRef(PackageIndex::from_raw(-2)));
    }

    #[test]
    fn decodes_lazy_object_payload_as_guid() {
        let names = vec!["LazyObjectProperty".into()];
        let mut payload = Vec::new();
        for value in [1_u32, 2, 3, 4] {
            payload.extend_from_slice(&value.to_le_bytes());
        }

        let value = decode_record(names, 0, Vec::new(), PropertyTagFlags(0), &payload);

        assert_eq!(
            value,
            PropertyValue::Guid(crate::archive::Guid {
                a: 1,
                b: 2,
                c: 3,
                d: 4
            })
        );
    }

    #[test]
    fn decodes_empty_text_payload() {
        let names = vec!["TextProperty".into()];
        let payload = [0, 0, 0, 0, 0xFF, 0, 0, 0, 0];
        let value = decode_record(names, 0, Vec::new(), PropertyTagFlags(0), &payload);
        assert_eq!(
            value,
            PropertyValue::Text(Box::new(TextValue {
                source: String::new(),
                history: TextHistory::None,
            }))
        );
    }

    #[test]
    fn decodes_keyed_text_payload() {
        let names = vec!["TextProperty".into()];
        let mut payload = Vec::new();
        push_i32(&mut payload, 0); // flags
        payload.push(0); // Base history
        push_fstring(&mut payload, ""); // namespace
        push_fstring(&mut payload, "deadbeef");
        push_fstring(&mut payload, "Hello");

        let value = decode_record(names, 0, Vec::new(), PropertyTagFlags(0), &payload);
        assert_eq!(
            value,
            PropertyValue::Text(Box::new(TextValue {
                source: "Hello".to_owned(),
                history: TextHistory::Base {
                    namespace: String::new(),
                    key: "deadbeef".to_owned(),
                    dev_notes: String::new(),
                },
            }))
        );
    }

    #[test]
    fn keyed_text_dev_notes_follow_custom_version_and_editor_filter() {
        use crate::test_support::text_version;
        use crate::version::PackageFlags;
        for (version, flags, notes) in [
            (None, 0, None),
            (Some(259), 0, None),
            (Some(260), 0, Some("Translator: greeting, not a command")),
            (Some(261), 0, Some("")),
            (Some(260), PackageFlags::FILTER_EDITOR_ONLY, None),
            (
                Some(260),
                PackageFlags::FILTER_EDITOR_ONLY | PackageFlags::COOKED,
                None,
            ),
        ] {
            let mut package = test_package(vec!["TextProperty".into()]);
            text_version(&mut package, version, flags);
            let mut payload = vec![0, 0, 0, 0, 0];
            for value in ["Fixture", "Greeting", "Hello"] {
                push_fstring(&mut payload, value);
            }
            if let Some(notes) = notes {
                if notes.is_empty() {
                    push_i32(&mut payload, 0);
                } else {
                    push_fstring(&mut payload, notes);
                }
            }
            let decode = |bytes: &[u8]| {
                decode_record_with_package(
                    package.clone(),
                    0,
                    Vec::new(),
                    PropertyTagFlags(0),
                    bytes,
                )
            };
            assert_eq!(
                decode(&payload).unwrap(),
                PropertyValue::Text(Box::new(TextValue {
                    source: "Hello".into(),
                    history: TextHistory::Base {
                        namespace: "Fixture".into(),
                        key: "Greeting".into(),
                        dev_notes: notes.unwrap_or_default().into()
                    },
                }))
            );
            // A valid text must consume exactly the versioned payload.
            let mut trailing = payload.clone();
            trailing.extend_from_slice(&0_i32.to_le_bytes());
            assert!(matches!(
                decode(&trailing).unwrap(),
                PropertyValue::Raw { .. }
            ));
            if notes.is_some() {
                assert!(decode(&payload[..payload.len() - 1]).is_err());
            }
        }
        let mut package = test_package(vec!["TextProperty".into()]);
        text_version(&mut package, Some(260), 0);
        let mut payload = vec![0, 0, 0, 0, 0];
        for value in ["Fixture", "Key", "Hello"] {
            push_fstring(&mut payload, value);
        }
        assert!(
            decode_record_with_package(package, 0, Vec::new(), PropertyTagFlags(0), &payload)
                .is_err()
        );
    }

    #[test]
    fn decodes_string_table_text_payload() {
        let names = vec![
            "TextProperty".into(),
            "/Game/Fixture/Text/ST_Game.ST_Game".into(),
        ];
        let mut payload = Vec::new();
        push_i32(&mut payload, 0); // flags
        payload.push(11); // StringTableEntry history
        push_i32(&mut payload, 1); // table ID name index
        push_i32(&mut payload, 0); // table ID name number
        push_fstring(&mut payload, "PromptContinue");

        let value = decode_record(names, 0, Vec::new(), PropertyTagFlags(0), &payload);
        assert_eq!(
            value,
            PropertyValue::Text(Box::new(TextValue {
                source: String::new(),
                history: TextHistory::StringTableEntry {
                    table_id: "/Game/Fixture/Text/ST_Game.ST_Game".to_owned(),
                    key: "PromptContinue".to_owned(),
                },
            }))
        );
    }

    #[test]
    fn decodes_name_array_payload() {
        let names = vec![
            "ArrayProperty".into(),
            "NameProperty".into(),
            "Alpha".into(),
            "Beta".into(),
        ];
        let mut payload = Vec::new();
        push_i32(&mut payload, 2);
        push_i32(&mut payload, 2);
        push_i32(&mut payload, 0);
        push_i32(&mut payload, 3);
        push_i32(&mut payload, 0);

        let value = decode_record(
            names,
            0,
            vec![PropertyTypeName {
                name: crate::test_support::name_ref(1, 0),
                parameters: Vec::new().into(),
            }],
            PropertyTagFlags(0),
            &payload,
        );
        let PropertyValue::Array(values) = value else {
            panic!("expected array, got {value:?}");
        };
        assert_eq!(values.len(), 2);
    }

    #[test]
    fn decodes_native_frame_number_array_payload() {
        let names = vec![
            "ArrayProperty".into(),
            "StructProperty".into(),
            "FrameNumber".into(),
        ];
        let mut payload = Vec::new();
        push_i32(&mut payload, 3);
        for frame in [0, 48_000, 96_000] {
            push_i32(&mut payload, frame);
        }

        let value = decode_record(
            names,
            0,
            vec![PropertyTypeName {
                name: crate::test_support::name_ref(1, 0),
                parameters: vec![PropertyTypeName {
                    name: crate::test_support::name_ref(2, 0),
                    parameters: Vec::new().into(),
                }]
                .into(),
            }],
            PropertyTagFlags(0x08),
            &payload,
        );

        assert_eq!(
            value,
            PropertyValue::Array(vec![
                PropertyValue::Int(0),
                PropertyValue::Int(48_000),
                PropertyValue::Int(96_000),
            ])
        );
    }

    #[test]
    fn consumes_native_rich_curve_key_array_elements_without_desynchronizing() {
        let names = vec![
            "ArrayProperty".into(),
            "StructProperty".into(),
            "RichCurveKey".into(),
        ];
        let mut payload = Vec::new();
        push_i32(&mut payload, 1);
        payload.extend_from_slice(&[1, 2, 3]);
        for value in [4.0_f32, 5.0, 6.0, 7.0, 8.0, 9.0] {
            push_f32(&mut payload, value);
        }

        let value = decode_record(
            names,
            0,
            vec![PropertyTypeName {
                name: crate::test_support::name_ref(1, 0),
                parameters: vec![PropertyTypeName {
                    name: crate::test_support::name_ref(2, 0),
                    parameters: Vec::new().into(),
                }]
                .into(),
            }],
            PropertyTagFlags(0x08),
            &payload,
        );

        let PropertyValue::Array(values) = value else {
            panic!("array");
        };
        let PropertyValue::NativeStruct { fields } = &values[0] else {
            panic!("native key");
        };
        assert_eq!(fields.len(), 9);
        assert_eq!(fields[3].name, "Time");
        assert_eq!(fields[3].value, PropertyValue::Float(4.0));
        assert_eq!(fields[8].value, PropertyValue::Float(9.0));
    }

    #[test]
    fn rejects_absurd_array_count_before_allocating_values() {
        let names = vec!["Value".into(), "ArrayProperty".into(), "IntProperty".into()];
        let payload = i32::MAX.to_le_bytes();

        let error = decode_record_result(
            names,
            1,
            vec![PropertyTypeName {
                name: crate::test_support::name_ref(2, 0),
                parameters: Vec::new().into(),
            }],
            PropertyTagFlags(0),
            &payload,
        )
        .expect_err("absurd array count should fail");

        assert_eq!(error.kind(), PropertyErrorKind::MalformedData);
        assert_eq!(error.path(), "Property.Value.Count");
        assert!(error.detail().contains("exceeds element limit"));
    }

    #[test]
    fn decodes_nested_struct_and_binary_vector_payloads() {
        let mut struct_bytes = Vec::new();
        let int_payload = 7_i32.to_le_bytes();
        write_property_tag(
            &mut struct_bytes,
            1,
            &TypeParam {
                type_index: 2,
                parameters: Vec::new(),
            },
            0,
            &int_payload,
        );
        let mut vector_payload = Vec::new();
        push_f64(&mut vector_payload, 1.0);
        push_f64(&mut vector_payload, 2.0);
        push_f64(&mut vector_payload, 3.0);
        write_property_tag(
            &mut struct_bytes,
            3,
            &TypeParam {
                type_index: 4,
                parameters: vec![TypeParam {
                    type_index: 5,
                    parameters: Vec::new(),
                }],
            },
            0x08, // binary/native
            &vector_payload,
        );
        write_property_terminator(&mut struct_bytes, 0);

        let stream = decode_stream(&struct_bytes);
        assert_eq!(stream.records.len(), 2);
        assert_eq!(stream.records[0].value, PropertyValue::Int(7));
        assert_eq!(
            stream.records[1].value,
            PropertyValue::Vector(VectorValue {
                x: 1.0,
                y: 2.0,
                z: 3.0,
            })
        );
    }

    #[test]
    fn rejects_overly_deep_nested_struct_values() {
        fn nested_struct_payload(depth: usize) -> Vec<u8> {
            let mut bytes = Vec::new();
            if depth > 0 {
                let child = nested_struct_payload(depth - 1);
                write_property_tag(
                    &mut bytes,
                    3,
                    &TypeParam {
                        type_index: 4,
                        parameters: Vec::new(),
                    },
                    0,
                    &child,
                );
            }
            write_property_terminator(&mut bytes, 0);
            bytes
        }

        let bytes = nested_struct_payload(MAX_PROPERTY_DECODE_DEPTH + 1);
        let names = vec![
            "None".into(),
            "NestedInt".into(),
            "IntProperty".into(),
            "NestedStruct".into(),
            "StructProperty".into(),
        ];
        let mut reader = Reader::new(&bytes);
        let mut stream =
            read_tagged_property_stream(&mut reader, &ue5_versions(), &names, "Test.Struct")
                .expect("parse struct stream");
        let package = test_package(names);

        let error = decode_property_stream_values(&bytes, &mut stream, &package)
            .expect_err("depth limit should reject nested struct values");

        assert_eq!(
            error.kind(),
            crate::property::PropertyErrorKind::MalformedData
        );
        assert!(error.detail().contains("depth limit"));
    }

    #[test]
    fn reports_raw_when_enum_payload_has_trailing_bytes() {
        let names = vec!["EnumProperty".into(), "MyEnum::Alpha".into()];
        let mut payload = Vec::new();
        push_i32(&mut payload, 1);
        push_i32(&mut payload, 0);
        payload.push(0xFF);

        let value = decode_record(names, 0, Vec::new(), PropertyTagFlags(0), &payload);
        assert!(matches!(
            value,
            PropertyValue::Raw { reason } if matches!(reason, RawReason::DecoderRejected(_))
        ));
    }

    #[test]
    fn decodes_enum_backed_byte_property_as_name() {
        // An enum-backed ByteProperty serializes its value as an 8-byte FName.
        let names = vec!["ByteProperty".into(), "TC_Masks".into()];
        let mut payload = Vec::new();
        push_i32(&mut payload, 1); // name index -> names[1]
        push_i32(&mut payload, 0); // name number

        let value = decode_record(names, 0, Vec::new(), PropertyTagFlags(0), &payload);
        assert_eq!(
            value,
            PropertyValue::Enum(crate::test_support::name_ref(1, 0))
        );
    }

    #[test]
    fn decodes_plain_byte_property_as_uint() {
        // A ByteProperty with no underlying enum serializes as a single u8.
        let names = vec!["ByteProperty".into()];
        let payload = vec![0x2A];

        let value = decode_record(names, 0, Vec::new(), PropertyTagFlags(0), &payload);
        assert_eq!(value, PropertyValue::UInt(0x2A));
    }

    #[test]
    fn decodes_plain_byte_array_elements_as_single_bytes() {
        let names = vec!["ArrayProperty".into(), "ByteProperty".into()];
        let mut payload = Vec::new();
        push_i32(&mut payload, 3);
        payload.extend_from_slice(&[1, 2, 3]);

        let value = decode_record(
            names,
            0,
            vec![PropertyTypeName {
                name: crate::test_support::name_ref(1, 0),
                parameters: Vec::new().into(),
            }],
            PropertyTagFlags(0),
            &payload,
        );

        assert_eq!(
            value,
            PropertyValue::Array(vec![
                PropertyValue::UInt(1),
                PropertyValue::UInt(2),
                PropertyValue::UInt(3),
            ])
        );
    }

    #[test]
    fn decodes_populated_soft_object_path_payload() {
        let names = vec![
            "SoftObjectProperty".into(),
            "/Engine/EngineResources/DefaultTexture".into(),
            "DefaultTexture".into(),
        ];
        let mut payload = Vec::new();
        for word in [1, 0, 2, 0] {
            push_i32(&mut payload, word);
        }
        push_fstring(&mut payload, "");

        let value = decode_record(names, 0, Vec::new(), PropertyTagFlags(0), &payload);
        assert_eq!(
            value,
            PropertyValue::SoftObjectPath(
                "/Engine/EngineResources/DefaultTexture.DefaultTexture".into()
            )
        );
    }

    #[test]
    fn decodes_soft_object_path_with_subpath() {
        let names = vec![
            "SoftObjectProperty".into(),
            "/Game/MyPackage".into(),
            "MyAsset".into(),
        ];
        let mut payload = Vec::new();
        for word in [1, 0, 2, 0] {
            push_i32(&mut payload, word);
        }
        push_fstring(&mut payload, "SubObject");

        let value = decode_record(names, 0, Vec::new(), PropertyTagFlags(0), &payload);
        assert_eq!(
            value,
            PropertyValue::SoftObjectPath("/Game/MyPackage.MyAsset:SubObject".into())
        );
    }

    #[test]
    fn decodes_indexed_soft_object_path_payload() {
        let names = vec!["SoftObjectProperty".into()];
        let mut package = test_package(names);
        package.soft_object_paths = vec![
            String::new(),
            "/Engine/EngineResources/DefaultTexture.DefaultTexture".into(),
        ];
        let payload = 1_i32.to_le_bytes();
        let source = payload.to_vec();
        let mut record = PropertyRecord {
            name: crate::test_support::name_ref(0, 0),
            type_name: PropertyTypeName {
                name: crate::test_support::name_ref(0, 0),
                parameters: Vec::new().into(),
            },
            array_index: 0,
            flags: PropertyTagFlags(0),
            property_guid: None,
            struct_guid: None,
            extensions: None,
            payload: Span::new(0, source.len() as u64).expect("payload span"),
            value: PropertyValue::Raw {
                reason: RawReason::UnsupportedType,
            },
        };
        decode_property_record(&source, &mut record, &package, DecodeScope::root(None))
            .expect("decode");
        assert_eq!(
            record.value,
            PropertyValue::SoftObjectPath(
                "/Engine/EngineResources/DefaultTexture.DefaultTexture".into()
            )
        );
    }

    #[test]
    fn rejects_invalid_table_backed_soft_object_payloads() {
        fn decode(payload: &[u8]) -> Result<PropertyValue, PropertyError> {
            let names = vec!["SoftObjectProperty".into()];
            let mut package = test_package(names);
            package.soft_object_paths = vec![String::new(), "/Game/Valid.Valid".into()];
            let source = payload.to_vec();
            let mut record = PropertyRecord {
                name: crate::test_support::name_ref(0, 0),
                type_name: PropertyTypeName {
                    name: crate::test_support::name_ref(0, 0),
                    parameters: Vec::new().into(),
                },
                array_index: 0,
                flags: PropertyTagFlags(0),
                property_guid: None,
                struct_guid: None,
                extensions: None,
                payload: Span::new(0, source.len() as u64).expect("payload span"),
                value: PropertyValue::Raw {
                    reason: RawReason::UnsupportedType,
                },
            };
            decode_property_record(&source, &mut record, &package, DecodeScope::root(None))?;
            Ok(record.value)
        }

        for payload in [
            Vec::new(),
            vec![0; 3],
            vec![0; 5],
            (-1_i32).to_le_bytes().to_vec(),
            2_i32.to_le_bytes().to_vec(),
        ] {
            let error = decode(&payload).unwrap_err();
            assert_eq!(error.kind(), PropertyErrorKind::MalformedData);
        }

        assert_eq!(
            decode(&0_i32.to_le_bytes()).unwrap(),
            PropertyValue::SoftObjectPath(String::new())
        );
    }

    #[test]
    fn decodes_indexed_soft_object_path_array_elements() {
        let names = vec!["ArrayProperty".into(), "SoftObjectProperty".into()];
        let mut package = test_package(names);
        package.soft_object_paths = vec![
            String::new(),
            "/Game/Characters/Hero.Hero".into(),
            "/Game/Characters/Villain.Villain".into(),
        ];
        let mut payload = Vec::new();
        push_i32(&mut payload, 2);
        push_i32(&mut payload, 1);
        push_i32(&mut payload, 2);
        let source = payload.to_vec();
        let mut record = PropertyRecord {
            name: crate::test_support::name_ref(0, 0),
            type_name: PropertyTypeName {
                name: crate::test_support::name_ref(0, 0),
                parameters: vec![PropertyTypeName {
                    name: crate::test_support::name_ref(1, 0),
                    parameters: Vec::new().into(),
                }]
                .into(),
            },
            array_index: 0,
            flags: PropertyTagFlags(0),
            property_guid: None,
            struct_guid: None,
            extensions: None,
            payload: Span::new(0, source.len() as u64).expect("payload span"),
            value: PropertyValue::Raw {
                reason: RawReason::UnsupportedType,
            },
        };

        decode_property_record(&source, &mut record, &package, DecodeScope::root(None))
            .expect("decode");

        assert_eq!(
            record.value,
            PropertyValue::Array(vec![
                PropertyValue::SoftObjectPath("/Game/Characters/Hero.Hero".into()),
                PropertyValue::SoftObjectPath("/Game/Characters/Villain.Villain".into()),
            ])
        );
    }

    #[test]
    fn decodes_name_set_payload() {
        let names = vec![
            "SetProperty".into(),
            "NameProperty".into(),
            "Alpha".into(),
            "Beta".into(),
        ];
        let mut payload = Vec::new();
        push_i32(&mut payload, 0); // ElementsToRemove
        push_i32(&mut payload, 2); // Elements
        push_i32(&mut payload, 2);
        push_i32(&mut payload, 0);
        push_i32(&mut payload, 3);
        push_i32(&mut payload, 0);

        let value = decode_record(
            names,
            0,
            vec![PropertyTypeName {
                name: crate::test_support::name_ref(1, 0),
                parameters: Vec::new().into(),
            }],
            PropertyTagFlags(0),
            &payload,
        );
        let PropertyValue::Set(values) = value else {
            panic!("expected set, got {value:?}");
        };
        assert_eq!(values.len(), 2);
    }

    #[test]
    fn consumes_set_elements_to_remove_and_rejects_negative_counts() {
        let names = vec!["SetProperty".into(), "IntProperty".into()];
        let element_type = vec![PropertyTypeName {
            name: crate::test_support::name_ref(1, 0),
            parameters: Vec::new().into(),
        }];
        let mut payload = Vec::new();
        push_i32(&mut payload, 2);
        push_i32(&mut payload, 10);
        push_i32(&mut payload, 11);
        push_i32(&mut payload, 1);
        push_i32(&mut payload, 42);

        assert_eq!(
            decode_record(
                names.clone(),
                0,
                element_type.clone(),
                PropertyTagFlags(0),
                &payload,
            ),
            PropertyValue::Set(vec![PropertyValue::Int(42)])
        );

        let error = decode_record_result(
            names,
            0,
            element_type,
            PropertyTagFlags(0),
            &(-1_i32).to_le_bytes(),
        )
        .unwrap_err();
        assert_eq!(error.kind(), PropertyErrorKind::MalformedData);
        assert!(error.detail().contains("ElementsToRemove"));
    }

    #[test]
    fn decodes_int_to_string_map_payload() {
        let names = vec![
            "MapProperty".into(),
            "IntProperty".into(),
            "StrProperty".into(),
        ];
        let mut payload = Vec::new();
        push_i32(&mut payload, 0); // KeysToRemove
        push_i32(&mut payload, 2); // Entries
        push_i32(&mut payload, 1);
        push_fstring(&mut payload, "one");
        push_i32(&mut payload, 2);
        push_fstring(&mut payload, "two");

        let value = decode_record(
            names,
            0,
            vec![
                PropertyTypeName {
                    name: crate::test_support::name_ref(1, 0),
                    parameters: Vec::new().into(),
                },
                PropertyTypeName {
                    name: crate::test_support::name_ref(2, 0),
                    parameters: Vec::new().into(),
                },
            ],
            PropertyTagFlags(0),
            &payload,
        );
        let PropertyValue::Map(entries) = value else {
            panic!("expected map, got {value:?}");
        };
        assert_eq!(entries.len(), 2);
        assert_eq!(entries[0].key, PropertyValue::Int(1));
        assert_eq!(entries[0].value, PropertyValue::String("one".into()));
        assert_eq!(entries[1].key, PropertyValue::Int(2));
        assert_eq!(entries[1].value, PropertyValue::String("two".into()));
    }

    #[test]
    fn decodes_name_to_guid_map_payload() {
        let names = vec![
            "MapProperty".into(),
            "NameProperty".into(),
            "StructProperty".into(),
            "Guid".into(),
            "Widget".into(),
        ];
        let mut payload = Vec::new();
        push_i32(&mut payload, 0); // KeysToRemove
        push_i32(&mut payload, 1); // Entries
        push_i32(&mut payload, 4); // Name index
        push_i32(&mut payload, 0); // Name number
        for component in [1_u32, 2, 3, 4] {
            payload.extend_from_slice(&component.to_le_bytes());
        }

        let value = decode_record(
            names,
            0,
            vec![
                PropertyTypeName {
                    name: crate::test_support::name_ref(1, 0),
                    parameters: Vec::new().into(),
                },
                PropertyTypeName {
                    name: crate::test_support::name_ref(2, 0),
                    parameters: vec![PropertyTypeName {
                        name: crate::test_support::name_ref(3, 0),
                        parameters: Vec::new().into(),
                    }]
                    .into(),
                },
            ],
            PropertyTagFlags(0),
            &payload,
        );
        assert_eq!(
            value,
            PropertyValue::Map(vec![MapEntry {
                key: PropertyValue::Name(crate::test_support::name_ref(4, 0)),
                value: PropertyValue::Guid(Guid {
                    a: 1,
                    b: 2,
                    c: 3,
                    d: 4,
                }),
            }])
        );
    }

    #[test]
    fn decodes_map_with_full_replace_marker() {
        let names = vec![
            "MapProperty".into(),
            "IntProperty".into(),
            "IntProperty".into(),
        ];
        let mut payload = Vec::new();
        push_i32(&mut payload, INDEX_NONE); // KeysToRemove = full replace
        push_i32(&mut payload, 1); // Entries
        push_i32(&mut payload, 42);
        push_i32(&mut payload, 7);

        let value = decode_record(
            names,
            0,
            vec![
                PropertyTypeName {
                    name: crate::test_support::name_ref(1, 0),
                    parameters: Vec::new().into(),
                },
                PropertyTypeName {
                    name: crate::test_support::name_ref(2, 0),
                    parameters: Vec::new().into(),
                },
            ],
            PropertyTagFlags(0),
            &payload,
        );
        let PropertyValue::Map(entries) = value else {
            panic!("expected map, got {value:?}");
        };
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].key, PropertyValue::Int(42));
        assert_eq!(entries[0].value, PropertyValue::Int(7));
    }

    #[test]
    fn consumes_map_keys_to_remove_before_entries() {
        let names = vec![
            "MapProperty".into(),
            "IntProperty".into(),
            "IntProperty".into(),
        ];
        let types = vec![
            PropertyTypeName {
                name: crate::test_support::name_ref(1, 0),
                parameters: Vec::new().into(),
            },
            PropertyTypeName {
                name: crate::test_support::name_ref(2, 0),
                parameters: Vec::new().into(),
            },
        ];
        let mut payload = Vec::new();
        push_i32(&mut payload, 2);
        push_i32(&mut payload, 10);
        push_i32(&mut payload, 11);
        push_i32(&mut payload, 1);
        push_i32(&mut payload, 42);
        push_i32(&mut payload, 7);

        assert_eq!(
            decode_record(names, 0, types, PropertyTagFlags(0), &payload),
            PropertyValue::Map(vec![MapEntry {
                key: PropertyValue::Int(42),
                value: PropertyValue::Int(7),
            }])
        );
    }

    #[test]
    fn rejects_invalid_negative_map_remove_count() {
        let names = vec![
            "MapProperty".into(),
            "IntProperty".into(),
            "IntProperty".into(),
        ];
        let types = vec![
            PropertyTypeName {
                name: crate::test_support::name_ref(1, 0),
                parameters: Vec::new().into(),
            },
            PropertyTypeName {
                name: crate::test_support::name_ref(2, 0),
                parameters: Vec::new().into(),
            },
        ];

        let error = decode_record_result(
            names,
            0,
            types,
            PropertyTagFlags(0),
            &(-2_i32).to_le_bytes(),
        )
        .unwrap_err();
        assert_eq!(error.kind(), PropertyErrorKind::MalformedData);
        assert!(error.detail().contains("KeysToRemove"));
    }

    #[test]
    fn reports_raw_for_unsupported_property_type() {
        let names = vec!["DelegateProperty".into()];
        let value = decode_record(names, 0, Vec::new(), PropertyTagFlags(0), &[0x01]);
        assert!(matches!(
            value,
            PropertyValue::Raw { reason } if matches!(reason, RawReason::UnsupportedType)
        ));
    }

    #[test]
    fn decodes_fvector_from_float_layout() {
        let names = vec!["StructProperty".into(), "Vector".into()];
        let mut payload = Vec::new();
        push_f32(&mut payload, 4.0);
        push_f32(&mut payload, 5.0);
        push_f32(&mut payload, 6.0);

        let mut package = test_package(names);
        package.summary.versions.ue5 = 1003;
        let value = decode_record_with_package(
            package,
            0,
            vec![PropertyTypeName {
                name: crate::test_support::name_ref(1, 0),
                parameters: Vec::new().into(),
            }],
            PropertyTagFlags(0x08),
            &payload,
        )
        .unwrap();
        assert_eq!(
            value,
            PropertyValue::Vector(VectorValue {
                x: 4.0,
                y: 5.0,
                z: 6.0,
            })
        );
    }

    #[test]
    fn preserves_fvector_double_precision() {
        let names = vec!["StructProperty".into(), "Vector".into()];
        let expected = [
            16_777_217.25,
            -9_007_199_254_740_991.0,
            1.000_000_000_000_000_2,
        ];
        let mut payload = Vec::new();
        for component in expected {
            push_f64(&mut payload, component);
        }

        let value = decode_record(
            names,
            0,
            vec![PropertyTypeName {
                name: crate::test_support::name_ref(1, 0),
                parameters: Vec::new().into(),
            }],
            PropertyTagFlags(0x08),
            &payload,
        );

        assert_eq!(
            value,
            PropertyValue::Vector(VectorValue {
                x: expected[0],
                y: expected[1],
                z: expected[2],
            })
        );
    }

    #[test]
    fn decodes_fint_point_from_native_layout() {
        let names = vec!["StructProperty".into(), "IntPoint".into()];
        let mut payload = Vec::new();
        push_i32(&mut payload, -12);
        push_i32(&mut payload, 34);

        let value = decode_record(
            names,
            0,
            vec![PropertyTypeName {
                name: crate::test_support::name_ref(1, 0),
                parameters: Vec::new().into(),
            }],
            PropertyTagFlags(0x08),
            &payload,
        );
        assert_eq!(
            value,
            PropertyValue::IntPoint(IntPointValue { x: -12, y: 34 })
        );
    }

    #[test]
    fn decodes_movie_scene_frame_range_from_native_layout() {
        let names = vec!["StructProperty".into(), "MovieSceneFrameRange".into()];
        let mut payload = Vec::new();
        payload.push(1); // inclusive lower bound
        push_i32(&mut payload, 0);
        payload.push(0); // exclusive upper bound
        push_i32(&mut payload, 120_000);

        let value = decode_record(
            names,
            0,
            vec![PropertyTypeName {
                name: crate::test_support::name_ref(1, 0),
                parameters: Vec::new().into(),
            }],
            PropertyTagFlags(0x08),
            &payload,
        );

        assert_eq!(
            value,
            PropertyValue::FrameRange(FrameRangeValue {
                lower: FrameRangeBound {
                    kind: RangeBoundKind::Inclusive,
                    value: 0,
                },
                upper: FrameRangeBound {
                    kind: RangeBoundKind::Exclusive,
                    value: 120_000,
                },
            })
        );
    }

    #[test]
    fn decodes_date_time_from_native_ticks() {
        let names = vec!["StructProperty".into(), "DateTime".into()];
        let ticks = 638_853_408_000_000_000_i64;
        let value = decode_record(
            names,
            0,
            vec![PropertyTypeName {
                name: crate::test_support::name_ref(1, 0),
                parameters: Vec::new().into(),
            }],
            PropertyTagFlags(0x08),
            &ticks.to_le_bytes(),
        );

        assert_eq!(value, PropertyValue::DateTime(ticks));
    }

    #[test]
    fn decodes_frotator_from_double_layout() {
        let names = vec!["StructProperty".into(), "Rotator".into()];
        let mut payload = Vec::new();
        push_f64(&mut payload, 10.0);
        push_f64(&mut payload, 20.0);
        push_f64(&mut payload, 30.0);

        let value = decode_record(
            names,
            0,
            vec![PropertyTypeName {
                name: crate::test_support::name_ref(1, 0),
                parameters: Vec::new().into(),
            }],
            PropertyTagFlags(0x08),
            &payload,
        );
        assert_eq!(
            value,
            PropertyValue::Rotator(RotatorValue {
                pitch: 10.0,
                yaw: 20.0,
                roll: 30.0,
            })
        );
    }

    #[test]
    fn decodes_fguid_from_native_layout() {
        let names = vec!["StructProperty".into(), "Guid".into()];
        let mut payload = Vec::new();
        for component in [1_u32, 2, 3, 4] {
            payload.extend_from_slice(&component.to_le_bytes());
        }

        let value = decode_record(
            names,
            0,
            vec![PropertyTypeName {
                name: crate::test_support::name_ref(1, 0),
                parameters: Vec::new().into(),
            }],
            PropertyTagFlags(0x08),
            &payload,
        );
        assert_eq!(
            value,
            PropertyValue::Guid(Guid {
                a: 1,
                b: 2,
                c: 3,
                d: 4,
            })
        );
    }

    #[test]
    fn decodes_fcolor_from_bgra_byte_order() {
        let names = vec!["StructProperty".into(), "Color".into()];
        // Wire order is B, G, R, A.
        let payload = [10_u8, 20, 30, 255];

        let value = decode_record(
            names,
            0,
            vec![PropertyTypeName {
                name: crate::test_support::name_ref(1, 0),
                parameters: Vec::new().into(),
            }],
            PropertyTagFlags(0x08),
            &payload,
        );
        assert_eq!(
            value,
            PropertyValue::Color(ColorValue {
                r: 30,
                g: 20,
                b: 10,
                a: 255,
            })
        );
    }

    #[test]
    fn decodes_flinearcolor_from_rgba_floats() {
        let names = vec!["StructProperty".into(), "LinearColor".into()];
        let mut payload = Vec::new();
        push_f32(&mut payload, 0.25);
        push_f32(&mut payload, 0.5);
        push_f32(&mut payload, 0.75);
        push_f32(&mut payload, 1.0);

        let value = decode_record(
            names,
            0,
            vec![PropertyTypeName {
                name: crate::test_support::name_ref(1, 0),
                parameters: Vec::new().into(),
            }],
            PropertyTagFlags(0x08),
            &payload,
        );
        assert_eq!(
            value,
            PropertyValue::LinearColor(LinearColorValue {
                r: 0.25,
                g: 0.5,
                b: 0.75,
                a: 1.0,
            })
        );
    }

    #[test]
    fn rejects_frotator_with_unexpected_payload_size() {
        let names = vec!["StructProperty".into(), "Rotator".into()];
        let error = decode_record_result(
            names,
            0,
            vec![PropertyTypeName {
                name: crate::test_support::name_ref(1, 0),
                parameters: Vec::new().into(),
            }],
            PropertyTagFlags(0x08),
            &[0x00, 0x01, 0x02],
        )
        .expect_err("odd rotator size");
        assert_eq!(error.kind(), PropertyErrorKind::MalformedData);
    }
}

#[cfg(test)]
mod struct_fact_equivalence_tests {
    use super::*;
    use crate::package::test_package;
    use crate::test_support::name_ref;

    #[test]
    fn consolidated_struct_facts_match_original_qualified_and_numbered_identities() {
        let mut package = test_package(
            [
                "StructProperty",
                "IntProperty",
                "ArrayProperty",
                "Vector",
                "Rotator",
                "Guid",
                "IntPoint",
                "Color",
                "FrameNumber",
                "AnimNotifyEvent",
                "PostProcessSettings",
                "FontOutlineSettings",
                "NiagaraVariant",
                "NiagaraVariable",
                "MovieSceneFloatChannel",
                "FixtureUnknown",
                "/Script/CoreUObject",
                "/Script/Engine",
                "/Script/SlateCore",
                "/Script/Niagara",
                "/Game/Fixture/Structs",
                "Unqualified",
            ]
            .map(str::to_owned)
            .into(),
        );
        for version in [0, 1004, 1012, 1018] {
            package.summary.versions.ue5 = version;
            for root_name in 0..3 {
                for identity in 3..16 {
                    for number in [0, 2] {
                        for module in [
                            None,
                            Some(16),
                            Some(17),
                            Some(18),
                            Some(19),
                            Some(20),
                            Some(21),
                            Some(i32::MAX),
                        ] {
                            for module_number in [0, 2] {
                                let tree = PropertyTypeName {
                                    name: name_ref(root_name, 0),
                                    parameters: vec![PropertyTypeName {
                                        name: name_ref(identity, number),
                                        parameters: module
                                            .map(|module| PropertyTypeName {
                                                name: name_ref(module, module_number),
                                                parameters: vec![].into(),
                                            })
                                            .into_iter()
                                            .collect(),
                                    }]
                                    .into(),
                                };
                                let name = package.resolve_name_cow(tree.name).unwrap();
                                let spec = TypeSpec {
                                    name: name.as_ref(),
                                    tree: &tree,
                                    struct_guid: None,
                                };
                                let mut expected = StructFacts {
                                    struct_name: None,
                                    math_name: None,
                                    type_path: None,
                                    unknown_layout_name: None,
                                    tagged_fallback: false,
                                    user_defined_identity: false,
                                    niagara_identity: false,
                                    fixed_size: fixed_serialized_size(name.as_ref(), &tree),
                                };
                                if name == "StructProperty" {
                                    expected.struct_name =
                                        resolve_struct_type_name(&package, &tree);
                                    expected.math_name = resolve_math_struct_name(&package, &tree);
                                    expected.type_path = resolve_struct_type_path(&package, &tree);
                                    expected.unknown_layout_name =
                                        unknown_layout_struct_name(&package, &tree);
                                    expected.tagged_fallback =
                                        is_tagged_fallback_native_struct(&package, &tree);
                                    expected.user_defined_identity =
                                        is_user_defined_struct_identity(&package, &tree);
                                    expected.niagara_identity =
                                        has_niagara_identity(&package, &tree);
                                }
                                let actual = struct_facts(&package, spec);
                                assert_eq!(actual.struct_name, expected.struct_name);
                                assert_eq!(actual.math_name, expected.math_name);
                                assert_eq!(actual.type_path, expected.type_path);
                                assert_eq!(
                                    actual.unknown_layout_name,
                                    expected.unknown_layout_name
                                );
                                assert_eq!(actual.tagged_fallback, expected.tagged_fallback);
                                assert_eq!(
                                    actual.user_defined_identity,
                                    expected.user_defined_identity
                                );
                                assert_eq!(actual.niagara_identity, expected.niagara_identity);
                                assert_eq!(actual.fixed_size, expected.fixed_size);
                            }
                        }
                    }
                }
            }
        }
    }
}

// Frozen checkpoint decoder: compare shortcuts with its guards and exact diagnostics.
#[cfg(test)]
fn decode_property_record_reference<'a>(
    source: &'a [u8],
    record: &mut PropertyRecord,
    package: &'a Package,
    scope: DecodeScope<'_, 'a>,
) -> Result<(), PropertyError> {
    if let Err(error) = decode_property_record_inner_reference(source, record, package, scope) {
        if !package.summary.versions.uses_legacy_property_tags() && error.raw_reason().is_none() {
            return Err(error);
        }
        let reason = error.raw_reason().cloned().unwrap_or_else(|| {
            if error.kind() == crate::property::PropertyErrorKind::UnsupportedVersion {
                RawReason::FeatureUnavailableForEngineVersion(error.to_string().into())
            } else {
                RawReason::LegacyDecoderRejected(error.to_string().into())
            }
        });
        record.value = PropertyValue::Raw { reason };
    }
    Ok(())
}

#[cfg(test)]
fn decode_property_record_inner_reference<'a>(
    source: &'a [u8],
    record: &mut PropertyRecord,
    package: &'a Package,
    scope: DecodeScope<'_, 'a>,
) -> Result<(), PropertyError> {
    if record.flags.is_skipped() {
        record.value = PropertyValue::Raw {
            reason: RawReason::DecoderRejected(
                "property serialization was skipped".to_owned().into(),
            ),
        };
        return Ok(());
    }

    let Some(type_name) = package.resolve_name_cow(record.type_name.name) else {
        record.value = PropertyValue::Raw {
            reason: RawReason::DecoderRejected("unresolved property type name".to_owned().into()),
        };
        return Ok(());
    };

    if !record.flags.is_binary_or_native() {
        let value = match type_name.as_ref() {
            "IntProperty" | "Int32Property" => exact_scalar_bytes::<4>(source, record.payload)
                .map(|bytes| PropertyValue::Int(i64::from(i32::from_le_bytes(bytes)))),
            "FloatProperty" => exact_scalar_bytes::<4>(source, record.payload)
                .map(|bytes| PropertyValue::Float(f32::from_le_bytes(bytes))),
            "DoubleProperty" => exact_scalar_bytes::<8>(source, record.payload)
                .map(|bytes| PropertyValue::Double(f64::from_le_bytes(bytes))),
            "ObjectProperty" | "ClassProperty" | "WeakObjectProperty" | "InterfaceProperty" => {
                exact_scalar_bytes::<4>(source, record.payload).map(|bytes| {
                    PropertyValue::ObjectRef(PackageIndex::from_raw(i32::from_le_bytes(bytes)))
                })
            }
            "BoolProperty" => exact_scalar_bytes::<0>(source, record.payload)
                .map(|_| PropertyValue::Bool(record.flags.bool_value())),
            _ => None,
        };
        if let Some(value) = value {
            record.value = value;
            return Ok(());
        }
    }

    let reader = Reader::new(source);
    let mut payload = reader.bounded(record.payload, "Property.Payload")?;
    // The name map outlives the whole decode, so resolve names by borrow and
    // render the error breadcrumb lazily — nothing here allocates unless a
    // reader actually fails.
    let path = PropertyPath {
        package,
        name: record.name,
    };

    let legacy = package.summary.versions.uses_legacy_property_tags();
    let new_tagged_fallback = type_name == "StructProperty"
        && is_tagged_fallback_native_struct(package, &record.type_name)
        && resolve_struct_type_name(package, &record.type_name).as_deref()
            != Some("AnimNotifyEvent");
    let decoded = if record.flags.is_binary_or_native() || (legacy && type_name == "StructProperty")
    {
        match decode_binary_or_native_value(
            source,
            scope,
            TypeSpec {
                name: type_name.as_ref(),
                tree: &record.type_name,
                struct_guid: record.struct_guid,
            },
            &mut payload,
            package,
            &path,
        ) {
            Ok(Some(value)) => value,
            Ok(None)
                if matches!(
                    type_name.as_ref(),
                    "ArrayProperty" | "SetProperty" | "MapProperty"
                ) || (type_name == "StructProperty"
                    && (legacy
                        || is_tagged_fallback_native_struct(package, &record.type_name))) =>
            {
                match decode_typed_value(
                    source,
                    TypeSpec {
                        name: type_name.as_ref(),
                        tree: &record.type_name,
                        struct_guid: record.struct_guid,
                    },
                    record.flags,
                    &mut payload,
                    package,
                    &path,
                    scope,
                ) {
                    Ok(Some(value)) => value,
                    Ok(None) => {
                        record.value = PropertyValue::Raw {
                            reason: RawReason::UnsupportedType,
                        };
                        return Ok(());
                    }
                    Err(error) if new_tagged_fallback => {
                        record.value = PropertyValue::Raw {
                            reason: RawReason::DecoderRejected(error.to_string().into()),
                        };
                        return Ok(());
                    }
                    Err(error) => return Err(error),
                }
            }
            Ok(None) => {
                record.value = PropertyValue::Raw {
                    reason: RawReason::UnsupportedType,
                };
                return Ok(());
            }
            Err(error) => return Err(error),
        }
    } else {
        match decode_typed_value(
            source,
            TypeSpec {
                name: type_name.as_ref(),
                tree: &record.type_name,
                struct_guid: record.struct_guid,
            },
            record.flags,
            &mut payload,
            package,
            &path,
            scope,
        ) {
            Ok(Some(value)) => value,
            Ok(None) => {
                record.value = PropertyValue::Raw {
                    reason: RawReason::UnsupportedType,
                };
                return Ok(());
            }
            Err(error) => return Err(error),
        }
    };

    if payload.remaining() != 0 {
        record.value = PropertyValue::Raw {
            reason: RawReason::DecoderRejected(
                format!(
                    "{} trailing bytes left in decoded {type_name} payload",
                    payload.remaining()
                )
                .into(),
            ),
        };
        return Ok(());
    }

    record.value = decoded;
    Ok(())
}

#[cfg(test)]
mod math_guard_tests {
    use super::*;
    use crate::archive::Span;
    use crate::package::test_package;
    use crate::test_support::name_ref;

    fn bits(value: &PropertyValue) -> Option<[u64; 3]> {
        match value {
            PropertyValue::Vector(value) => {
                Some([value.x.to_bits(), value.y.to_bits(), value.z.to_bits()])
            }
            PropertyValue::Rotator(value) => Some([
                value.pitch.to_bits(),
                value.yaw.to_bits(),
                value.roll.to_bits(),
            ]),
            PropertyValue::LinearColor(value) => Some([
                u64::from(value.r.to_bits()) << 32 | u64::from(value.g.to_bits()),
                u64::from(value.b.to_bits()),
                u64::from(value.a.to_bits()),
            ]),
            _ => None,
        }
    }

    #[test]
    fn math_shortcuts_keep_original_guards_bounds_diagnostics_and_float_bits() {
        let mut package = test_package(
            [
                "StructProperty",
                "Value",
                "Vector",
                "Rotator",
                "/Script/CoreUObject",
                "/Script/Engine",
                "Unknown",
                "Guid",
                "LinearColor",
                "Color",
                "IntPoint",
                "DateTime",
            ]
            .map(str::to_owned)
            .into(),
        );
        let zero = Guid {
            a: 0,
            b: 0,
            c: 0,
            d: 0,
        };
        let nonzero = Guid {
            a: 1,
            b: 2,
            c: 3,
            d: 4,
        };
        for version in [0, 1000, 1004, 1012, 1017, 1018] {
            package.summary.versions.ue5 = version;
            for identity in [2, 3, 7, 8, 9, 10, 11] {
                for module in [None, Some(4), Some(5), Some(i32::MAX)] {
                    for guid in [None, Some(zero), Some(nonzero)] {
                        for flags in [0, 8, 16, 32, 40, 255] {
                            for depth in [0, 63, 64, 65] {
                                for length in [0, 3, 4, 5, 8, 11, 12, 13, 16, 23, 24, 25] {
                                    let tree = PropertyTypeName {
                                        name: name_ref(0, 0),
                                        parameters: vec![PropertyTypeName {
                                            name: name_ref(identity, 0),
                                            parameters: module
                                                .map(|index| PropertyTypeName {
                                                    name: name_ref(index, 0),
                                                    parameters: vec![].into(),
                                                })
                                                .into_iter()
                                                .collect(),
                                        }]
                                        .into(),
                                    };
                                    let mut source = vec![0x55; 7];
                                    source.extend(
                                        [
                                            0x8000_0000_0000_0000u64,
                                            0x7ff8_0000_0000_0042,
                                            0xfff0_0000_0000_0000,
                                        ]
                                        .into_iter()
                                        .flat_map(u64::to_le_bytes),
                                    );
                                    let record = PropertyRecord {
                                        name: name_ref(1, 0),
                                        type_name: tree,
                                        array_index: 0,
                                        flags: PropertyTagFlags(flags),
                                        property_guid: None,
                                        struct_guid: guid,
                                        extensions: None,
                                        payload: Span::new(7, length).unwrap(),
                                        value: PropertyValue::Raw {
                                            reason: RawReason::UnsupportedType,
                                        },
                                    };
                                    let mut actual = record.clone();
                                    let mut expected = record;
                                    let root = DecodeScope::root(None);
                                    let scope = DecodeScope { depth, ..root };
                                    let result = decode_replayed_property_record(
                                        &source,
                                        &mut actual,
                                        &package,
                                        scope,
                                        ReplayDecodePlan::prepare(&package, &expected),
                                    );
                                    let reference = decode_property_record_reference(
                                        &source,
                                        &mut expected,
                                        &package,
                                        scope,
                                    );
                                    assert_eq!(
                                        format!("{result:?}|{actual:?}"),
                                        format!("{reference:?}|{expected:?}"),
                                        "version={version} identity={identity} module={module:?} guid={guid:?} flags={flags:#x} depth={depth} length={length}"
                                    );
                                    assert_eq!(bits(&actual.value), bits(&expected.value));
                                }
                            }
                        }
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod prepared_object_array_tests {
    use super::*;
    use crate::archive::Span;
    use crate::package::test_package;
    use crate::test_support::name_ref;

    #[test]
    fn object_ref_arrays_match_ordinary_records_with_changed_counts_widths_and_inner_types() {
        let names = [
            "ArrayProperty",
            "Value",
            "ObjectProperty",
            "ClassProperty",
            "WeakObjectProperty",
            "InterfaceProperty",
            "LazyObjectProperty",
            "IntProperty",
            "/Script/CoreUObject",
        ];
        let mut package = test_package(names.map(str::to_owned).into());
        let mut shortcuts = 0;
        for version in [0, 1000, 1004, 1012, 1017, 1018] {
            package.summary.versions.ue5 = version;
            for inner in 2..8 {
                for inner_parameter in [false, true] {
                    let tree = PropertyTypeName {
                        name: name_ref(0, 0),
                        parameters: vec![PropertyTypeName {
                            name: name_ref(inner, 0),
                            parameters: if inner_parameter {
                                vec![PropertyTypeName {
                                    name: name_ref(8, 0),
                                    parameters: vec![].into(),
                                }]
                            } else {
                                vec![]
                            }
                            .into(),
                        }]
                        .into(),
                    };
                    for count in [-2, -1, 0, 1, 2, 3, i32::MAX] {
                        let mut source = vec![0x55; 5];
                        source.extend(count.to_le_bytes());
                        source.extend([-3i32, 0, 7].into_iter().flat_map(i32::to_le_bytes));
                        for flags in [0, 8, 16, 255] {
                            for depth in [0, 63, 64, 65] {
                                for length in [0, 3, 4, 7, 8, 12, 16, 17] {
                                    let record = PropertyRecord {
                                        name: name_ref(1, 0),
                                        type_name: tree.clone(),
                                        array_index: 0,
                                        flags: PropertyTagFlags(flags),
                                        property_guid: None,
                                        struct_guid: None,
                                        extensions: None,
                                        payload: Span::new(5, length).unwrap(),
                                        value: PropertyValue::Raw {
                                            reason: RawReason::UnsupportedType,
                                        },
                                    };
                                    let plan = ReplayDecodePlan::prepare(&package, &record);
                                    shortcuts += usize::from(matches!(
                                        plan,
                                        ReplayDecodePlan::ObjectRefArray
                                    ));
                                    let mut actual = record.clone();
                                    let mut expected = record;
                                    let root = DecodeScope::root(None);
                                    let scope = DecodeScope { depth, ..root };
                                    let result = decode_replayed_property_record(
                                        &source,
                                        &mut actual,
                                        &package,
                                        scope,
                                        plan,
                                    );
                                    let reference = decode_property_record_reference(
                                        &source,
                                        &mut expected,
                                        &package,
                                        scope,
                                    );
                                    assert_eq!(
                                        format!("{result:?}|{actual:?}"),
                                        format!("{reference:?}|{expected:?}"),
                                        "version={version} inner={inner} parameter={inner_parameter} count={count} flags={flags:#x} depth={depth} length={length}"
                                    );
                                }
                            }
                        }
                    }
                }
            }
        }
        assert!(
            shortcuts > 0,
            "the object-array shortcut was never prepared"
        );
    }

    #[test]
    fn object_ref_arrays_beyond_the_element_limit_keep_the_ordinary_diagnostic() {
        let mut package = test_package(
            ["ArrayProperty", "Value", "ObjectProperty"]
                .map(str::to_owned)
                .into(),
        );
        package.summary.versions.ue5 = 1018;
        let limit = crate::archive::ArchiveLimits::default().max_array_elements;
        for count in [limit, limit + 1] {
            let mut source = i32::try_from(count).unwrap().to_le_bytes().to_vec();
            source.resize(4 + count * 4, 0);
            let record = PropertyRecord {
                name: name_ref(1, 0),
                type_name: PropertyTypeName {
                    name: name_ref(0, 0),
                    parameters: vec![PropertyTypeName {
                        name: name_ref(2, 0),
                        parameters: vec![].into(),
                    }]
                    .into(),
                },
                array_index: 0,
                flags: PropertyTagFlags(0),
                property_guid: None,
                struct_guid: None,
                extensions: None,
                payload: Span::new(0, source.len() as u64).unwrap(),
                value: PropertyValue::Raw {
                    reason: RawReason::UnsupportedType,
                },
            };
            let plan = ReplayDecodePlan::prepare(&package, &record);
            assert!(matches!(plan, ReplayDecodePlan::ObjectRefArray));
            let scope = DecodeScope::root(None);
            let mut actual = record.clone();
            let mut expected = record;
            let result =
                decode_replayed_property_record(&source, &mut actual, &package, scope, plan);
            let reference =
                decode_property_record_reference(&source, &mut expected, &package, scope);
            assert_eq!(
                format!("{result:?}"),
                format!("{reference:?}"),
                "count={count}"
            );
            assert!(actual == expected, "count={count}");
        }
    }
}

#[cfg(test)]
mod struct_replay_cache_tests {
    use super::*;
    use crate::test_support::name_ref;

    #[test]
    fn nested_reads_cannot_grow_the_cache_past_its_type_limit() {
        let mut cache = StructReplayCache::default();
        for index in 0..MAX_SESSION_STRUCT_REPLAY_TYPES {
            let key = StreamKey::Struct(name_ref(i32::try_from(index).unwrap(), 0));
            let replays = cache.take(key).expect("room for a new type");
            cache.restore(key, replays);
        }
        assert_eq!(cache.replays.len(), MAX_SESSION_STRUCT_REPLAY_TYPES);

        // A parent being read still holds its slot, so a new nested type is not admitted.
        let parent = StreamKey::Struct(name_ref(0, 0));
        let replays = cache.take(parent).expect("a cached type");
        assert!(cache.take(StreamKey::NiagaraType).is_none());
        // A nested read of the parent's own type is counted too.
        assert!(cache.take(parent).is_none());
        cache.restore(parent, replays);
        assert_eq!(cache.replays.len(), MAX_SESSION_STRUCT_REPLAY_TYPES);
        assert_eq!(cache.taken, 0);

        // Below the limit, a nested read of the same type restores first and is kept.
        let mut cache = StructReplayCache::default();
        let key = StreamKey::Struct(name_ref(0, 0));
        let outer = cache.take(key).expect("outer");
        let inner = cache.take(key).expect("inner");
        cache.restore(key, inner);
        cache.restore(key, outer);
        assert_eq!(cache.replays.len(), 1);
        assert_eq!(cache.taken, 0);
    }
}

#[cfg(test)]
mod prepared_leaf_tests {
    use super::*;
    use crate::archive::Span;
    use crate::package::test_package;
    use crate::test_support::name_ref;

    fn bits(value: &PropertyValue) -> Option<u64> {
        match value {
            PropertyValue::Float(v) => Some(u64::from(v.to_bits())),
            PropertyValue::Double(v) => Some(v.to_bits()),
            _ => None,
        }
    }

    #[test]
    fn prepared_leaves_match_ordinary_records_with_changed_widths_flags_depths_and_bounds() {
        let names = [
            "None",
            "Value",
            "Int8Property",
            "Int16Property",
            "IntProperty",
            "Int32Property",
            "Int64Property",
            "UInt8Property",
            "ByteProperty",
            "UInt16Property",
            "UInt32Property",
            "UInt64Property",
            "FloatProperty",
            "DoubleProperty",
            "ObjectProperty",
            "ClassProperty",
            "WeakObjectProperty",
            "InterfaceProperty",
            "LazyObjectProperty",
            "BoolProperty",
            "NameProperty",
            "EnumProperty",
            "StrProperty",
            "FixtureEnum",
        ];
        let mut package = test_package(names.map(str::to_owned).into());
        let zero = Guid {
            a: 0,
            b: 0,
            c: 0,
            d: 0,
        };
        let mut cases = 0;
        for version in [0, 1000, 1004, 1012, 1017, 1018] {
            package.summary.versions.ue5 = version;
            for type_index in 2..23 {
                for enum_parameter in [false, true] {
                    if enum_parameter && type_index != 8 {
                        continue;
                    }
                    let tree = PropertyTypeName {
                        name: name_ref(type_index, 0),
                        parameters: if enum_parameter {
                            vec![PropertyTypeName {
                                name: name_ref(23, 0),
                                parameters: vec![].into(),
                            }]
                        } else {
                            vec![]
                        }
                        .into(),
                    };
                    let width = match type_index {
                        2 | 7 | 8 => 1,
                        3 | 9 => 2,
                        4 | 5 | 10 | 12 | 14 | 15 | 16 | 17 => 4,
                        6 | 11 | 13 | 20 | 21 => 8,
                        18 => 16,
                        19 => 0,
                        22 => 9,
                        _ => unreachable!(),
                    };
                    for flags in [0, 1, 2, 4, 8, 16, 32, 64, 128, 255] {
                        for depth in [0, 63, 64, 65] {
                            for length in [0, 1, 2, 3, 4, 7, 8, 9, 12, 16, 20, 24, 25, 48] {
                                for pattern in 0..4 {
                                    let mut source = vec![0x55; 7];
                                    source.extend(match pattern {
                                        0 => vec![0; 32],
                                        1 => vec![255; 32],
                                        2 => [
                                            0x8000_0000_0000_0000u64,
                                            0x7ff8_0000_0000_0042,
                                            0xfff0_0000_0000_0000,
                                            1,
                                        ]
                                        .into_iter()
                                        .flat_map(u64::to_le_bytes)
                                        .collect(),
                                        _ => {
                                            let mut bytes = 4i32.to_le_bytes().to_vec();
                                            bytes.extend(b"abc\0");
                                            bytes.resize(32, 0);
                                            bytes
                                        }
                                    });
                                    let mut expected = PropertyRecord {
                                        name: name_ref(1, 0),
                                        type_name: tree.clone(),
                                        array_index: 0,
                                        flags: PropertyTagFlags(flags),
                                        property_guid: None,
                                        struct_guid: Some(zero),
                                        extensions: None,
                                        payload: Span::new(7, length).unwrap(),
                                        value: PropertyValue::Raw {
                                            reason: RawReason::UnsupportedType,
                                        },
                                    };
                                    let mut captured = expected.clone();
                                    captured.payload = Span::new(
                                        7,
                                        if type_index == 8 && enum_parameter {
                                            8
                                        } else {
                                            width
                                        },
                                    )
                                    .unwrap();
                                    let plan = ReplayDecodePlan::prepare(&package, &captured);
                                    let mut actual = expected.clone();
                                    let root = DecodeScope::root(None);
                                    let scope = DecodeScope { depth, ..root };
                                    let actual_result = decode_replayed_property_record(
                                        &source,
                                        &mut actual,
                                        &package,
                                        scope,
                                        plan,
                                    );
                                    let expected_result = decode_property_record_reference(
                                        &source,
                                        &mut expected,
                                        &package,
                                        scope,
                                    );
                                    assert_eq!(
                                        format!("{actual_result:?}|{actual:?}"),
                                        format!("{expected_result:?}|{expected:?}"),
                                        "version={version} type={type_index} enum={enum_parameter} flags={flags} depth={depth} width={length} pattern={pattern}"
                                    );
                                    assert_eq!(bits(&actual.value), bits(&expected.value));
                                    cases += 1;
                                }
                            }
                        }
                    }
                }
            }
        }
        assert_eq!(cases, 295680);
    }
}

#[cfg(test)]
mod prepared_filter_tests {
    use super::*;
    use crate::archive::Span;
    use crate::package::test_package;
    use crate::test_support::name_ref;

    #[derive(Default)]
    struct Alternating(std::sync::atomic::AtomicUsize);
    impl PropertyDecodeFilter for Alternating {
        fn decode(&self, _: &Package, record: &PropertyRecord) -> bool {
            assert!(matches!(
                record.value,
                PropertyValue::Raw {
                    reason: RawReason::UnsupportedType
                }
            ));
            let n = self.0.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            n.is_multiple_of(2)
        }
    }

    #[test]
    fn prepared_paths_keep_stateful_filter_calls_reserved_names_and_raw_input() {
        let reserved = crate::asset::DECODER_READ_PROPERTIES[0];
        let package = test_package(
            ["None", "Value", reserved, "IntProperty", "BoolProperty"]
                .map(str::to_owned)
                .into(),
        );
        let source: Vec<_> = (0i32..64).flat_map(i32::to_le_bytes).collect();
        let actual_filter = Alternating::default();
        let expected_filter = Alternating::default();
        let root = DecodeScope::root(Some(&actual_filter));
        let scope = root;
        for index in 0u8..64 {
            let is_bool = index % 3 == 0;
            let record = PropertyRecord {
                name: name_ref(
                    if index % 5 == 0 { 2 } else { 1 },
                    if index % 7 == 0 { 1 } else { 0 },
                ),
                type_name: PropertyTypeName {
                    name: name_ref(if is_bool { 4 } else { 3 }, 0),
                    parameters: vec![].into(),
                },
                array_index: 0,
                flags: PropertyTagFlags(index),
                property_guid: None,
                struct_guid: None,
                extensions: None,
                payload: Span::new(u64::from(index) * 4, if is_bool { 0 } else { 4 }).unwrap(),
                value: PropertyValue::Raw {
                    reason: RawReason::UnsupportedType,
                },
            };
            let plan = ReplayDecodePlan::prepare(&package, &record);
            let mut actual = record.clone();
            let mut expected = record;
            let actual_result =
                decode_replayed_property_record(&source, &mut actual, &package, scope, plan);
            let requested = package
                .resolve_name_str(expected.name)
                .is_some_and(|name| crate::asset::DECODER_READ_PROPERTIES.contains(&name))
                || expected_filter.decode(&package, &expected);
            let expected_result = if requested {
                decode_property_record_reference(&source, &mut expected, &package, scope)
            } else {
                expected.value = PropertyValue::Raw {
                    reason: RawReason::NotRequested,
                };
                Ok(())
            };
            assert_eq!(
                format!("{actual_result:?}|{actual:?}"),
                format!("{expected_result:?}|{expected:?}")
            );
            assert_eq!(
                actual_filter.0.load(std::sync::atomic::Ordering::Relaxed),
                expected_filter.0.load(std::sync::atomic::Ordering::Relaxed)
            );
        }
    }

    /// Declines every integer, by header alone, and says so.
    struct SkipIntegers;
    impl PropertyDecodeFilter for SkipIntegers {
        fn decode(&self, package: &Package, record: &PropertyRecord) -> bool {
            package.resolve_name_str(record.type_name.name) != Some("IntProperty")
        }

        fn depends_only_on_record_header(&self) -> bool {
            true
        }
    }

    #[test]
    fn header_only_filters_settle_once_and_other_filters_are_asked_per_record() {
        let reserved = crate::asset::DECODER_READ_PROPERTIES[0];
        let package = test_package(
            ["None", "Value", reserved, "IntProperty", "BoolProperty"]
                .map(str::to_owned)
                .into(),
        );
        let source: Vec<_> = (0i32..64).flat_map(i32::to_le_bytes).collect();
        let pure = SkipIntegers;
        let stateful = Alternating::default();
        for index in 0u8..64 {
            let is_bool = index % 3 == 0;
            let record = PropertyRecord {
                name: name_ref(
                    if index % 5 == 0 { 2 } else { 1 },
                    if index % 7 == 0 { 1 } else { 0 },
                ),
                type_name: PropertyTypeName {
                    name: name_ref(if is_bool { 4 } else { 3 }, 0),
                    parameters: vec![].into(),
                },
                array_index: 0,
                flags: PropertyTagFlags(index),
                property_guid: None,
                struct_guid: None,
                extensions: None,
                payload: Span::new(u64::from(index) * 4, if is_bool { 0 } else { 4 }).unwrap(),
                value: PropertyValue::Raw {
                    reason: RawReason::UnsupportedType,
                },
            };
            // A filter that does not declare header purity is never settled in advance.
            assert!(!matches!(
                ReplayDecodePlan::prepare_filtered(&package, &record, Some(&stateful)),
                ReplayDecodePlan::NotRequested
            ));
            assert_eq!(stateful.0.load(std::sync::atomic::Ordering::Relaxed), 0);

            let plan = ReplayDecodePlan::prepare_filtered(&package, &record, Some(&pure));
            let requested =
                is_decoder_read_property(&package, &record) || pure.decode(&package, &record);
            assert_eq!(matches!(plan, ReplayDecodePlan::NotRequested), !requested);
            let scope = DecodeScope::root(Some(&pure));
            let mut actual = record.clone();
            let mut expected = record;
            let actual_result =
                decode_replayed_property_record(&source, &mut actual, &package, scope, plan);
            let expected_result = if requested {
                decode_property_record_reference(&source, &mut expected, &package, scope)
            } else {
                expected.value = PropertyValue::Raw {
                    reason: RawReason::NotRequested,
                };
                Ok(())
            };
            assert_eq!(
                format!("{actual_result:?}|{actual:?}"),
                format!("{expected_result:?}|{expected:?}")
            );
        }
    }
}

#[cfg(test)]
mod element_replay_tests {
    use super::*;
    use crate::package::test_package;
    use crate::test_support::{
        TypeParam, name_ref, push_f32, push_fstring, push_i32, write_property_tag,
        write_property_terminator,
    };

    const NONE: i32 = 0;
    const ITEMS: i32 = 1;
    const ARRAY: i32 = 2;
    const STRUCT: i32 = 3;
    const ENTRY: i32 = 4;
    const MODULE: i32 = 5;
    const COUNT: i32 = 6;
    const INT: i32 = 7;
    const LABEL: i32 = 8;
    const STR: i32 = 9;
    const FLAG: i32 = 10;
    const BOOL: i32 = 11;
    const SET: i32 = 12;
    const MAP: i32 = 13;
    const ROW_NAME: i32 = 14;
    const NAME: i32 = 15;
    const EXTRA: i32 = 16;
    const FLOAT: i32 = 17;
    const BYTES: i32 = 18;
    const UINT32: i32 = 19;
    const WIDE: i32 = 20;
    const INT64: i32 = 21;
    const SMALL: i32 = 22;
    const BYTE: i32 = 23;

    fn package() -> Package {
        test_package(
            [
                "None",
                "Items",
                "ArrayProperty",
                "StructProperty",
                "Entry",
                "/Script/Fixture",
                "Count",
                "IntProperty",
                "Label",
                "StrProperty",
                "Flag",
                "BoolProperty",
                "SetProperty",
                "MapProperty",
                crate::asset::DECODER_READ_PROPERTIES[9],
                "NameProperty",
                "Extra",
                "FloatProperty",
                "Bytes",
                "UInt32Property",
                "Wide",
                "Int64Property",
                "Small",
                "ByteProperty",
            ]
            .map(str::to_owned)
            .into(),
        )
    }

    fn scalar(type_index: i32) -> TypeParam {
        TypeParam {
            type_index,
            parameters: Vec::new(),
        }
    }

    fn entry_type() -> TypeParam {
        TypeParam {
            type_index: STRUCT,
            parameters: vec![TypeParam {
                type_index: ENTRY,
                parameters: vec![scalar(MODULE)],
            }],
        }
    }

    fn entry_tree() -> PropertyTypeName {
        fn convert(param: &TypeParam) -> PropertyTypeName {
            PropertyTypeName {
                name: name_ref(param.type_index, 0),
                parameters: param.parameters.iter().map(convert).collect(),
            }
        }
        convert(&entry_type())
    }

    /// The saved fields of one `Entry` element. Each shape is a distinct header layout.
    #[derive(Clone, Copy)]
    struct Entry<'s> {
        count: i32,
        label: &'s str,
        flag: bool,
        row: bool,
        /// How many `Extra` float tags follow; each count is its own header layout.
        extras: u8,
        scalars: bool,
    }

    impl Entry<'_> {
        fn plain(count: i32, label: &str) -> Entry<'_> {
            Entry {
                count,
                label,
                flag: count % 2 == 0,
                row: false,
                extras: 0,
                scalars: false,
            }
        }

        fn bytes(self) -> Vec<u8> {
            let mut bytes = Vec::new();
            write_property_tag(
                &mut bytes,
                COUNT,
                &scalar(INT),
                0,
                &self.count.to_le_bytes(),
            );
            let mut label = Vec::new();
            push_fstring(&mut label, self.label);
            write_property_tag(&mut bytes, LABEL, &scalar(STR), 0, &label);
            write_property_tag(
                &mut bytes,
                FLAG,
                &scalar(BOOL),
                if self.flag { 0x10 } else { 0 },
                &[],
            );
            if self.row {
                let mut name = Vec::new();
                push_i32(&mut name, ENTRY);
                push_i32(&mut name, 0);
                write_property_tag(&mut bytes, ROW_NAME, &scalar(NAME), 0, &name);
            }
            for extra in 0..self.extras {
                let mut value = Vec::new();
                push_f32(&mut value, f32::from(extra) + self.count as f32);
                write_property_tag(&mut bytes, EXTRA, &scalar(FLOAT), 0, &value);
            }
            if self.scalars {
                let wide = i64::from(self.count) << 33;
                write_property_tag(&mut bytes, BYTES, &scalar(UINT32), 0, &7_u32.to_le_bytes());
                write_property_tag(&mut bytes, WIDE, &scalar(INT64), 0, &wide.to_le_bytes());
                write_property_tag(&mut bytes, SMALL, &scalar(BYTE), 0, &[self.count as u8]);
            }
            write_property_terminator(&mut bytes, NONE);
            bytes
        }
    }

    fn array(entries: &[Entry<'_>]) -> Vec<u8> {
        let mut payload = Vec::new();
        push_i32(&mut payload, entries.len() as i32);
        for entry in entries {
            payload.extend(entry.bytes());
        }
        payload
    }

    fn set(removed: &[Entry<'_>], entries: &[Entry<'_>]) -> Vec<u8> {
        let mut payload = Vec::new();
        push_i32(&mut payload, removed.len() as i32);
        for entry in removed {
            payload.extend(entry.bytes());
        }
        payload.extend(array(entries));
        payload
    }

    fn map(removed: &[Entry<'_>], entries: &[(Entry<'_>, Entry<'_>)]) -> Vec<u8> {
        let mut payload = Vec::new();
        push_i32(&mut payload, removed.len() as i32);
        for entry in removed {
            payload.extend(entry.bytes());
        }
        push_i32(&mut payload, entries.len() as i32);
        for (key, value) in entries {
            payload.extend(key.bytes());
            payload.extend(value.bytes());
        }
        payload
    }

    #[derive(Clone, Copy, Debug, Eq, PartialEq)]
    enum Container {
        Array,
        Set,
        Map,
    }

    /// Declines scalar text-free fields (or every field), by header alone or per record.
    struct Decline {
        all: bool,
        header_only: bool,
        omit: bool,
    }

    impl PropertyDecodeFilter for Decline {
        fn decode(&self, package: &Package, record: &PropertyRecord) -> bool {
            !self.all
                && !matches!(
                    package.resolve_name_str(record.type_name.name),
                    Some("IntProperty" | "StrProperty" | "FloatProperty" | "Int64Property")
                )
        }

        fn depends_only_on_record_header(&self) -> bool {
            self.header_only
        }

        fn omit_unrequested_records(&self) -> bool {
            self.omit
        }
    }

    /// Decodes one container record holding `payload`, with or without element replay, and
    /// returns its value (or error) with the number of replayed elements.
    fn decode(
        container: Container,
        payload: &[u8],
        filter: Option<&dyn PropertyDecodeFilter>,
        replay: bool,
    ) -> (Result<PropertyValue, PropertyError>, usize) {
        let package = package();
        let (type_index, parameters) = match container {
            Container::Array => (ARRAY, vec![entry_tree()]),
            Container::Set => (SET, vec![entry_tree()]),
            Container::Map => (MAP, vec![entry_tree(), entry_tree()]),
        };
        let mut record = PropertyRecord {
            name: name_ref(ITEMS, 0),
            type_name: PropertyTypeName {
                name: name_ref(type_index, 0),
                parameters: parameters.into(),
            },
            array_index: 0,
            flags: PropertyTagFlags(0),
            property_guid: None,
            struct_guid: None,
            extensions: None,
            payload: crate::archive::Span::new(0, payload.len() as u64).unwrap(),
            value: PropertyValue::Raw {
                reason: RawReason::UnsupportedType,
            },
        };
        ELEMENT_REPLAY_DISABLED.with(|disabled| disabled.set(!replay));
        ELEMENT_REPLAY_HITS.with(|hits| hits.set(0));
        let result =
            decode_property_record(payload, &mut record, &package, DecodeScope::root(filter))
                .map(|()| record.value);
        ELEMENT_REPLAY_DISABLED.with(|disabled| disabled.set(false));
        (result, ELEMENT_REPLAY_HITS.with(std::cell::Cell::get))
    }

    /// What omission must produce from the complete filtered value: declined records dropped
    /// everywhere, and container elements left with no records kept only as their slot.
    fn omitted(value: PropertyValue, element: bool) -> PropertyValue {
        match value {
            PropertyValue::Array(values) => {
                PropertyValue::Array(values.into_iter().map(|v| omitted(v, true)).collect())
            }
            PropertyValue::Set(values) => {
                PropertyValue::Set(values.into_iter().map(|v| omitted(v, true)).collect())
            }
            PropertyValue::Map(entries) => PropertyValue::Map(
                entries
                    .into_iter()
                    .map(|entry| MapEntry {
                        key: omitted(entry.key, true),
                        value: omitted(entry.value, true),
                    })
                    .collect(),
            ),
            PropertyValue::Struct(mut stream) => {
                stream.records.retain(|record| !is_not_requested(record));
                for record in &mut stream.records {
                    let value = std::mem::replace(
                        &mut record.value,
                        PropertyValue::Raw {
                            reason: RawReason::UnsupportedType,
                        },
                    );
                    record.value = omitted(value, false);
                }
                if element && stream.records.is_empty() && stream.class_extensions.is_none() {
                    PropertyValue::Raw {
                        reason: RawReason::NotRequested,
                    }
                } else {
                    PropertyValue::Struct(stream)
                }
            }
            other => other,
        }
    }

    fn filters() -> Vec<Decline> {
        let mut filters = Vec::new();
        for all in [false, true] {
            for header_only in [false, true] {
                for omit in [false, true] {
                    filters.push(Decline {
                        all,
                        header_only,
                        omit,
                    });
                }
            }
        }
        filters
    }

    /// Replay must equal the ordinary reader for every filter, and omission must equal the
    /// complete filtered value with declined records removed.
    fn assert_parity(container: Container, payload: &[u8]) -> usize {
        let (expected, _) = decode(container, payload, None, false);
        let (actual, hits) = decode(container, payload, None, true);
        assert_eq!(
            format!("{actual:?}"),
            format!("{expected:?}"),
            "{container:?}"
        );
        for filter in filters() {
            let (expected, _) = decode(container, payload, Some(&filter), false);
            let (actual, filtered_hits) = decode(container, payload, Some(&filter), true);
            assert_eq!(
                format!("{actual:?}"),
                format!("{expected:?}"),
                "{container:?} all={} header_only={} omit={}",
                filter.all,
                filter.header_only,
                filter.omit
            );
            assert_eq!(filtered_hits, hits, "replay does not depend on the filter");
            if filter.omit {
                let complete = Decline {
                    omit: false,
                    ..filter
                };
                let (complete, _) = decode(container, payload, Some(&complete), true);
                assert_eq!(
                    format!("{actual:?}"),
                    format!("{:?}", complete.map(|value| omitted(value, false))),
                    "{container:?} omission all={} header_only={}",
                    filter.all,
                    filter.header_only
                );
            }
        }
        hits
    }

    #[test]
    fn struct_arrays_sets_and_maps_replay_exact_and_variable_layouts_like_the_ordinary_reader() {
        let exact: Vec<_> = (0..6).map(|count| Entry::plain(count, "ab")).collect();
        let variable: Vec<_> = ["", "a", "abc", "a longer label", "x", "yz"]
            .iter()
            .enumerate()
            .map(|(count, label)| Entry::plain(count as i32, label))
            .collect();
        for entries in [&exact, &variable] {
            assert_eq!(
                assert_parity(Container::Array, &array(entries)),
                entries.len() - 1
            );
            assert_eq!(
                assert_parity(Container::Set, &set(&entries[..2], &entries[2..])),
                entries.len() - 1
            );
            let pairs: Vec<_> = entries.iter().map(|entry| (*entry, *entry)).collect();
            // Keys and values replay separately: removed keys teach the entry keys.
            assert_eq!(
                assert_parity(Container::Map, &map(&entries[..2], &pairs)),
                2 * entries.len()
            );
        }
    }

    #[test]
    fn single_elements_and_empty_containers_do_not_learn() {
        let one = [Entry::plain(1, "only")];
        assert_eq!(assert_parity(Container::Array, &array(&one)), 0);
        assert_eq!(assert_parity(Container::Array, &array(&[])), 0);
        assert_eq!(assert_parity(Container::Set, &set(&[], &one)), 0);
        assert_eq!(
            assert_parity(Container::Map, &map(&[], &[(one[0], one[0])])),
            0
        );
    }

    #[test]
    fn heterogeneous_elements_fall_back_and_stop_learning_after_repeated_misses() {
        let shape = |extras: u8| Entry {
            extras,
            row: extras.is_multiple_of(2),
            scalars: extras.is_multiple_of(3),
            ..Entry::plain(i32::from(extras), "label")
        };
        // Alternating layouts are cached side by side and keep matching.
        let alternating: Vec<_> = (0..8).map(|index| shape(index % 2)).collect();
        assert_eq!(assert_parity(Container::Array, &array(&alternating)), 6);
        let pairs: Vec<_> = alternating.iter().map(|entry| (*entry, shape(5))).collect();
        assert_eq!(assert_parity(Container::Map, &map(&[], &pairs)), 6 + 7);
        // Eight straight misses stop learning; later repeats of a seen layout read ordinarily.
        let distinct: Vec<_> = (0..8).chain([0, 0, 1, 1]).map(shape).collect();
        assert_eq!(assert_parity(Container::Array, &array(&distinct)), 0);
        // A fifth layout evicts the least recently matched one.
        let evicting: Vec<_> = [0, 1, 2, 3, 0, 4, 0, 1].into_iter().map(shape).collect();
        assert_eq!(assert_parity(Container::Array, &array(&evicting)), 2);
    }

    #[test]
    fn replayed_scalars_and_decoder_reads_match_ordinary_values() {
        let entries: Vec<_> = (0..5)
            .map(|count| Entry {
                row: true,
                scalars: true,
                extras: 1,
                ..Entry::plain(count, "scalars")
            })
            .collect();
        assert_eq!(assert_parity(Container::Array, &array(&entries)), 4);
        // Every field declined: the decoder-owned name keeps its record in every element.
        let filter = Decline {
            all: true,
            header_only: true,
            omit: true,
        };
        let (value, _) = decode(Container::Array, &array(&entries), Some(&filter), true);
        let PropertyValue::Array(values) = value.unwrap() else {
            panic!("array")
        };
        assert_eq!(values.len(), entries.len());
        for value in values {
            let PropertyValue::Struct(stream) = value else {
                panic!("decoder-owned field must keep its element")
            };
            assert_eq!(stream.records.len(), 1);
            assert_eq!(
                stream.records[0].value,
                PropertyValue::Name(name_ref(ENTRY, 0))
            );
        }
    }

    #[test]
    fn omitted_elements_keep_their_indices() {
        let entries: Vec<_> = (0..4)
            .map(|count| Entry {
                row: count == 2,
                ..Entry::plain(count, "kept")
            })
            .collect();
        let filter = Decline {
            all: true,
            header_only: true,
            omit: true,
        };
        let (value, hits) = decode(Container::Array, &array(&entries), Some(&filter), true);
        assert!(hits > 0);
        let PropertyValue::Array(values) = value.unwrap() else {
            panic!("array")
        };
        let not_requested = PropertyValue::Raw {
            reason: RawReason::NotRequested,
        };
        assert_eq!(values.len(), 4);
        assert_eq!(values[0], not_requested);
        assert_eq!(values[1], not_requested);
        assert!(matches!(&values[2], PropertyValue::Struct(stream) if stream.records.len() == 1));
        assert_eq!(values[3], not_requested);
    }

    fn fixture_packages(directory: &std::path::Path, packages: &mut Vec<std::path::PathBuf>) {
        for entry in std::fs::read_dir(directory).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                fixture_packages(&path, packages);
            } else if matches!(
                path.extension().and_then(|value| value.to_str()),
                Some("uasset" | "umap")
            ) {
                packages.push(path);
            }
        }
    }

    /// Saved packages: replayed container elements decode exactly as the ordinary reader does,
    /// with and without a filter that omits declined records.
    #[test]
    fn fixture_exports_decode_identically_with_and_without_element_replay() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures");
        let mut paths = Vec::new();
        fixture_packages(&root, &mut paths);
        paths.sort();
        let filter = Decline {
            all: false,
            header_only: true,
            omit: true,
        };
        let mut hits = 0;
        for path in &paths {
            let bytes = std::fs::read(path).unwrap();
            let Ok(package) = Package::parse(&bytes) else {
                continue;
            };
            for property_filter in [None, Some(&filter as &dyn PropertyDecodeFilter)] {
                let context = crate::asset::AssetDecodeContext {
                    source: &bytes,
                    package: &package,
                    schemas: crate::schema::embedded_source_model(),
                    property_filter,
                };
                for export in &package.exports {
                    ELEMENT_REPLAY_DISABLED.with(|disabled| disabled.set(true));
                    let expected = crate::asset::decode_export(export, &context);
                    ELEMENT_REPLAY_DISABLED.with(|disabled| disabled.set(false));
                    ELEMENT_REPLAY_HITS.with(|hits| hits.set(0));
                    let actual = crate::asset::decode_export(export, &context);
                    hits += ELEMENT_REPLAY_HITS.with(std::cell::Cell::get);
                    assert_eq!(
                        format!("{actual:?}"),
                        format!("{expected:?}"),
                        "{}: {}",
                        path.display(),
                        export.object_path
                    );
                }
            }
        }
        assert!(hits > 0, "fixtures must exercise element replay");
    }

    #[test]
    fn malformed_elements_keep_the_ordinary_diagnostics() {
        let entries: Vec<_> = ["a", "bc", "a", "def"]
            .iter()
            .enumerate()
            .map(|(count, label)| Entry::plain(count as i32, label))
            .collect();
        let pairs: Vec<_> = entries.iter().map(|entry| (*entry, *entry)).collect();
        let filters = filters();
        for (container, payload) in [
            (Container::Array, array(&entries)),
            (Container::Set, set(&entries[..1], &entries[1..])),
            (Container::Map, map(&[], &pairs)),
        ] {
            let mut mutations: Vec<Vec<u8>> = (0..payload.len())
                .map(|end| payload[..end].to_vec())
                .collect();
            for offset in 4..payload.len() {
                for mask in [0x01, 0x10, 0x80, 0xff] {
                    let mut bytes = payload.clone();
                    bytes[offset] ^= mask;
                    mutations.push(bytes);
                }
            }
            for mutation in &mutations {
                for filter in [None, Some(&filters[3]), Some(&filters[7])] {
                    let filter = filter.map(|filter| filter as &dyn PropertyDecodeFilter);
                    let (expected, _) = decode(container, mutation, filter, false);
                    let (actual, _) = decode(container, mutation, filter, true);
                    assert_eq!(
                        format!("{actual:?}"),
                        format!("{expected:?}"),
                        "{container:?}"
                    );
                }
            }
        }
    }
}
