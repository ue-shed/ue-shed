//! Archetype resolution for saved exports: the effective value of a property an export did not
//! save.
//!
//! Unreal saves an object's properties as a delta against its archetype, and an editor package
//! does not record which object that is (`FObjectExport::TemplateIndex` is written only when
//! cooking). The engine finds it again on load with `UObject::GetArchetypeFromRequiredInfo` and
//! `UBlueprintGeneratedClass::FindArchetype`. This module follows the same rules over saved
//! packages:
//!
//! 1. a class default object's archetype is its super class's default object;
//! 2. any other object looks in its outer's archetype for a subobject with its own name and class;
//! 3. failing that, an inheritable component template (`RF_InheritableComponentTemplate`) held by
//!    a class looks for the same name in the Blueprint super classes;
//! 4. otherwise the class of the outer's archetype is searched, most derived Blueprint class
//!    first: its construction script node of that variable name, else its inherited component
//!    override, else a subobject of the class itself;
//! 5. and when nothing matches, the archetype is the default object of the object's own class.
//!
//! A chain ends at a native class, whose defaults live in engine or project code and not in any
//! package. That end is reported, never guessed: a property no link saved is "at the native
//! default", and callers that know that default supply it themselves.
//!
//! Nothing here touches the filesystem. Callers hand in a [`PackageProvider`] that maps a long
//! package name to parsed bytes, so the same resolver serves native IO and WebAssembly.

use alloc::sync::Arc;
use std::collections::{BTreeSet, HashMap};
use std::rc::Rc;

use uasset_parser::Package;
use uasset_parser::archive::NameRef;
use uasset_parser::asset::{
    AssetDecodeContext, AssetErrorKind, PropertyDecodeFilter, decode_export,
};
use uasset_parser::package::{Export, PackageIndex};
use uasset_parser::property::{PropertyRecord, PropertyStream, PropertyValue};
use uasset_parser::schema::embedded_source_model;

use crate::query::asset_property_stream;

/// `RF_ClassDefaultObject`.
const RF_CLASS_DEFAULT_OBJECT: u32 = 0x0000_0010;
/// `RF_DefaultSubObject`: created by a class constructor, or instanced from such a template.
const RF_DEFAULT_SUB_OBJECT: u32 = 0x0004_0000;
/// `RF_InheritableComponentTemplate`.
const RF_INHERITABLE_COMPONENT_TEMPLATE: u32 = 0x0040_0000;
/// Archetype chains and class hierarchies deeper than this are reported as unresolved.
const DEPTH_LIMIT: usize = 64;

const SCS_CLASS: &str = "/Script/Engine.SimpleConstructionScript";
const ICH_CLASS: &str = "/Script/Engine.InheritableComponentHandler";
const LEVEL_SCRIPT_ACTOR_CLASS: &str = "/Script/Engine.LevelScriptActor";
const CLASS_CLASS: &str = "/Script/CoreUObject.Class";

/// Properties the resolver itself reads from Blueprint classes, construction scripts and
/// inherited component handlers.
const STRUCTURAL_PROPERTIES: [&str; 9] = [
    "SimpleConstructionScript",
    "InheritableComponentHandler",
    "AllNodes",
    "InternalVariableName",
    "ComponentTemplate",
    "Records",
    "ComponentKey",
    "SCSVariableName",
    "AssociatedGuid",
];

/// One parsed package and the bytes its exports are decoded from.
#[derive(Debug)]
pub struct LoadedPackage {
    /// The long package name the provider resolved, such as `/Game/Maps/L_Town`.
    pub name: String,
    pub package: Package,
    pub bytes: Vec<u8>,
}

/// Finds packages by long package name. `None` means the package is missing or unreadable; the
/// resolver reports the chain as unresolved at that point.
pub trait PackageProvider {
    fn load(&self, package_name: &str) -> Option<Arc<LoadedPackage>>;
}

/// One export of one loaded package.
#[derive(Clone, Debug)]
pub struct ObjectHandle {
    pub package: Arc<LoadedPackage>,
    pub export: usize,
}

impl ObjectHandle {
    #[must_use]
    pub fn new(package: Arc<LoadedPackage>, export: usize) -> Self {
        Self { package, export }
    }

    #[must_use]
    pub fn export(&self) -> &Export {
        &self.package.package.exports[self.export]
    }

    /// The export's object path as the package saved it.
    #[must_use]
    pub fn object_path(&self) -> &str {
        self.export().object_path.as_str()
    }

    /// The export's own name, with its number suffix.
    #[must_use]
    pub fn name(&self) -> String {
        export_name(&self.package.package, self.export())
    }

    fn key(&self) -> (usize, usize) {
        (Arc::as_ptr(&self.package) as usize, self.export)
    }

    fn same(&self, other: &Self) -> bool {
        self.key() == other.key()
    }
}

/// The class of an export, or the super class of a class.
#[derive(Clone, Debug)]
pub enum ClassRef {
    /// A class compiled into the engine or the project (`/Script/Engine.BoxComponent`).
    Native(String),
    /// A class saved as an export: a Blueprint generated class.
    Blueprint(ObjectHandle),
    Unresolved(Unresolved),
}

impl ClassRef {
    /// The class's object path.
    #[must_use]
    pub fn path(&self) -> &str {
        match self {
            Self::Native(path) => path,
            Self::Blueprint(handle) => handle.object_path(),
            Self::Unresolved(unresolved) => &unresolved.path,
        }
    }
}

/// Why a reference could not be followed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UnresolvedReason {
    /// The provider has no package of that name.
    MissingPackage,
    /// The package loaded but holds no export at that path.
    MissingExport,
    /// A class export has no default object in its package.
    MissingClassDefault,
    /// The saved reference is not one the engine could have written here.
    Malformed,
    /// The hierarchy is deeper than the resolver follows.
    DepthLimit,
    /// The object's saved properties need a newer package version than it was saved with
    /// (tagged properties before UE 4.27), so what it saved is unknown.
    UnsupportedVersion,
    /// The object's saved properties do not decode, so what it saved is unknown.
    DecodeFailed,
}

/// A reference the resolver could not follow, by object path.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Unresolved {
    pub path: String,
    pub reason: UnresolvedReason,
}

/// How an archetype was found. Each variant is one branch of the engine's lookup.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ArchetypeVia {
    /// A subobject of the outer's archetype with the same name.
    OuterArchetypeSubobject,
    /// The component template of a construction script node with this variable name.
    ConstructionScriptTemplate,
    /// A Blueprint class's override of a component it inherits.
    InheritedComponentOverride,
    /// An object held directly by a Blueprint class, such as an add-component template.
    ClassSubobject,
    /// The same-named template in a Blueprint super class, for an inherited component override.
    SuperClassTemplate,
    /// The default object of the object's own class.
    ClassDefault,
    /// The default object of the super class, for a class default object.
    SuperClassDefault,
}

/// Whether the archetype's class was proven to be the object's class or one derived from it, as
/// the engine requires. Saved packages record Blueprint parents but not the native hierarchy, so
/// two different native classes cannot be compared.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ClassCheck {
    Proven,
    /// Both classes are native and differ. The link is kept; the engine would drop it only if
    /// the classes are unrelated.
    NativeClassesNotComparable,
}

/// One archetype in a chain.
#[derive(Clone, Debug)]
pub struct ArchetypeLink {
    pub object: ObjectHandle,
    pub via: ArchetypeVia,
    pub class_check: ClassCheck,
}

/// Where an archetype chain stops.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ChainEnd {
    /// The next archetype is native and its values are not in any package.
    ///
    /// With `constructed` false it is the default object of `class_path`, so an unsaved property
    /// has that class's default. With `constructed` true the last object in the chain is a
    /// default subobject (`RF_DefaultSubObject`): a native constructor created its archetype and
    /// may have given it values that differ from the class default.
    NativeDefault {
        class_path: String,
        constructed: bool,
    },
    /// The chain could not be followed further, so properties no link saved are unknown.
    Unresolved(Unresolved),
}

/// An object's archetypes, nearest first, and where they stop.
#[derive(Clone, Debug)]
pub struct ArchetypeChain {
    pub links: Vec<ArchetypeLink>,
    pub end: ChainEnd,
}

/// A property value found on an object or one of its archetypes.
#[derive(Clone, Debug)]
pub struct ResolvedValue {
    /// The export that saved the value.
    pub owner: ObjectHandle,
    /// 0 when the object saved it itself, otherwise the 1-based position in its chain.
    pub depth: usize,
    /// How the owning archetype was found. `None` at depth 0.
    pub via: Option<ArchetypeVia>,
    pub value: PropertyValue,
}

/// The result of looking a property up through an archetype chain.
#[derive(Clone, Debug)]
pub enum Resolved {
    Saved(Box<ResolvedValue>),
    /// No package saves the property. See [`ChainEnd::NativeDefault`] for what `constructed`
    /// says about its value.
    NativeDefault {
        class_path: String,
        constructed: bool,
    },
    /// The chain broke before the property was found.
    Unresolved(Unresolved),
}

impl Resolved {
    #[must_use]
    pub fn saved(&self) -> Option<&ResolvedValue> {
        match self {
            Self::Saved(value) => Some(value),
            _ => None,
        }
    }

    #[must_use]
    pub fn value(&self) -> Option<&PropertyValue> {
        self.saved().map(|saved| &saved.value)
    }
}

/// One leaf of [`ArchetypeResolver::resolve_tree`]: a dotted property path and its value.
#[derive(Clone, Debug)]
pub struct ResolvedLeaf {
    pub path: String,
    pub resolved: Resolved,
}

#[derive(Clone, Debug)]
enum Archetype {
    Object(ArchetypeLink),
    End(ChainEnd),
}

struct NameFilter {
    names: BTreeSet<String>,
}

impl PropertyDecodeFilter for NameFilter {
    fn decode(&self, package: &Package, record: &PropertyRecord) -> bool {
        package
            .resolve_name_str(record.name)
            .is_none_or(|name| self.names.contains(&name.to_ascii_lowercase()))
    }

    fn depends_only_on_record_header(&self) -> bool {
        true
    }

    fn omit_unrequested_records(&self) -> bool {
        true
    }

    fn may_decode_tag(&self, package: &Package, name: NameRef, _top_type: NameRef) -> bool {
        package
            .resolve_name_str(name)
            .is_none_or(|name| self.names.contains(&name.to_ascii_lowercase()))
    }

    /// Names choose top-level properties; a chosen struct keeps every member.
    fn applies_to_nested_streams(&self) -> bool {
        false
    }
}

/// A construction script node: the variable name instances use and the template they copy.
struct ScsNode {
    variable_name: String,
    template: Option<ObjectHandle>,
}

/// One `FComponentOverrideRecord` of an inheritable component handler.
struct OverrideRecord {
    variable_name: String,
    has_guid: bool,
    template: Option<ObjectHandle>,
}

#[derive(Default)]
struct ClassStructure {
    /// `None` when the class has no construction script.
    scs_nodes: Option<Vec<ScsNode>>,
    /// `None` when the class has no inheritable component handler.
    overrides: Option<Vec<OverrideRecord>>,
}

/// An export's own saved properties: `Ok(None)` when it does not decode to a property object,
/// `Err` when its properties could not be read, so what it saved is unknown.
type Decoded = Result<Option<Rc<PropertyStream>>, UnresolvedReason>;

/// Resolves archetypes and inherited property values across packages.
///
/// A resolver is cheap to create and memoizes everything it decodes; use one per unit of work
/// (one map, one query) and share the [`PackageProvider`] between them.
pub struct ArchetypeResolver<'a> {
    provider: &'a dyn PackageProvider,
    filter: Option<NameFilter>,
    properties: HashMap<(usize, usize), Decoded>,
    archetypes: HashMap<(usize, usize), Archetype>,
    structures: HashMap<(usize, usize), Result<Rc<ClassStructure>, Unresolved>>,
    /// Every package an entry above is keyed by, kept alive so its address is never reused by
    /// another package while this resolver remembers it.
    pinned: HashMap<usize, Arc<LoadedPackage>>,
}

impl<'a> ArchetypeResolver<'a> {
    /// A resolver that decodes every property of the exports it visits.
    #[must_use]
    pub fn new(provider: &'a dyn PackageProvider) -> Self {
        Self {
            provider,
            filter: None,
            properties: HashMap::new(),
            archetypes: HashMap::new(),
            structures: HashMap::new(),
            pinned: HashMap::new(),
        }
    }

    /// A resolver that decodes only the named top-level properties, plus the ones it reads
    /// itself. A named struct, array or map is decoded whole. Lookups of any other property
    /// report it as not saved.
    #[must_use]
    pub fn with_properties(provider: &'a dyn PackageProvider, names: &[&str]) -> Self {
        let names = names
            .iter()
            .chain(STRUCTURAL_PROPERTIES.iter())
            .map(|name| name.to_ascii_lowercase())
            .collect();
        Self {
            filter: Some(NameFilter { names }),
            ..Self::new(provider)
        }
    }

    /// The object's own saved properties, or `None` when its export does not decode to a
    /// property object or its properties could not be read. See [`Self::decoded`].
    pub fn properties(&mut self, object: &ObjectHandle) -> Option<Rc<PropertyStream>> {
        self.decoded(object).ok().flatten()
    }

    /// The object's own saved properties: `Ok(None)` when its export does not decode to a
    /// property object, and an [`Unresolved`] naming the object when its properties could not
    /// be read, such as tagged properties saved before UE 4.27.
    pub fn decoded(
        &mut self,
        object: &ObjectHandle,
    ) -> Result<Option<Rc<PropertyStream>>, Unresolved> {
        self.decode_cached(object).map_err(|reason| Unresolved {
            path: object.object_path().to_owned(),
            reason,
        })
    }

    fn decode_cached(&mut self, object: &ObjectHandle) -> Decoded {
        if let Some(cached) = self.properties.get(&object.key()) {
            return cached.clone();
        }
        self.pin(object);
        let loaded = &object.package;
        let context = AssetDecodeContext {
            source: &loaded.bytes,
            package: &loaded.package,
            schemas: embedded_source_model(),
            property_filter: self
                .filter
                .as_ref()
                .map(|filter| filter as &dyn PropertyDecodeFilter),
        };
        let stream = match decode_export(object.export(), &context) {
            Ok(decoded) => Ok(decoded
                .as_ref()
                .and_then(asset_property_stream)
                .cloned()
                .map(Rc::new)),
            Err(error) if error.kind() == AssetErrorKind::UnsupportedVersion => {
                Err(UnresolvedReason::UnsupportedVersion)
            }
            Err(_) => Err(UnresolvedReason::DecodeFailed),
        };
        self.properties.insert(object.key(), stream.clone());
        stream
    }

    fn pin(&mut self, object: &ObjectHandle) {
        self.pinned
            .entry(object.key().0)
            .or_insert_with(|| Arc::clone(&object.package));
    }

    /// The class of an export.
    pub fn class_of(&self, object: &ObjectHandle) -> ClassRef {
        match object.export().class_index {
            PackageIndex::Null => ClassRef::Native(CLASS_CLASS.to_owned()),
            index => self.class_ref(&object.package, index),
        }
    }

    /// The super class of a Blueprint class.
    pub fn super_of(&self, class: &ObjectHandle) -> ClassRef {
        match class.export().super_index {
            PackageIndex::Null => ClassRef::Unresolved(Unresolved {
                path: class.object_path().to_owned(),
                reason: UnresolvedReason::Malformed,
            }),
            index => self.class_ref(&class.package, index),
        }
    }

    /// The first native class at or above `class`, which decides what a Blueprint class is.
    pub fn native_base(&self, class: &ClassRef) -> ClassRef {
        let mut class = class.clone();
        for _ in 0..DEPTH_LIMIT {
            match class {
                ClassRef::Blueprint(handle) => class = self.super_of(&handle),
                other => return other,
            }
        }
        ClassRef::Unresolved(Unresolved {
            path: class.path().to_owned(),
            reason: UnresolvedReason::DepthLimit,
        })
    }

    /// Follows a saved object reference to the export it names, in this package or another.
    pub fn follow(&self, from: &ObjectHandle, index: PackageIndex) -> Option<ObjectHandle> {
        match index {
            PackageIndex::Null => None,
            PackageIndex::Export(export) => {
                let export = usize::try_from(export).ok()?;
                (export < from.package.package.exports.len())
                    .then(|| ObjectHandle::new(Arc::clone(&from.package), export))
            }
            PackageIndex::Import(_) => match self.class_ref(&from.package, index) {
                ClassRef::Blueprint(handle) => Some(handle),
                _ => None,
            },
        }
    }

    /// The object's archetypes, nearest first.
    pub fn chain(&mut self, object: &ObjectHandle) -> ArchetypeChain {
        let mut links = Vec::new();
        let mut current = object.clone();
        loop {
            if links.len() >= DEPTH_LIMIT {
                return ArchetypeChain {
                    links,
                    end: ChainEnd::Unresolved(Unresolved {
                        path: current.object_path().to_owned(),
                        reason: UnresolvedReason::DepthLimit,
                    }),
                };
            }
            match self.archetype_of(&current, 0) {
                Archetype::Object(link) => {
                    current = link.object.clone();
                    links.push(link);
                }
                Archetype::End(end) => return ArchetypeChain { links, end },
            }
        }
    }

    /// The effective value of a property: the object's own saved value, else the nearest
    /// archetype's.
    pub fn resolve(&mut self, object: &ObjectHandle, name: &str) -> Resolved {
        self.resolve_path(object, &[name])
    }

    /// The effective value of a member of a struct property, such as
    /// `["BodyInstance", "CollisionProfileName"]`.
    ///
    /// Unreal saves a tagged struct member by member against the archetype's struct, so each
    /// member is looked up on its own: a link that saved the struct without this member does not
    /// stop the search. Members of containers are not deltas and are not reachable here.
    ///
    /// An object on the way whose properties could not be read stops the search: it may have
    /// saved the value, so the result is [`Resolved::Unresolved`] naming it, never a default.
    pub fn resolve_path(&mut self, object: &ObjectHandle, path: &[&str]) -> Resolved {
        match self.saved_path(object, path) {
            Ok(Some(value)) => {
                return Resolved::Saved(Box::new(ResolvedValue {
                    owner: object.clone(),
                    depth: 0,
                    via: None,
                    value,
                }));
            }
            Ok(None) => {}
            Err(unresolved) => return Resolved::Unresolved(unresolved),
        }
        let chain = self.chain(object);
        for (index, link) in chain.links.iter().enumerate() {
            match self.saved_path(&link.object, path) {
                Ok(Some(value)) => {
                    return Resolved::Saved(Box::new(ResolvedValue {
                        owner: link.object.clone(),
                        depth: index + 1,
                        via: Some(link.via),
                        value,
                    }));
                }
                Ok(None) => {}
                Err(unresolved) => return Resolved::Unresolved(unresolved),
            }
        }
        match chain.end {
            ChainEnd::NativeDefault {
                class_path,
                constructed,
            } => Resolved::NativeDefault {
                class_path,
                constructed,
            },
            ChainEnd::Unresolved(unresolved) => Resolved::Unresolved(unresolved),
        }
    }

    /// The effective value at `path`, with a tagged struct expanded member by member.
    ///
    /// Each leaf is a member some link saved, found on the nearest link that saved it, so one
    /// struct can mix members from the object and from several archetypes. A path nothing saved
    /// is one leaf reporting where the chain ended.
    pub fn resolve_tree(&mut self, object: &ObjectHandle, path: &[&str]) -> Vec<ResolvedLeaf> {
        let chain = self.chain(object);
        let mut leaves = Vec::new();
        let path: Vec<String> = path.iter().map(|name| (*name).to_owned()).collect();
        self.collect_leaves(object, &chain, &path, 0, &mut leaves);
        leaves
    }

    fn collect_leaves(
        &mut self,
        object: &ObjectHandle,
        chain: &ArchetypeChain,
        path: &[String],
        depth: usize,
        leaves: &mut Vec<ResolvedLeaf>,
    ) {
        let names: Vec<&str> = path.iter().map(String::as_str).collect();
        let objects = std::iter::once(object).chain(chain.links.iter().map(|link| &link.object));
        let mut nearest = None;
        let mut members: Vec<String> = Vec::new();
        // The first object whose properties could not be read. Nothing past it is searched:
        // it may have saved the value, or members of a struct no nearer object saved.
        let mut unreadable = None;
        for (index, candidate) in objects.enumerate() {
            let value = match self.saved_path(candidate, &names) {
                Ok(Some(value)) => value,
                Ok(None) => continue,
                Err(unresolved) => {
                    unreadable = Some(unresolved);
                    break;
                }
            };
            if let PropertyValue::Struct(stream) = &value {
                let package = &candidate.package.package;
                for record in &stream.records {
                    if let Some(name) = package.resolve_name_cow(record.name)
                        && !members.iter().any(|member| same_name(member, &name))
                    {
                        members.push(name.into_owned());
                    }
                }
            }
            if nearest.is_none() {
                nearest = Some((index, candidate.clone(), value));
            }
        }
        let joined = path.join(".");
        match nearest {
            Some((_, _, PropertyValue::Struct(_))) if depth < DEPTH_LIMIT => {
                for member in members {
                    let mut child = path.to_vec();
                    child.push(member);
                    self.collect_leaves(object, chain, &child, depth + 1, leaves);
                }
                // Members only an unreadable object, or an archetype past where the chain
                // broke, saved are unknown.
                let unknown = unreadable.or_else(|| match &chain.end {
                    ChainEnd::Unresolved(unresolved) => Some(unresolved.clone()),
                    ChainEnd::NativeDefault { .. } => None,
                });
                if let Some(unresolved) = unknown {
                    leaves.push(ResolvedLeaf {
                        path: joined,
                        resolved: Resolved::Unresolved(unresolved),
                    });
                }
            }
            Some((index, owner, value)) => leaves.push(ResolvedLeaf {
                path: joined,
                resolved: Resolved::Saved(Box::new(ResolvedValue {
                    owner,
                    depth: index,
                    via: index.checked_sub(1).map(|link| chain.links[link].via),
                    value,
                })),
            }),
            None => leaves.push(ResolvedLeaf {
                path: joined,
                resolved: match (unreadable, &chain.end) {
                    (Some(unresolved), _) => Resolved::Unresolved(unresolved),
                    (
                        None,
                        ChainEnd::NativeDefault {
                            class_path,
                            constructed,
                        },
                    ) => Resolved::NativeDefault {
                        class_path: class_path.clone(),
                        constructed: *constructed,
                    },
                    (None, ChainEnd::Unresolved(unresolved)) => {
                        Resolved::Unresolved(unresolved.clone())
                    }
                },
            }),
        }
    }

    /// The value the object itself saved at `path`; `Err` when its properties could not be read.
    fn saved_path(
        &mut self,
        object: &ObjectHandle,
        path: &[&str],
    ) -> Result<Option<PropertyValue>, Unresolved> {
        let Some(stream) = self.decoded(object)? else {
            return Ok(None);
        };
        let package = &object.package.package;
        let mut stream: &PropertyStream = &stream;
        let Some((last, parents)) = path.split_last() else {
            return Ok(None);
        };
        for name in parents {
            match find_record(package, stream, name).map(|record| &record.value) {
                Some(PropertyValue::Struct(inner)) => stream = inner,
                _ => return Ok(None),
            }
        }
        Ok(find_record(package, stream, last).map(|record| record.value.clone()))
    }

    fn class_ref(&self, package: &Arc<LoadedPackage>, index: PackageIndex) -> ClassRef {
        match index {
            PackageIndex::Null => ClassRef::Unresolved(Unresolved {
                path: package.name.clone(),
                reason: UnresolvedReason::Malformed,
            }),
            PackageIndex::Export(export) => match usize::try_from(export) {
                Ok(export) if export < package.package.exports.len() => {
                    ClassRef::Blueprint(ObjectHandle::new(Arc::clone(package), export))
                }
                _ => ClassRef::Unresolved(Unresolved {
                    path: package.name.clone(),
                    reason: UnresolvedReason::Malformed,
                }),
            },
            PackageIndex::Import(import) => self.import_target(package, import),
        }
    }

    /// Resolves an import to a native path or to the export it names in another package.
    fn import_target(&self, package: &Arc<LoadedPackage>, import: u32) -> ClassRef {
        let imports = &package.package.imports;
        let path = imports
            .get(import as usize)
            .map_or_else(String::new, |import| import.object_path.to_string());
        let unresolved = |reason| {
            ClassRef::Unresolved(Unresolved {
                path: path.clone(),
                reason,
            })
        };
        // Names from the object up to, but not including, its package.
        let mut chain = Vec::new();
        let mut index = PackageIndex::Import(import);
        let mut package_name = None;
        for _ in 0..DEPTH_LIMIT {
            let PackageIndex::Import(current) = index else {
                break;
            };
            let Some(entry) = imports.get(current as usize) else {
                return unresolved(UnresolvedReason::Malformed);
            };
            let Some(name) = package.package.resolve_name_cow(entry.object_name) else {
                return unresolved(UnresolvedReason::Malformed);
            };
            if entry.outer_index == PackageIndex::Null {
                package_name = Some(name.into_owned());
                break;
            }
            chain.push(name.into_owned());
            index = entry.outer_index;
        }
        let Some(package_name) = package_name else {
            return unresolved(UnresolvedReason::Malformed);
        };
        if chain.is_empty() {
            return unresolved(UnresolvedReason::Malformed);
        }
        if package_name.starts_with("/Script/") {
            return ClassRef::Native(path);
        }
        chain.reverse();
        let Some(target) = self.provider.load(&package_name) else {
            return unresolved(UnresolvedReason::MissingPackage);
        };
        match find_export_by_chain(&target.package, &chain) {
            Some(export) => ClassRef::Blueprint(ObjectHandle::new(target, export)),
            None => unresolved(UnresolvedReason::MissingExport),
        }
    }

    /// The default object of a Blueprint class: the export flagged as a class default object
    /// whose class is that export.
    fn class_default(&self, class: &ObjectHandle) -> Option<ObjectHandle> {
        let wanted = PackageIndex::Export(u32::try_from(class.export).ok()?);
        class
            .package
            .package
            .exports
            .iter()
            .position(|export| {
                export.object_flags & RF_CLASS_DEFAULT_OBJECT != 0 && export.class_index == wanted
            })
            .map(|export| ObjectHandle::new(Arc::clone(&class.package), export))
    }

    /// Whether an export is a class: some export in its package is its default object.
    fn is_class(&self, object: &ObjectHandle) -> bool {
        self.class_default(object).is_some()
    }

    fn class_default_archetype(
        &self,
        class: &ClassRef,
        via: ArchetypeVia,
        constructed: bool,
    ) -> Archetype {
        match class {
            ClassRef::Native(path) => Archetype::End(ChainEnd::NativeDefault {
                class_path: path.clone(),
                constructed,
            }),
            ClassRef::Blueprint(handle) => match self.class_default(handle) {
                Some(default) => Archetype::Object(ArchetypeLink {
                    object: default,
                    via,
                    class_check: ClassCheck::Proven,
                }),
                None => Archetype::End(ChainEnd::Unresolved(Unresolved {
                    path: handle.object_path().to_owned(),
                    reason: UnresolvedReason::MissingClassDefault,
                })),
            },
            ClassRef::Unresolved(unresolved) => {
                Archetype::End(ChainEnd::Unresolved(unresolved.clone()))
            }
        }
    }

    /// `UObject::GetArchetypeFromRequiredInfo` for one export.
    fn archetype_of(&mut self, object: &ObjectHandle, depth: usize) -> Archetype {
        if let Some(cached) = self.archetypes.get(&object.key()) {
            return cached.clone();
        }
        self.pin(object);
        let archetype = if depth >= DEPTH_LIMIT {
            Archetype::End(ChainEnd::Unresolved(Unresolved {
                path: object.object_path().to_owned(),
                reason: UnresolvedReason::DepthLimit,
            }))
        } else {
            self.find_archetype(object, depth)
        };
        self.archetypes.insert(object.key(), archetype.clone());
        archetype
    }

    fn find_archetype(&mut self, object: &ObjectHandle, depth: usize) -> Archetype {
        let export = object.export();
        let class = self.class_of(object);
        if export.object_flags & RF_CLASS_DEFAULT_OBJECT != 0 {
            return match &class {
                ClassRef::Blueprint(handle) => {
                    let parent = self.super_of(handle);
                    self.class_default_archetype(&parent, ArchetypeVia::SuperClassDefault, false)
                }
                ClassRef::Native(path) => Archetype::End(ChainEnd::NativeDefault {
                    class_path: path.clone(),
                    constructed: false,
                }),
                ClassRef::Unresolved(unresolved) => {
                    Archetype::End(ChainEnd::Unresolved(unresolved.clone()))
                }
            };
        }
        let PackageIndex::Export(outer) = export.outer_index else {
            // An object directly in a package has no outer to search.
            return self.class_default_archetype(&class, ArchetypeVia::ClassDefault, false);
        };
        let constructed = export.object_flags & RF_DEFAULT_SUB_OBJECT != 0;
        let outer = ObjectHandle::new(Arc::clone(&object.package), outer as usize);
        if outer.export >= object.package.package.exports.len() {
            return Archetype::End(ChainEnd::Unresolved(Unresolved {
                path: object.object_path().to_owned(),
                reason: UnresolvedReason::Malformed,
            }));
        }
        let name = object.name();
        // A component template outered to a class is never a subobject of the class's own
        // archetype, which is a native class default; its archetype is the same-named template
        // of a Blueprint super class.
        let inherited_template =
            export.object_flags & RF_INHERITABLE_COMPONENT_TEMPLATE != 0 && self.is_class(&outer);
        if inherited_template {
            let mut parent = self.super_of(&outer);
            for _ in 0..DEPTH_LIMIT {
                match parent {
                    ClassRef::Blueprint(handle) => {
                        if let Some(link) = self.find_subobject(
                            &handle,
                            &name,
                            &class,
                            ArchetypeVia::SuperClassTemplate,
                        ) {
                            return Archetype::Object(link);
                        }
                        parent = self.super_of(&handle);
                    }
                    ClassRef::Native(_) => break,
                    ClassRef::Unresolved(unresolved) => {
                        return Archetype::End(ChainEnd::Unresolved(unresolved));
                    }
                }
            }
        }
        let outer_archetype = match self.archetype_of(&outer, depth + 1) {
            Archetype::Object(link) => link.object,
            // The outer's archetype is native. If it has a default subobject of this name, a
            // native constructor made it; if not, the archetype is the class default. A native
            // class's values are in code either way, and a Blueprint class cannot be the class
            // of a subobject a native constructor creates, so its default object is the answer.
            Archetype::End(ChainEnd::NativeDefault { .. }) => {
                return self.class_default_archetype(
                    &class,
                    ArchetypeVia::ClassDefault,
                    constructed,
                );
            }
            Archetype::End(end @ ChainEnd::Unresolved(_)) => return Archetype::End(end),
        };
        if let Some(link) = self.find_subobject(
            &outer_archetype,
            &name,
            &class,
            ArchetypeVia::OuterArchetypeSubobject,
        ) {
            return Archetype::Object(link);
        }
        if !inherited_template {
            let search = self.class_of(&outer_archetype);
            match self.find_in_blueprint_class(&search, &class, object) {
                Ok(Some(link)) => return Archetype::Object(link),
                Ok(None) => {}
                Err(unresolved) => return Archetype::End(ChainEnd::Unresolved(unresolved)),
            }
        }
        self.class_default_archetype(&class, ArchetypeVia::ClassDefault, constructed)
    }

    /// `UBlueprintGeneratedClass::FindArchetype`, starting at `start` and walking up its
    /// Blueprint super classes.
    fn find_in_blueprint_class(
        &mut self,
        start: &ClassRef,
        wanted_class: &ClassRef,
        object: &ObjectHandle,
    ) -> Result<Option<ArchetypeLink>, Unresolved> {
        let ClassRef::Blueprint(start) = start else {
            return match start {
                ClassRef::Unresolved(unresolved) => Err(unresolved.clone()),
                _ => Ok(None),
            };
        };
        // The engine searches only when the class has a construction script and is not a level
        // script actor.
        if self.structure(start)?.scs_nodes.is_none() {
            return Ok(None);
        }
        if self.native_base(&ClassRef::Blueprint(start.clone())).path() == LEVEL_SCRIPT_ACTOR_CLASS
        {
            return Ok(None);
        }
        let name = object.name();
        let base_name = export_base_name(&object.package.package, object.export());
        let mut class = start.clone();
        for _ in 0..DEPTH_LIMIT {
            let structure = self.structure(&class)?;
            let mut found = None;
            let node = structure.scs_nodes.as_ref().and_then(|nodes| {
                nodes.iter().find(|node| {
                    same_name(&node.variable_name, &name)
                        || node
                            .template
                            .as_ref()
                            .is_some_and(|template| same_name(&template.name(), &name))
                })
            });
            if let Some(node) = node {
                if let Some(template) = &node.template
                    && let Some(class_check) = self.is_a(&self.class_of(template), wanted_class)
                {
                    found = Some(ArchetypeLink {
                        object: template.clone(),
                        via: ArchetypeVia::ConstructionScriptTemplate,
                        class_check,
                    });
                }
            } else if let Some(records) = &structure.overrides {
                let by_name = |wanted: &str| {
                    records.iter().find(|record| {
                        same_name(&record.variable_name, wanted)
                            || record
                                .template
                                .as_ref()
                                .is_some_and(|template| same_name(&template.name(), wanted))
                    })
                };
                let record = by_name(&name).or_else(|| {
                    // The base-name search is for add-component templates; a construction
                    // script key found this way is a name collision the engine discards.
                    (!same_name(&base_name, &name))
                        .then(|| by_name(&base_name))
                        .flatten()
                        .filter(|record| record.variable_name.is_empty() || !record.has_guid)
                });
                if let Some(template) = record.and_then(|record| record.template.as_ref()) {
                    found = Some(ArchetypeLink {
                        object: template.clone(),
                        via: ArchetypeVia::InheritedComponentOverride,
                        class_check: ClassCheck::Proven,
                    });
                }
            }
            if found.is_none() {
                found = self
                    .find_subobject(
                        &class,
                        &base_name,
                        wanted_class,
                        ArchetypeVia::ClassSubobject,
                    )
                    .or_else(|| {
                        (!same_name(&base_name, &name))
                            .then(|| {
                                self.find_subobject(
                                    &class,
                                    &name,
                                    wanted_class,
                                    ArchetypeVia::ClassSubobject,
                                )
                            })
                            .flatten()
                    });
            }
            if found.is_some() {
                return Ok(found);
            }
            match self.super_of(&class) {
                ClassRef::Blueprint(parent) => class = parent,
                ClassRef::Native(_) => return Ok(None),
                ClassRef::Unresolved(unresolved) => return Err(unresolved),
            }
        }
        Err(Unresolved {
            path: start.object_path().to_owned(),
            reason: UnresolvedReason::DepthLimit,
        })
    }

    /// `FindObjectWithOuter(outer, class, name)`: a direct subobject of `outer` with this name
    /// whose class is `wanted_class` or derives from it.
    fn find_subobject(
        &self,
        outer: &ObjectHandle,
        name: &str,
        wanted_class: &ClassRef,
        via: ArchetypeVia,
    ) -> Option<ArchetypeLink> {
        let package = &outer.package.package;
        let wanted_outer = PackageIndex::Export(u32::try_from(outer.export).ok()?);
        package
            .exports
            .iter()
            .enumerate()
            .filter(|(_, export)| {
                export.outer_index == wanted_outer && same_name(&export_name(package, export), name)
            })
            .find_map(|(index, _)| {
                let candidate = ObjectHandle::new(Arc::clone(&outer.package), index);
                let class_check = self.is_a(&self.class_of(&candidate), wanted_class)?;
                Some(ArchetypeLink {
                    object: candidate,
                    via,
                    class_check,
                })
            })
    }

    /// Whether `class` is `wanted` or derives from it. `None` means it provably does not.
    fn is_a(&self, class: &ClassRef, wanted: &ClassRef) -> Option<ClassCheck> {
        let mut class = class.clone();
        for _ in 0..DEPTH_LIMIT {
            match (&class, wanted) {
                (ClassRef::Blueprint(a), ClassRef::Blueprint(b)) if a.same(b) => {
                    return Some(ClassCheck::Proven);
                }
                (ClassRef::Native(a), ClassRef::Native(b)) => {
                    return Some(if same_name(a, b) {
                        ClassCheck::Proven
                    } else {
                        ClassCheck::NativeClassesNotComparable
                    });
                }
                // A native class never derives from a Blueprint class.
                (ClassRef::Native(_), ClassRef::Blueprint(_)) => return None,
                (ClassRef::Blueprint(handle), _) => class = self.super_of(handle),
                (ClassRef::Unresolved(_), _) | (_, ClassRef::Unresolved(_)) => return None,
            }
        }
        None
    }

    /// A Blueprint class's construction script nodes and inherited component overrides, or the
    /// object among them whose properties could not be read.
    fn structure(&mut self, class: &ObjectHandle) -> Result<Rc<ClassStructure>, Unresolved> {
        if let Some(cached) = self.structures.get(&class.key()) {
            return cached.clone();
        }
        self.pin(class);
        let structure = self.read_structure(class).map(Rc::new);
        self.structures.insert(class.key(), structure.clone());
        structure
    }

    fn read_structure(&mut self, class: &ObjectHandle) -> Result<ClassStructure, Unresolved> {
        let scs = self.class_member(class, "SimpleConstructionScript", SCS_CLASS);
        let handler = self.class_member(class, "InheritableComponentHandler", ICH_CLASS);
        Ok(ClassStructure {
            scs_nodes: scs.map(|scs| self.scs_nodes(&scs)).transpose()?,
            overrides: handler
                .map(|handler| self.override_records(&handler))
                .transpose()?,
        })
    }

    /// The object a class property names, or, when the class export's properties do not decode,
    /// the export of that class held by the class export. Finding it needs only the export
    /// table; reading what it holds is where an unreadable package is reported.
    fn class_member(
        &mut self,
        class: &ObjectHandle,
        property: &str,
        member_class: &str,
    ) -> Option<ObjectHandle> {
        if let Some(stream) = self.properties(class) {
            return match find_record(&class.package.package, &stream, property)?.value {
                PropertyValue::ObjectRef(index) => self.follow(class, index),
                _ => None,
            };
        }
        let package = &class.package.package;
        let wanted_outer = PackageIndex::Export(u32::try_from(class.export).ok()?);
        package
            .exports
            .iter()
            .position(|export| {
                export.outer_index == wanted_outer
                    && export
                        .class_path
                        .as_ref()
                        .is_some_and(|path| path.as_str() == member_class)
            })
            .map(|export| ObjectHandle::new(Arc::clone(&class.package), export))
    }

    fn scs_nodes(&mut self, scs: &ObjectHandle) -> Result<Vec<ScsNode>, Unresolved> {
        let Some(stream) = self.decoded(scs)? else {
            return Ok(Vec::new());
        };
        let package = &scs.package.package;
        let Some(PropertyValue::Array(nodes)) =
            find_record(package, &stream, "AllNodes").map(|record| &record.value)
        else {
            return Ok(Vec::new());
        };
        let handles: Vec<_> = nodes
            .iter()
            .filter_map(|node| match node {
                PropertyValue::ObjectRef(index) => self.follow(scs, *index),
                _ => None,
            })
            .collect();
        let mut scs_nodes = Vec::with_capacity(handles.len());
        for node in handles {
            let Some(stream) = self.decoded(&node)? else {
                continue;
            };
            let package = &node.package.package;
            let variable_name = name_value(
                package,
                find_record(package, &stream, "InternalVariableName"),
            )
            .unwrap_or_default();
            let template = match find_record(package, &stream, "ComponentTemplate")
                .map(|record| &record.value)
            {
                Some(PropertyValue::ObjectRef(index)) => self.follow(&node, *index),
                _ => None,
            };
            scs_nodes.push(ScsNode {
                variable_name,
                template,
            });
        }
        Ok(scs_nodes)
    }

    fn override_records(
        &mut self,
        handler: &ObjectHandle,
    ) -> Result<Vec<OverrideRecord>, Unresolved> {
        let Some(stream) = self.decoded(handler)? else {
            return Ok(Vec::new());
        };
        let package = &handler.package.package;
        let Some(PropertyValue::Array(records)) =
            find_record(package, &stream, "Records").map(|record| &record.value)
        else {
            return Ok(Vec::new());
        };
        Ok(records
            .iter()
            .filter_map(|record| {
                let PropertyValue::Struct(record) = record else {
                    return None;
                };
                let key = match find_record(package, record, "ComponentKey")
                    .map(|record| &record.value)
                {
                    Some(PropertyValue::Struct(key)) => Some(key),
                    _ => None,
                };
                let variable_name = key
                    .and_then(|key| name_value(package, find_record(package, key, "SCSVariableName")))
                    .filter(|name| !name.eq_ignore_ascii_case("None"))
                    .unwrap_or_default();
                let has_guid = key
                    .and_then(|key| find_record(package, key, "AssociatedGuid"))
                    .is_some_and(
                        |record| matches!(record.value, PropertyValue::Guid(guid) if !guid.is_zero()),
                    );
                let template = match find_record(package, record, "ComponentTemplate")
                    .map(|record| &record.value)
                {
                    Some(PropertyValue::ObjectRef(index)) => self.follow(handler, *index),
                    _ => None,
                };
                Some(OverrideRecord {
                    variable_name,
                    has_guid,
                    template,
                })
            })
            .collect())
    }
}

/// The record of a top-level property, by name. Unreal names compare without case.
#[must_use]
pub fn find_record<'s>(
    package: &Package,
    stream: &'s PropertyStream,
    name: &str,
) -> Option<&'s PropertyRecord> {
    stream.records.iter().find(|record| {
        package
            .resolve_name_str(record.name)
            .is_some_and(|candidate| candidate.eq_ignore_ascii_case(name))
    })
}

fn name_value(package: &Package, record: Option<&PropertyRecord>) -> Option<String> {
    match record?.value {
        PropertyValue::Name(name) => package.resolve_name_cow(name).map(|name| name.into_owned()),
        _ => None,
    }
}

fn export_name(package: &Package, export: &Export) -> String {
    package
        .resolve_name_cow(export.object_name)
        .map_or_else(String::new, |name| name.into_owned())
}

/// The export's name without its number suffix: `FName(Name, 0)`.
fn export_base_name(package: &Package, export: &Export) -> String {
    package
        .resolve_name_parts(export.object_name)
        .map_or_else(String::new, |(base, _)| base.to_owned())
}

fn same_name(left: &str, right: &str) -> bool {
    left.eq_ignore_ascii_case(right)
}

/// The export whose name and outer names, outermost first, equal `chain`.
fn find_export_by_chain(package: &Package, chain: &[String]) -> Option<usize> {
    let (last, outers) = chain.split_last()?;
    package.exports.iter().enumerate().position(|(_, export)| {
        if !same_name(&export_name(package, export), last) {
            return false;
        }
        let mut outer = export.outer_index;
        for expected in outers.iter().rev() {
            let PackageIndex::Export(index) = outer else {
                return false;
            };
            let Some(outer_export) = package.exports.get(index as usize) else {
                return false;
            };
            if !same_name(&export_name(package, outer_export), expected) {
                return false;
            }
            outer = outer_export.outer_index;
        }
        outer == PackageIndex::Null
    })
}
