//! World transforms of the components saved in a level, composed the way Unreal composes them.
//!
//! A scene component saves a transform relative to its attach parent, and only the parts that
//! differ from its archetype. Its world transform is therefore two walks: up the archetype chain
//! for each transform field it did not save ([`crate::archetype`]), and up the `AttachParent`
//! chain multiplying transforms ([`crate::component_transform`]).
//!
//! Three things are not in a saved package, and each is reported instead of assumed:
//!
//! - what a native constructor gave a default subobject (its transform, and what it is attached
//!   to). A component flagged `RF_DefaultSubObject` with no saved `AttachParent` may be attached
//!   in code; [`ComposeOptions::native_subobjects_attach_to_root`] lets a host that knows its
//!   classes say so;
//! - a socket's transform, which needs the parent's mesh;
//! - a parent in another package, such as another external actor.

use alloc::sync::Arc;
use std::collections::HashMap;

use uasset_parser::Package;
use uasset_parser::package::PackageIndex;
use uasset_parser::property::PropertyValue;

use crate::archetype::{
    ArchetypeResolver, LoadedPackage, ObjectHandle, Resolved, Unresolved, UnresolvedReason,
};
use crate::component_transform::{AbsoluteFlags, ComponentTransform, compose_component_to_world};
use crate::saved_world::{SavedWorldRotator, SavedWorldVector};

/// `RF_DefaultSubObject`.
const RF_DEFAULT_SUB_OBJECT: u32 = 0x0004_0000;
const LEVEL_CLASS: &str = "/Script/Engine.Level";

/// The properties [`LevelComponents`] reads; pass them to
/// [`ArchetypeResolver::with_properties`] together with any the caller reads itself.
pub const TRANSFORM_PROPERTIES: [&str; 9] = [
    "RelativeLocation",
    "RelativeRotation",
    "RelativeScale3D",
    "bAbsoluteLocation",
    "bAbsoluteRotation",
    "bAbsoluteScale",
    "AttachParent",
    "AttachSocketName",
    "RootComponent",
];

/// Host knowledge about classes the saved packages cannot describe.
#[derive(Clone, Copy, Debug, Default)]
pub struct ComposeOptions {
    /// Treat a native default subobject that saves no `AttachParent` and is not its actor's
    /// root as attached to that root. Unreal's own actors mostly do this, but it is a statement
    /// about native constructors, so it is off unless the host asserts it.
    pub native_subobjects_attach_to_root: bool,
}

/// Where a transform field's value came from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FieldSource {
    /// Saved by the component (depth 0) or by its archetype at that depth.
    Saved { depth: usize },
    /// Not saved anywhere; the component class's default applies.
    ClassDefault,
    /// Not saved anywhere, and a native constructor created the component, so the class default
    /// used here may not be what that constructor set.
    NativeConstructor,
}

impl FieldSource {
    /// Whether the value was read from a package rather than taken as a default.
    #[must_use]
    pub fn is_saved(self) -> bool {
        matches!(self, Self::Saved { .. })
    }
}

/// How a component's attach parent was determined.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Attachment {
    /// No parent: the relative transform is the world transform.
    None,
    /// The export this component is attached to.
    Parent { export: usize, source: FieldSource },
    /// Attached to the actor's root because the host said native subobjects are.
    AssumedRoot { export: usize },
}

/// Why a component has no world transform.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TransformIssue {
    /// A native default subobject saves no parent and is not the actor's root; its constructor
    /// may attach it.
    NativeAttachment {
        component: String,
    },
    /// Attached to a socket, whose transform is not in the saved component.
    SocketAttachment {
        component: String,
        socket: String,
    },
    /// The parent is not an export of this package.
    ParentOutsidePackage {
        component: String,
    },
    /// The archetype that names the parent names an object that has no counterpart on this
    /// actor.
    ParentNotFound {
        component: String,
        parent: String,
    },
    AttachmentCycle {
        component: String,
    },
    NonFinite {
        component: String,
    },
    /// An archetype needed for a transform field could not be followed.
    Unresolved(Unresolved),
}

/// A component's composed transform and the evidence behind it.
#[derive(Clone, Debug, PartialEq)]
pub struct ComposedComponent {
    pub world: ComponentTransform,
    pub relative: ComponentTransform,
    pub absolute: AbsoluteFlags,
    pub attachment: Attachment,
    pub location_source: FieldSource,
    pub rotation_source: FieldSource,
    pub scale_source: FieldSource,
    /// True when this transform, or any parent's, used a value a native constructor may have
    /// changed.
    pub depends_on_native_constructor: bool,
}

/// A component of an actor placed in a level.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PlacedComponent {
    pub actor: usize,
    pub component: usize,
}

/// Composes world transforms for the exports of one level package.
pub struct LevelComponents<'r, 'a> {
    resolver: &'r mut ArchetypeResolver<'a>,
    package: Arc<LoadedPackage>,
    options: ComposeOptions,
    resolved: HashMap<usize, Result<ComposedComponent, TransformIssue>>,
    resolving: Vec<usize>,
}

impl<'r, 'a> LevelComponents<'r, 'a> {
    /// `resolver` must decode [`TRANSFORM_PROPERTIES`].
    pub fn new(
        resolver: &'r mut ArchetypeResolver<'a>,
        package: Arc<LoadedPackage>,
        options: ComposeOptions,
    ) -> Self {
        Self {
            resolver,
            package,
            options,
            resolved: HashMap::new(),
            resolving: Vec::new(),
        }
    }

    pub fn resolver(&mut self) -> &mut ArchetypeResolver<'a> {
        self.resolver
    }

    #[must_use]
    pub fn handle(&self, export: usize) -> ObjectHandle {
        ObjectHandle::new(Arc::clone(&self.package), export)
    }

    /// Every export held directly by an actor that is itself held by a `Level`: the components
    /// and other subobjects of placed actors, in export order.
    #[must_use]
    pub fn placed_components(&self) -> Vec<PlacedComponent> {
        placed_components(&self.package.package)
    }

    /// The world transform of a scene component export.
    pub fn world_transform(
        &mut self,
        component: usize,
    ) -> Result<ComposedComponent, TransformIssue> {
        if let Some(cached) = self.resolved.get(&component) {
            return cached.clone();
        }
        let result = if self.resolving.contains(&component) {
            Err(TransformIssue::AttachmentCycle {
                component: self.path(component),
            })
        } else {
            self.resolving.push(component);
            let result = self.compose(component);
            self.resolving.pop();
            result
        };
        self.resolved.insert(component, result.clone());
        result
    }

    fn path(&self, export: usize) -> String {
        self.package.package.exports[export].object_path.to_string()
    }

    fn compose(&mut self, component: usize) -> Result<ComposedComponent, TransformIssue> {
        let handle = self.handle(component);
        let (location, location_source) = self.vector(&handle, "RelativeLocation")?;
        let (rotation, rotation_source) = self.rotator(&handle)?;
        let (scale, scale_source) = self.vector(&handle, "RelativeScale3D")?;
        let relative = ComponentTransform::from_relative(
            location.unwrap_or(SavedWorldVector::ZERO),
            rotation.unwrap_or(SavedWorldRotator::ZERO),
            scale.unwrap_or(SavedWorldVector::ONE),
        );
        let absolute = AbsoluteFlags {
            location: self.flag(&handle, "bAbsoluteLocation")?,
            rotation: self.flag(&handle, "bAbsoluteRotation")?,
            scale: self.flag(&handle, "bAbsoluteScale")?,
        };
        let mut depends_on_native_constructor = [location_source, rotation_source, scale_source]
            .contains(&FieldSource::NativeConstructor);
        let attachment = self.attachment(&handle)?;
        let world = match attachment {
            Attachment::None => relative,
            Attachment::Parent { export, .. } | Attachment::AssumedRoot { export } => {
                if let Resolved::Saved(saved) = self.resolver.resolve(&handle, "AttachSocketName")
                    && let PropertyValue::Name(name) = saved.value
                    && let Some(socket) = saved.owner.package.package.resolve_name_cow(name)
                    && !socket.eq_ignore_ascii_case("None")
                {
                    return Err(TransformIssue::SocketAttachment {
                        component: self.path(component),
                        socket: socket.into_owned(),
                    });
                }
                let parent = self.world_transform(export)?;
                depends_on_native_constructor |= parent.depends_on_native_constructor;
                compose_component_to_world(relative, parent.world, absolute)
            }
        };
        if !world.is_finite() {
            return Err(TransformIssue::NonFinite {
                component: self.path(component),
            });
        }
        Ok(ComposedComponent {
            world,
            relative,
            absolute,
            attachment,
            location_source,
            rotation_source,
            scale_source,
            depends_on_native_constructor,
        })
    }

    fn attachment(&mut self, handle: &ObjectHandle) -> Result<Attachment, TransformIssue> {
        let component = handle.export;
        match self.resolver.resolve(handle, "AttachParent") {
            Resolved::Saved(saved) => {
                let PropertyValue::ObjectRef(index) = saved.value else {
                    return Ok(Attachment::None);
                };
                if index == PackageIndex::Null {
                    return Ok(Attachment::None);
                }
                let source = FieldSource::Saved { depth: saved.depth };
                if saved.depth == 0 {
                    return match index {
                        PackageIndex::Export(export)
                            if (export as usize) < self.package.package.exports.len() =>
                        {
                            Ok(Attachment::Parent {
                                export: export as usize,
                                source,
                            })
                        }
                        _ => Err(TransformIssue::ParentOutsidePackage {
                            component: self.path(component),
                        }),
                    };
                }
                // An archetype names its own sibling. Instancing maps that to the object of
                // the same name beside this component.
                let parent = self.resolver.follow(&saved.owner, index);
                let sibling = parent.as_ref().and_then(|parent| {
                    (parent.export().outer_index == saved.owner.export().outer_index)
                        .then(|| self.sibling(component, &parent.name()))
                        .flatten()
                });
                match sibling {
                    Some(export) => Ok(Attachment::Parent { export, source }),
                    None => Err(TransformIssue::ParentNotFound {
                        component: self.path(component),
                        parent: parent
                            .map_or_else(String::new, |parent| parent.object_path().to_owned()),
                    }),
                }
            }
            Resolved::NativeDefault { .. } => {
                let export = handle.export();
                if export.object_flags & RF_DEFAULT_SUB_OBJECT == 0 {
                    return Ok(Attachment::None);
                }
                let root = self.actor_root(component)?;
                if root == Some(component) {
                    return Ok(Attachment::None);
                }
                match (self.options.native_subobjects_attach_to_root, root) {
                    (true, Some(root)) => Ok(Attachment::AssumedRoot { export: root }),
                    _ => Err(TransformIssue::NativeAttachment {
                        component: self.path(component),
                    }),
                }
            }
            Resolved::Unresolved(unresolved) => Err(TransformIssue::Unresolved(unresolved)),
        }
    }

    /// The export of the same outer as `component` with this name.
    fn sibling(&self, component: usize, name: &str) -> Option<usize> {
        let package = &self.package.package;
        let outer = package.exports[component].outer_index;
        package.exports.iter().position(|export| {
            export.outer_index == outer
                && package
                    .resolve_name_cow(export.object_name)
                    .is_some_and(|candidate| candidate.eq_ignore_ascii_case(name))
        })
    }

    /// The root component of the actor that holds `component`, from the actor's effective
    /// `RootComponent`.
    fn actor_root(&mut self, component: usize) -> Result<Option<usize>, TransformIssue> {
        let PackageIndex::Export(actor) = self.package.package.exports[component].outer_index
        else {
            return Ok(None);
        };
        let actor = self.handle(actor as usize);
        match self.resolver.resolve(&actor, "RootComponent") {
            Resolved::Saved(saved) => {
                let PropertyValue::ObjectRef(index) = saved.value else {
                    return Ok(None);
                };
                if saved.depth == 0 {
                    return Ok(match index {
                        PackageIndex::Export(export) => Some(export as usize),
                        _ => None,
                    });
                }
                Ok(self
                    .resolver
                    .follow(&saved.owner, index)
                    .and_then(|root| self.sibling(component, &root.name())))
            }
            Resolved::NativeDefault { .. } => Ok(None),
            Resolved::Unresolved(unresolved) => Err(TransformIssue::Unresolved(unresolved)),
        }
    }

    fn vector(
        &mut self,
        handle: &ObjectHandle,
        name: &str,
    ) -> Result<(Option<SavedWorldVector>, FieldSource), TransformIssue> {
        match self.resolver.resolve(handle, name) {
            Resolved::Saved(saved) => Ok((
                match &saved.value {
                    PropertyValue::Vector(value) => Some(value.into()),
                    _ => None,
                },
                FieldSource::Saved { depth: saved.depth },
            )),
            other => default_source(other).map(|source| (None, source)),
        }
    }

    fn rotator(
        &mut self,
        handle: &ObjectHandle,
    ) -> Result<(Option<SavedWorldRotator>, FieldSource), TransformIssue> {
        match self.resolver.resolve(handle, "RelativeRotation") {
            Resolved::Saved(saved) => Ok((
                match &saved.value {
                    PropertyValue::Rotator(value) => Some(value.into()),
                    _ => None,
                },
                FieldSource::Saved { depth: saved.depth },
            )),
            other => default_source(other).map(|source| (None, source)),
        }
    }

    /// A `bAbsolute*` flag. Unsaved means false: no engine constructor sets one, and a host
    /// that does is covered by `depends_on_native_constructor` on the transform fields.
    fn flag(&mut self, handle: &ObjectHandle, name: &str) -> Result<bool, TransformIssue> {
        match self.resolver.resolve(handle, name) {
            Resolved::Saved(saved) => Ok(matches!(saved.value, PropertyValue::Bool(true))),
            Resolved::NativeDefault { .. } => Ok(false),
            Resolved::Unresolved(unresolved) => Err(TransformIssue::Unresolved(unresolved)),
        }
    }
}

/// [`LevelComponents::placed_components`] from a package's export table alone, so a header
/// read is enough to tell whether a map places anything.
#[must_use]
pub fn placed_components(package: &Package) -> Vec<PlacedComponent> {
    let exports = &package.exports;
    let is_level = |index: PackageIndex| match index {
        PackageIndex::Export(level) => exports.get(level as usize).is_some_and(|level| {
            level
                .class_path
                .as_ref()
                .is_some_and(|path| path.as_str() == LEVEL_CLASS)
        }),
        _ => false,
    };
    exports
        .iter()
        .enumerate()
        .filter_map(|(component, export)| {
            let PackageIndex::Export(actor) = export.outer_index else {
                return None;
            };
            let actor = actor as usize;
            is_level(exports.get(actor)?.outer_index)
                .then_some(PlacedComponent { actor, component })
        })
        .collect()
}

/// The source of a field no package saves.
pub(crate) fn default_source(resolved: Resolved) -> Result<FieldSource, TransformIssue> {
    match resolved {
        Resolved::NativeDefault {
            constructed: true, ..
        } => Ok(FieldSource::NativeConstructor),
        Resolved::NativeDefault { .. } => Ok(FieldSource::ClassDefault),
        Resolved::Unresolved(unresolved) => Err(TransformIssue::Unresolved(unresolved)),
        Resolved::Saved(saved) => Err(TransformIssue::Unresolved(Unresolved {
            path: saved.owner.object_path().to_owned(),
            reason: UnresolvedReason::Malformed,
        })),
    }
}
