//! Schema-provider seam for reflected class and struct shapes.

use once_cell::sync::{Lazy, OnceCell};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

use crate::native::{CompiledLayout, NativeLayout, RecordShapes};
use crate::package::ObjectPath;

mod embedded;

pub const SOURCE_MODEL_SCHEMA_VERSION: u8 = 9;

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct StructSchema {
    pub path: ObjectPath,
    pub cpp_name: String,
    pub super_path: Option<ObjectPath>,
    pub fields: Vec<FieldSchema>,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct ClassSchema {
    pub path: ObjectPath,
    pub cpp_name: String,
    pub super_path: Option<ObjectPath>,
    pub fields: Vec<FieldSchema>,
    pub serialization: Vec<SerializationOperation>,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct FieldSchema {
    pub name: String,
    #[serde(rename = "type")]
    pub field_type: FieldType,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum FieldType {
    Bool,
    Int8,
    #[serde(rename = "uint8")]
    UInt8,
    Int16,
    #[serde(rename = "uint16")]
    UInt16,
    Int32,
    #[serde(rename = "uint32")]
    UInt32,
    Int64,
    #[serde(rename = "uint64")]
    UInt64,
    Float,
    Double,
    Name,
    String,
    Text,
    Enum {
        path: ObjectPath,
    },
    Struct {
        path: ObjectPath,
    },
    Class {
        class_path: Option<ObjectPath>,
    },
    Object {
        class_path: Option<ObjectPath>,
    },
    SoftObject {
        class_path: Option<ObjectPath>,
    },
    Array {
        inner: Box<FieldType>,
    },
    Set {
        inner: Box<FieldType>,
    },
    Map {
        key: Box<FieldType>,
        value: Box<FieldType>,
    },
    Unknown {
        cpp_type: String,
    },
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum SerializationOperation {
    TaggedProperties,
    ObjectGuid,
    DataTableRows { row_struct_property: String },
    CurveTableRows,
    EnumData,
    StructDefinition,
    StructFlags,
    StructDefaultInstance,
    SkeletonReferenceBones,
    AnimationSkeletonGuid,
    AnimSequenceUncookedData,
    StringTableData,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct SourceModel {
    pub schema_version: u8,
    pub engine_version: String,
    pub classes: Vec<ClassSchema>,
    pub structs: Vec<StructSchema>,
    pub native_layouts: BTreeMap<String, NativeLayout>,
}

impl SourceModel {
    #[must_use]
    pub fn supports_schema_version(&self) -> bool {
        self.schema_version == SOURCE_MODEL_SCHEMA_VERSION
    }
}

#[expect(
    clippy::expect_used,
    reason = "the model is compiled in and every parser test loads it, so a bad model fails CI"
)]
static DEFAULT_SOURCE_MODEL: Lazy<SourceModel> = Lazy::new(|| {
    embedded::decode(embedded::UE57_DATA_ASSETS)
        .expect("embedded UE 5.7 source model must be valid")
});

/// Returns the source-derived UE 5.7 model compiled into the portable parser.
///
/// The committed model contains engine declarations only. Project and fixture models remain
/// explicit inputs to conformance or host code and are never silently baked into the parser.
/// `build.rs` precompiles `source-models/ue57-data-assets.json` into a compact blob, so the
/// first call decodes it without parsing JSON; the result equals deserializing that file.
#[must_use]
pub fn embedded_source_model() -> &'static SourceModel {
    &DEFAULT_SOURCE_MODEL
}

// Only the immutable embedded model can retain this index. Public custom models keep scans.
// Building it only buckets paths and names; each native layout is compiled on first use, so a
// command that touches one or two layouts never compiles the rest.
struct BuiltinSchemaIndex {
    /// Indexes into the model's classes and structs, by path.
    classes: LengthBuckets,
    structs: LengthBuckets,
    /// The embedded native layouts in key order, each compiled on its first lookup.
    layouts: Box<[EmbeddedLayout]>,
    /// Indexes into `layouts`, by key.
    layout_names: LengthBuckets,
    /// `(address, index into layouts)` sorted by address, so [`is_validated_embedded_layout`]
    /// can recognise one of the embedded layouts by identity.
    layout_addresses: Box<[(usize, usize)]>,
}
struct EmbeddedLayout {
    layout: &'static NativeLayout,
    /// The pre-validated, pre-sized layout for direct decoding into `PropertyValue` without
    /// `BTreeMap` lookups or `NativeValue` intermediates; `None` if it fails validation.
    compiled: OnceCell<Option<CompiledLayout>>,
    /// The same layout with [`RecordShapes::Core`] records as single values.
    shaped: OnceCell<Option<CompiledLayout>>,
}
impl EmbeddedLayout {
    fn compiled(&self) -> Option<&CompiledLayout> {
        self.compiled
            .get_or_init(|| CompiledLayout::compile(self.layout).ok())
            .as_ref()
    }
    fn shaped(&self) -> Option<&CompiledLayout> {
        self.shaped
            .get_or_init(|| CompiledLayout::compile_shaped(self.layout, RecordShapes::Core).ok())
            .as_ref()
    }
}
/// Keys bucketed by length, each bucket in insertion order, so a lookup compares only keys of
/// the same length and returns the first index a vector scan would find. The buckets share one
/// allocation: `entries[starts[n]..starts[n + 1]]` holds the keys of length `n`.
struct LengthBuckets {
    entries: Box<[(&'static str, usize)]>,
    starts: Box<[usize]>,
}
impl LengthBuckets {
    fn new(keys: impl Iterator<Item = &'static str>) -> Self {
        let mut entries: Vec<(&'static str, usize)> =
            keys.enumerate().map(|(index, key)| (key, index)).collect();
        // Stable, so equal-length keys keep insertion order.
        entries.sort_by_key(|(key, _)| key.len());
        let longest = entries.last().map_or(0, |(key, _)| key.len());
        let mut starts = Vec::with_capacity(longest + 2);
        let mut position = 0;
        for length in 0..=longest + 1 {
            while entries
                .get(position)
                .is_some_and(|(key, _)| key.len() < length)
            {
                position += 1;
            }
            starts.push(position);
        }
        Self {
            entries: entries.into_boxed_slice(),
            starts: starts.into_boxed_slice(),
        }
    }
    fn get(&self, key: &str) -> Option<usize> {
        let start = *self.starts.get(key.len())?;
        let end = *self.starts.get(key.len() + 1)?;
        self.entries
            .get(start..end)?
            .iter()
            .find(|(candidate, _)| *candidate == key)
            .map(|(_, index)| *index)
    }
}
static BUILTIN_SCHEMA_INDEX: Lazy<BuiltinSchemaIndex> = Lazy::new(|| {
    let model = &*DEFAULT_SOURCE_MODEL;
    let layouts: Box<[EmbeddedLayout]> = model
        .native_layouts
        .values()
        .map(|layout| EmbeddedLayout {
            layout,
            compiled: OnceCell::new(),
            shaped: OnceCell::new(),
        })
        .collect();
    let mut layout_addresses: Box<[(usize, usize)]> = layouts
        .iter()
        .enumerate()
        .map(|(i, embedded)| (std::ptr::from_ref(embedded.layout).addr(), i))
        .collect();
    layout_addresses.sort_unstable();
    BuiltinSchemaIndex {
        classes: LengthBuckets::new(model.classes.iter().map(|value| value.path.as_str())),
        structs: LengthBuckets::new(model.structs.iter().map(|value| value.path.as_str())),
        layout_names: LengthBuckets::new(model.native_layouts.keys().map(String::as_str)),
        layouts,
        layout_addresses,
    }
});
impl BuiltinSchemaIndex {
    fn class(&self, path: &str) -> Option<usize> {
        self.classes.get(path)
    }
    fn structure(&self, path: &str) -> Option<usize> {
        self.structs.get(path)
    }
    fn compiled_layout(&self, cpp_name: &str) -> Option<&CompiledLayout> {
        self.layouts
            .get(self.layout_names.get(cpp_name)?)?
            .compiled()
    }
    fn shaped_layout(&self, cpp_name: &str) -> Option<&CompiledLayout> {
        self.layouts.get(self.layout_names.get(cpp_name)?)?.shaped()
    }
    fn is_validated_layout(&self, layout: &NativeLayout) -> bool {
        let address = std::ptr::from_ref(layout).addr();
        self.layout_addresses
            .binary_search_by_key(&address, |(address, _)| *address)
            .ok()
            .and_then(|position| self.layout_addresses.get(position))
            .and_then(|(_, index)| self.layouts.get(*index))
            .is_some_and(|embedded| embedded.compiled().is_some())
    }
}
fn builtin_schema_index(model: &SourceModel) -> Option<&'static BuiltinSchemaIndex> {
    Lazy::get(&DEFAULT_SOURCE_MODEL)
        .filter(|builtin| std::ptr::eq(*builtin, model))
        .map(|_| &*BUILTIN_SCHEMA_INDEX)
}

/// Whether `schemas` is the immutable embedded UE 5.7 source model.
#[inline]
pub(crate) fn is_embedded_schema_provider(schemas: &dyn SchemaProvider) -> bool {
    Lazy::get(&DEFAULT_SOURCE_MODEL)
        .is_some_and(|builtin| std::ptr::addr_eq(schemas, builtin as &dyn SchemaProvider))
}

/// Returns the pre-validated, pre-sized compiled layout for an embedded model entry, compiling
/// it on first use.
#[inline]
pub(crate) fn embedded_compiled_layout(cpp_name: &str) -> Option<&'static CompiledLayout> {
    BUILTIN_SCHEMA_INDEX.compiled_layout(cpp_name)
}

/// [`embedded_compiled_layout`] with [`RecordShapes::Core`] records decoded as single values.
pub(crate) fn embedded_shaped_layout(cpp_name: &str) -> Option<&'static CompiledLayout> {
    BUILTIN_SCHEMA_INDEX.shaped_layout(cpp_name)
}

/// Whether `layout` is one of the embedded model's own layouts and has already passed the
/// validation [`crate::native::decode_native`] performs. The embedded model is immutable, so
/// identity proves the layout is unchanged since it was validated.
pub(crate) fn is_validated_embedded_layout(layout: &NativeLayout) -> bool {
    Lazy::get(&DEFAULT_SOURCE_MODEL).is_some() && BUILTIN_SCHEMA_INDEX.is_validated_layout(layout)
}

/// Source-derived UE 5.8 property-bag fragments whose framing differs from the baseline.
#[must_use]
#[expect(
    clippy::expect_used,
    reason = "the model is compiled in and the UE 5.8 property-bag tests load it, so a bad model fails CI"
)]
pub fn embedded_property_bag_ue58_model() -> &'static SourceModel {
    static MODEL: Lazy<SourceModel> = Lazy::new(|| {
        embedded::decode(embedded::UE58_PROPERTY_BAGS)
            .expect("embedded UE 5.8 property-bag model must be valid")
    });
    &MODEL
}

pub(crate) fn embedded_property_bag_ue58_v5_suffix() -> Option<&'static CompiledLayout> {
    static COMPILED: Lazy<Option<CompiledLayout>> = Lazy::new(|| {
        embedded_property_bag_ue58_model()
            .native_layout("FPropertyBagDescriptorV5Suffix")
            .and_then(|layout| CompiledLayout::compile(layout).ok())
    });
    COMPILED.as_ref()
}

pub trait SchemaProvider {
    fn find_struct(&self, path: &ObjectPath) -> Option<&StructSchema>;
    fn find_class(&self, path: &ObjectPath) -> Option<&ClassSchema>;

    fn native_layout(&self, _cpp_name: &str) -> Option<&NativeLayout> {
        None
    }

    fn class_is_a(&self, path: &ObjectPath, base_path: &str) -> bool {
        let mut current = Some(path);
        for _ in 0..64 {
            let Some(path) = current else {
                return false;
            };
            if path.as_str() == base_path {
                return true;
            }
            current = self
                .find_class(path)
                .and_then(|schema| schema.super_path.as_ref());
        }
        false
    }

    /// [`SchemaProvider::find_class`] for a borrowed path. Providers that can look a path up
    /// without building an [`ObjectPath`] override this; the default delegates.
    fn find_class_str(&self, path: &str) -> Option<&ClassSchema> {
        self.find_class(&ObjectPath::new(path))
    }

    /// [`SchemaProvider::class_is_a`] for a borrowed path. The default delegates, so a provider
    /// that overrides `class_is_a` keeps its answer here.
    fn class_is_a_str(&self, path: &str, base_path: &str) -> bool {
        self.class_is_a(&ObjectPath::new(path), base_path)
    }

    /// Whether this provider's answers for `find_struct`, `find_class`, `find_class_str`,
    /// `native_layout`, and both ancestry queries (`class_is_a` and `class_is_a_str`, including
    /// any overridden implementations) are immutable for the entire lifetime of a shared borrow.
    /// Returning `true` allows [`crate::asset::AssetDecodeSession`] to cache schema-derived
    /// dispatch, serialization-validation, and native-tail ancestry facts across exports.
    /// Providers whose schemas or ancestry answers may change must leave this `false`.
    fn has_stable_schemas(&self) -> bool {
        false
    }
}

impl SchemaProvider for SourceModel {
    fn has_stable_schemas(&self) -> bool {
        true
    }

    fn native_layout(&self, cpp_name: &str) -> Option<&NativeLayout> {
        self.native_layouts.get(cpp_name)
    }
    fn find_struct(&self, path: &ObjectPath) -> Option<&StructSchema> {
        if let Some(index) = builtin_schema_index(self) {
            return index
                .structure(path.as_str())
                .and_then(|i| self.structs.get(i));
        }
        self.structs.iter().find(|schema| schema.path == *path)
    }

    fn find_class(&self, path: &ObjectPath) -> Option<&ClassSchema> {
        self.find_class_str(path.as_str())
    }

    fn find_class_str(&self, path: &str) -> Option<&ClassSchema> {
        if let Some(index) = builtin_schema_index(self) {
            return index.class(path).and_then(|i| self.classes.get(i));
        }
        self.classes
            .iter()
            .find(|schema| schema.path.as_str() == path)
    }

    // The same walk as the default `class_is_a`, over borrowed paths.
    fn class_is_a_str(&self, path: &str, base_path: &str) -> bool {
        let mut current = Some(path);
        for _ in 0..64 {
            let Some(path) = current else {
                return false;
            };
            if path == base_path {
                return true;
            }
            current = self
                .find_class_str(path)
                .and_then(|schema| schema.super_path.as_ref())
                .map(ObjectPath::as_str);
        }
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn embedded_model_is_supported_engine_only_evidence() {
        let model = embedded_source_model();
        assert!(model.supports_schema_version());
        assert_eq!(model.engine_version, "5.7");
        assert!(
            model
                .classes
                .iter()
                .all(|schema| !schema.path.as_str().contains("Fixture"))
        );

        let object = model
            .find_class(&ObjectPath::new("/Script/CoreUObject.Object"))
            .expect("generated UObject schema");
        assert_eq!(
            object.serialization,
            vec![
                SerializationOperation::TaggedProperties,
                SerializationOperation::ObjectGuid,
            ]
        );

        let texture = model
            .find_class(&ObjectPath::new("/Script/Engine.Texture2D"))
            .expect("generated Texture2D schema");
        assert_eq!(
            texture.serialization,
            vec![
                SerializationOperation::TaggedProperties,
                SerializationOperation::ObjectGuid,
            ]
        );
        assert!(model.class_is_a(&texture.path, "/Script/CoreUObject.Object"));
        for class_path in [
            "/Script/Engine.StreamableRenderAsset",
            "/Script/Engine.Texture",
            "/Script/Engine.Texture2D",
        ] {
            let class = model
                .find_class(&ObjectPath::new(class_path))
                .expect("generated texture class schema");
            assert!(
                class
                    .fields
                    .iter()
                    .all(|field| !matches!(&field.field_type, FieldType::Unknown { .. })),
                "{class_path} retained an unknown reflected field type"
            );
        }

        let data_table = model
            .find_class(&ObjectPath::new("/Script/Engine.DataTable"))
            .expect("generated DataTable schema");
        assert_eq!(
            data_table.serialization,
            vec![
                SerializationOperation::TaggedProperties,
                SerializationOperation::ObjectGuid,
                SerializationOperation::DataTableRows {
                    row_struct_property: "RowStruct".to_owned()
                }
            ]
        );
        assert!(data_table.fields.iter().any(|field| {
            field.name == "bStripFromClientBuilds" && field.field_type == FieldType::Bool
        }));
        assert!(data_table.fields.iter().any(|field| {
            field.name == "RowStructPathName"
                && field.field_type
                    == FieldType::Struct {
                        path: ObjectPath::new("/Script/CoreUObject.TopLevelAssetPath"),
                    }
        }));
        assert!(model.class_is_a(
            &ObjectPath::new("/Script/Engine.PrimaryDataAsset"),
            "/Script/Engine.DataAsset"
        ));

        let curve_table = model
            .find_class(&ObjectPath::new("/Script/Engine.CurveTable"))
            .expect("generated CurveTable schema");
        assert_eq!(
            curve_table.serialization,
            vec![
                SerializationOperation::TaggedProperties,
                SerializationOperation::ObjectGuid,
                SerializationOperation::CurveTableRows,
            ]
        );

        let string_table = model
            .find_class(&ObjectPath::new("/Script/Engine.StringTable"))
            .expect("generated StringTable schema");
        assert_eq!(
            string_table.serialization,
            vec![
                SerializationOperation::TaggedProperties,
                SerializationOperation::ObjectGuid,
                SerializationOperation::StringTableData,
            ]
        );

        let user_defined_enum = model
            .find_class(&ObjectPath::new("/Script/Engine.UserDefinedEnum"))
            .expect("generated UserDefinedEnum schema");
        assert_eq!(
            user_defined_enum.serialization,
            vec![
                SerializationOperation::TaggedProperties,
                SerializationOperation::ObjectGuid,
                SerializationOperation::EnumData,
            ]
        );

        let user_defined_struct = model
            .find_class(&ObjectPath::new("/Script/CoreUObject.UserDefinedStruct"))
            .expect("generated UserDefinedStruct schema");
        assert_eq!(
            user_defined_struct.serialization,
            vec![
                SerializationOperation::TaggedProperties,
                SerializationOperation::ObjectGuid,
                SerializationOperation::StructDefinition,
                SerializationOperation::StructFlags,
                SerializationOperation::StructDefaultInstance,
            ]
        );

        let skeleton = model
            .find_class(&ObjectPath::new("/Script/Engine.Skeleton"))
            .expect("generated Skeleton schema");
        assert_eq!(
            skeleton.serialization,
            vec![
                SerializationOperation::TaggedProperties,
                SerializationOperation::ObjectGuid,
                SerializationOperation::SkeletonReferenceBones,
            ]
        );

        let anim_sequence = model
            .find_class(&ObjectPath::new("/Script/Engine.AnimSequence"))
            .expect("generated AnimSequence schema");
        assert_eq!(
            anim_sequence.serialization,
            vec![
                SerializationOperation::TaggedProperties,
                SerializationOperation::ObjectGuid,
                SerializationOperation::AnimationSkeletonGuid,
                SerializationOperation::AnimSequenceUncookedData,
            ]
        );
        for class_path in [
            "/Script/Engine.AnimationAsset",
            "/Script/Engine.AnimSequenceBase",
            "/Script/Engine.AnimSequence",
        ] {
            let class = model
                .find_class(&ObjectPath::new(class_path))
                .expect("generated animation class schema");
            assert!(
                class
                    .fields
                    .iter()
                    .all(|field| !matches!(&field.field_type, FieldType::Unknown { .. })),
                "{class_path} retained an unknown reflected field type"
            );
        }
    }
}

#[cfg(test)]
mod schema_index_tests {
    use super::*;

    #[test]
    fn indexed_builtin_lookups_return_the_original_first_schema() {
        let model = embedded_source_model();
        for class in &model.classes {
            let expected = model
                .classes
                .iter()
                .find(|value| value.path == class.path)
                .unwrap();
            assert!(std::ptr::eq(
                model.find_class(&class.path).unwrap(),
                expected
            ));
        }
        for structure in &model.structs {
            let expected = model
                .structs
                .iter()
                .find(|value| value.path == structure.path)
                .unwrap();
            assert!(std::ptr::eq(
                model.find_struct(&structure.path).unwrap(),
                expected
            ));
        }
        for path in [
            String::new(),
            "/".into(),
            "/Script/Fixture.Unknown".into(),
            "x".repeat(1_000_000),
        ] {
            let path = ObjectPath::new(path);
            assert!(model.find_class(&path).is_none());
            assert!(model.find_struct(&path).is_none());
        }
    }

    #[test]
    fn length_buckets_return_the_first_matching_index() {
        let keys = ["bb", "a", "bb", "", "ccc", "a", "dd"];
        let buckets = LengthBuckets::new(keys.into_iter());
        for key in keys {
            assert_eq!(buckets.get(key), keys.iter().position(|k| *k == key));
        }
        for missing in ["b", "ab", "cccc", "x".repeat(10_000).as_str()] {
            assert_eq!(buckets.get(missing), None);
        }
        let empty = LengthBuckets::new(std::iter::empty());
        assert_eq!(empty.get(""), None);
        assert_eq!(empty.get("a"), None);
    }

    #[test]
    fn indexed_builtin_ancestry_matches_a_linear_scan() {
        let model = embedded_source_model();
        // A clone is not the embedded model, so it answers every query by scanning vectors.
        let scanned = model.clone();
        assert!(builtin_schema_index(&scanned).is_none());
        let mut paths: Vec<&str> = model.classes.iter().map(|c| c.path.as_str()).collect();
        paths.extend(model.structs.iter().map(|s| s.path.as_str()));
        paths.extend(["", "/Script/Fixture.Unknown", "/Script/CoreUObject.Object"]);
        for path in &paths {
            assert_eq!(
                model.find_class_str(path).map(|c| &c.path),
                scanned.find_class_str(path).map(|c| &c.path)
            );
            for base in &paths {
                assert_eq!(
                    model.class_is_a_str(path, base),
                    scanned.class_is_a_str(path, base),
                    "{path} is-a {base}"
                );
                assert_eq!(
                    model.class_is_a(&ObjectPath::new(*path), base),
                    scanned.class_is_a(&ObjectPath::new(*path), base),
                    "{path} is-a {base}"
                );
            }
        }
    }

    fn same_compiled(left: &CompiledLayout, right: &CompiledLayout) -> bool {
        match (left, right) {
            (CompiledLayout::String, CompiledLayout::String)
            | (CompiledLayout::Name, CompiledLayout::Name)
            | (CompiledLayout::Int64, CompiledLayout::Int64)
            | (CompiledLayout::Int32, CompiledLayout::Int32)
            | (CompiledLayout::Float, CompiledLayout::Float)
            | (CompiledLayout::Double, CompiledLayout::Double)
            | (CompiledLayout::Bool, CompiledLayout::Bool)
            | (CompiledLayout::UInt8, CompiledLayout::UInt8) => true,
            (CompiledLayout::Padding { bytes: a }, CompiledLayout::Padding { bytes: b }) => a == b,
            (
                CompiledLayout::Record {
                    fields: a,
                    non_padding_count: a_count,
                },
                CompiledLayout::Record {
                    fields: b,
                    non_padding_count: b_count,
                },
            ) => {
                a_count == b_count
                    && a.len() == b.len()
                    && a.iter().zip(b.iter()).all(|(a, b)| {
                        std::ptr::eq(a.name, b.name) && same_compiled(&a.layout, &b.layout)
                    })
            }
            (
                CompiledLayout::Array {
                    element: a,
                    min_element_size: a_size,
                    fixed: a_fixed,
                },
                CompiledLayout::Array {
                    element: b,
                    min_element_size: b_size,
                    fixed: b_fixed,
                },
            ) => a_size == b_size && a_fixed == b_fixed && same_compiled(a, b),
            (
                CompiledLayout::SizedArray {
                    stride: a_stride,
                    element: a,
                    min_element_size: a_size,
                },
                CompiledLayout::SizedArray {
                    stride: b_stride,
                    element: b,
                    min_element_size: b_size,
                },
            ) => a_stride == b_stride && a_size == b_size && same_compiled(a, b),
            (
                CompiledLayout::Map {
                    key: a_key,
                    value: a_value,
                    min_entry_size: a_size,
                },
                CompiledLayout::Map {
                    key: b_key,
                    value: b_value,
                    min_entry_size: b_size,
                },
            ) => a_size == b_size && same_compiled(a_key, b_key) && same_compiled(a_value, b_value),
            _ => false,
        }
    }

    #[test]
    fn lazily_compiled_layouts_match_eager_compilation() {
        let model = embedded_source_model();
        for (name, layout) in &model.native_layouts {
            let eager = CompiledLayout::compile(layout).ok();
            let lazy = embedded_compiled_layout(name);
            match (&eager, lazy) {
                (Some(eager), Some(lazy)) => assert!(same_compiled(eager, lazy), "{name}"),
                (None, None) => {}
                _ => panic!("{name}: lazy and eager compilation disagree"),
            }
            assert_eq!(
                is_validated_embedded_layout(layout),
                eager.is_some(),
                "{name}"
            );
            // Same contents at another address are not the embedded layout.
            assert!(!is_validated_embedded_layout(&layout.clone()), "{name}");
            // A second lookup returns the cached compilation.
            assert_eq!(
                lazy.map(std::ptr::from_ref),
                embedded_compiled_layout(name).map(std::ptr::from_ref)
            );
        }
        for name in ["", "/Script/CoreUObject.Unknown", &"x".repeat(1_000_000)] {
            assert!(embedded_compiled_layout(name).is_none());
        }
    }

    #[test]
    fn custom_models_keep_vector_order_duplicates_and_mutation_behavior() {
        let mut model = embedded_source_model().clone();
        assert!(builtin_schema_index(&model).is_none());
        let mut class = model.classes[0].clone();
        class.cpp_name = "FirstShadow".into();
        model.classes.insert(0, class.clone());
        model.classes.reverse();
        model.classes.insert(0, class);
        let path = model.classes[0].path.clone();
        assert_eq!(model.find_class(&path).unwrap().cpp_name, "FirstShadow");
        model.classes[0].cpp_name = "ChangedAfterLookup".into();
        assert_eq!(
            model.find_class(&path).unwrap().cpp_name,
            "ChangedAfterLookup"
        );
        let mut structure = model.structs[0].clone();
        structure.cpp_name = "FirstStructShadow".into();
        model.structs.insert(0, structure.clone());
        model.structs.reverse();
        model.structs.insert(0, structure);
        let path = model.structs[0].path.clone();
        assert_eq!(
            model.find_struct(&path).unwrap().cpp_name,
            "FirstStructShadow"
        );
        model.structs[0].cpp_name = "ChangedStructAfterLookup".into();
        assert_eq!(
            model.find_struct(&path).unwrap().cpp_name,
            "ChangedStructAfterLookup"
        );
    }
}

#[cfg(test)]
mod cold_init_probe {
    use super::*;

    /// Cold-start cost of the embedded model, its first class lookup and its first compiled
    /// layout. Run alone in a fresh process:
    /// `cargo test --release -p uasset-parser --lib cold_init_probe -- --ignored --exact`.
    #[test]
    #[ignore = "timing probe; run alone in a fresh process"]
    fn cold_init_probe() {
        let start = std::time::Instant::now();
        let model = embedded_source_model();
        let model_done = start.elapsed();
        let class = model.find_class_str("/Script/Engine.Actor");
        let class_done = start.elapsed();
        let layout = embedded_compiled_layout("/Script/CoreUObject.Box");
        let layout_done = start.elapsed();
        assert!(class.is_some() && layout.is_some());
        println!(
            "COLD_INIT model_us={} class_us={} layout_us={}",
            model_done.as_nanos() / 1000,
            class_done.as_nanos() / 1000,
            layout_done.as_nanos() / 1000
        );
    }
}
