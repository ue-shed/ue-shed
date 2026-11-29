//! Schema-provider seam for reflected class and struct shapes.

use once_cell::sync::Lazy;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

use crate::native::{CompiledLayout, NativeLayout};
use crate::package::ObjectPath;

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
    serde_json::from_str(include_str!("../source-models/ue57-data-assets.json"))
        .expect("embedded UE 5.7 source model must be valid")
});

/// Returns the source-derived UE 5.7 model compiled into the portable parser.
///
/// The committed model contains engine declarations only. Project and fixture models remain
/// explicit inputs to conformance or host code and are never silently baked into the parser.
#[must_use]
pub fn embedded_source_model() -> &'static SourceModel {
    &DEFAULT_SOURCE_MODEL
}

// Only the immutable embedded model can retain this index. Public custom models keep scans.
struct BuiltinSchemaIndex {
    /// Schemas bucketed by path length, in model order, so a lookup compares only paths of
    /// the same length and returns the first schema a vector scan would find.
    classes: Vec<Vec<(&'static str, usize)>>,
    structs: Vec<Vec<(&'static str, usize)>>,
    longest_class: usize,
    longest_struct: usize,
    /// Sorted addresses of the embedded native layouts that pass [`NativeLayout`] validation,
    /// so decoding them can skip revalidating an immutable layout on every export.
    validated_layouts: Box<[usize]>,
    /// Pre-validated, pre-sized native layouts bucketed by key length for direct decoding into
    /// `PropertyValue` without `BTreeMap` lookups or `NativeValue` intermediates.
    compiled_layouts: Vec<Vec<(&'static str, CompiledLayout)>>,
    longest_compiled_layout: usize,
}
static BUILTIN_SCHEMA_INDEX: Lazy<BuiltinSchemaIndex> = Lazy::new(|| {
    let model = &*DEFAULT_SOURCE_MODEL;
    let mut classes: Vec<Vec<(&'static str, usize)>> = Vec::new();
    let mut structs: Vec<Vec<(&'static str, usize)>> = Vec::new();
    for (i, value) in model.classes.iter().enumerate() {
        let path = value.path.as_str();
        if classes.len() <= path.len() {
            classes.resize_with(path.len() + 1, Vec::new);
        }
        classes[path.len()].push((path, i));
    }
    for (i, value) in model.structs.iter().enumerate() {
        let path = value.path.as_str();
        if structs.len() <= path.len() {
            structs.resize_with(path.len() + 1, Vec::new);
        }
        structs[path.len()].push((path, i));
    }
    let mut validated_layouts = Vec::with_capacity(model.native_layouts.len());
    let mut compiled_layouts: Vec<Vec<(&'static str, CompiledLayout)>> = Vec::new();
    for (name, layout) in &model.native_layouts {
        if let Ok(compiled) = CompiledLayout::compile(layout) {
            validated_layouts.push(std::ptr::from_ref(layout).addr());
            let key = name.as_str();
            if compiled_layouts.len() <= key.len() {
                compiled_layouts.resize_with(key.len() + 1, Vec::new);
            }
            compiled_layouts[key.len()].push((key, compiled));
        }
    }
    validated_layouts.sort_unstable();
    BuiltinSchemaIndex {
        longest_class: classes.len().saturating_sub(1),
        longest_struct: structs.len().saturating_sub(1),
        classes,
        structs,
        validated_layouts: validated_layouts.into_boxed_slice(),
        longest_compiled_layout: compiled_layouts.len().saturating_sub(1),
        compiled_layouts,
    }
});
impl BuiltinSchemaIndex {
    fn lookup(entries: &[Vec<(&str, usize)>], path: &str) -> Option<usize> {
        entries
            .get(path.len())?
            .iter()
            .find(|(key, _)| *key == path)
            .map(|(_, index)| *index)
    }
    fn class(&self, path: &str) -> Option<usize> {
        if path.len() > self.longest_class {
            None
        } else {
            Self::lookup(&self.classes, path)
        }
    }
    fn structure(&self, path: &str) -> Option<usize> {
        if path.len() > self.longest_struct {
            None
        } else {
            Self::lookup(&self.structs, path)
        }
    }
    fn compiled_layout(&self, cpp_name: &str) -> Option<&CompiledLayout> {
        if cpp_name.len() > self.longest_compiled_layout {
            return None;
        }
        self.compiled_layouts
            .get(cpp_name.len())?
            .iter()
            .find(|(key, _)| *key == cpp_name)
            .map(|(_, compiled)| compiled)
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

/// Returns the pre-validated, pre-sized compiled layout for an embedded model entry.
#[inline]
pub(crate) fn embedded_compiled_layout(cpp_name: &str) -> Option<&'static CompiledLayout> {
    BUILTIN_SCHEMA_INDEX.compiled_layout(cpp_name)
}

/// Whether `layout` is one of the embedded model's own layouts and has already passed the
/// validation [`crate::native::decode_native`] performs. The embedded model is immutable, so
/// identity proves the layout is unchanged since it was validated.
pub(crate) fn is_validated_embedded_layout(layout: &NativeLayout) -> bool {
    Lazy::get(&DEFAULT_SOURCE_MODEL).is_some()
        && BUILTIN_SCHEMA_INDEX
            .validated_layouts
            .binary_search(&std::ptr::from_ref(layout).addr())
            .is_ok()
}

/// Source-derived UE 5.8 property-bag fragments whose framing differs from the baseline.
#[must_use]
#[expect(
    clippy::expect_used,
    reason = "the model is compiled in and the UE 5.8 property-bag tests load it, so a bad model fails CI"
)]
pub fn embedded_property_bag_ue58_model() -> &'static SourceModel {
    static MODEL: Lazy<SourceModel> = Lazy::new(|| {
        serde_json::from_str(include_str!("../source-models/ue58-property-bags.json"))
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
