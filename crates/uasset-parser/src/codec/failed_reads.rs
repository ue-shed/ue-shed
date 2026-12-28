//! What a second reading of the same bytes doesn't have to try again.
//!
//! Legacy tags leave struct names out of containers. Such a record is read as its tag says, and when
//! that fails once more by the layout its owner declares, which goes through everything inside it
//! again. Records in there may have a declared layout too, so without a memory every level of
//! nesting would double the work: 20 levels fit in 3 KB.
use super::*;
use std::cell::RefCell;
use std::collections::HashMap;

/// The failed readings below one struct or object. Empty, and free of cost, until something in it
/// is read a second time. Not kept for a filter whose answers may differ from call to call, because
/// then a second reading may.
#[derive(Default)]
pub(super) struct FailedReads(RefCell<Option<Box<Failures>>>);

/// With the gap that a reading left, where a later one has to leave the same.
type Failures = HashMap<Key, Option<RawReason>>;

/// Everything besides the package that the result of a reading depends on.
#[derive(Eq, Hash, PartialEq)]
struct Key {
    bytes: Span,
    reading: Reading,
    depth: usize,
    is_filtered: bool,
    /// Whether text formats are read and, if so, whether the property may still render any.
    text_formats: Option<bool>,
}

#[derive(Eq, Hash, PartialEq)]
pub(super) enum Reading {
    /// A record as its tag says.
    Tagged(Tag),
    /// A record by the layout its owner declares.
    Declared(Tag, DeclaredLayout),
    /// The native form of a Niagara variable, before its tagged one.
    NiagaraVariable(&'static str),
}

#[derive(Eq, Hash, PartialEq)]
pub(super) struct Tag {
    name: NameRef,
    type_name: PropertyTypeName,
    struct_guid: Option<Guid>,
    flags: PropertyTagFlags,
}

#[derive(Clone, Copy, Eq, Hash, PartialEq)]
pub(super) enum DeclaredLayout {
    Container(legacy_structs::Element, Option<legacy_structs::Element>),
    Niagara { array: bool, variable: &'static str },
}

impl Tag {
    fn of(record: &PropertyRecord) -> Self {
        Self {
            name: record.name,
            type_name: record.type_name.clone(),
            struct_guid: record.struct_guid,
            flags: record.flags,
        }
    }
}

impl<'f, 'a> DecodeScope<'f, 'a> {
    /// This scope with `failed` as its memory, unless it has one or its package can't need it.
    pub(super) fn remembering<'s>(
        self,
        package: &Package,
        failed: &'s FailedReads,
    ) -> DecodeScope<'s, 'a>
    where
        'f: 's,
    {
        #[cfg(test)]
        if tests::WITHOUT_MEMORY.get() {
            return self;
        }
        let is_repeatable = || {
            self.filter
                .is_none_or(|filter| filter.depends_only_on_record_header())
        };
        let failed_reads = match self.failed_reads {
            None if package.summary.versions.uses_legacy_property_tags() && is_repeatable() => {
                Some(failed)
            }
            own => own,
        };
        DecodeScope {
            failed_reads,
            ..self
        }
    }

    /// Reads a record whose tag didn't tell enough by the layout its owner declares.
    pub(super) fn read_declared(
        self,
        record: &PropertyRecord,
        layout: DeclaredLayout,
        read: impl FnOnce(Self) -> Option<PropertyValue>,
    ) -> Option<PropertyValue> {
        let reading = || Reading::Declared(Tag::of(record), layout);
        if self.failure(record.payload, reading).is_some() {
            return None;
        }
        let value = read(Self {
            is_reread: true,
            ..self
        });
        if value.is_none() {
            self.remember_failure(record.payload, reading, None);
        }
        value
    }

    /// Why this record didn't decode as its tag says, when that is known.
    #[inline]
    pub(super) fn known_gap(self, record: &PropertyRecord) -> Option<RawReason> {
        if !self.is_reread || record.type_name.parameters.is_empty() {
            return None;
        }
        self.failure(record.payload, || Reading::Tagged(Tag::of(record)))?
    }

    /// Remembers a container or struct that didn't decode as its tag says.
    #[inline]
    pub(super) fn remember_gap(self, record: &PropertyRecord) {
        if self.is_reread
            && !record.type_name.parameters.is_empty()
            && let PropertyValue::Raw { reason } = &record.value
        {
            let reading = || Reading::Tagged(Tag::of(record));
            self.remember_failure(record.payload, reading, Some(reason.clone()));
        }
    }

    /// The failure of an earlier reading of `bytes`, with its reason if it was kept.
    pub(super) fn failure(
        self,
        bytes: Span,
        reading: impl FnOnce() -> Reading,
    ) -> Option<Option<RawReason>> {
        let failures = self.failed_reads?.0.borrow();
        failures.as_ref()?.get(&self.key(bytes, reading())).cloned()
    }

    pub(super) fn remember_failure(
        self,
        bytes: Span,
        reading: impl FnOnce() -> Reading,
        reason: Option<RawReason>,
    ) {
        if self.is_reread
            && let Some(failed) = self.failed_reads
        {
            let key = self.key(bytes, reading());
            failed
                .0
                .borrow_mut()
                .get_or_insert_default()
                .insert(key, reason);
        }
    }

    fn key(self, bytes: Span, reading: Reading) -> Key {
        Key {
            bytes,
            reading,
            depth: self.depth,
            is_filtered: self.filter.is_some(),
            text_formats: self.text_budget.map(|budget| !budget.is_spent()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::text_formats::TextBudget;
    use super::*;
    use crate::package::{CustomVersion, test_package};
    use crate::test_support::{push_i32, write_legacy_property_tag, write_property_terminator};
    use std::cell::Cell;
    use std::sync::atomic::{AtomicUsize, Ordering};

    thread_local! {
        /// Reads everything as often as it is asked for, as a reference.
        pub(super) static WITHOUT_MEMORY: Cell<bool> = const { Cell::new(false) };
    }

    const NAMES: [&str; 16] = [
        "None",
        "Owner",
        "StructProperty",
        "MapProperty",
        "TextProperty",
        "ArrayProperty",
        "FloatProperty",
        "NiagaraFunctionSignature",
        "InputDescriptions",
        "NiagaraParameterStore",
        "ParameterGuidMapping",
        "SortedParameterOffsets",
        "NiagaraVariableWithOffset",
        "IntProperty",
        "Count",
        "Unused",
    ];
    /// See [`variable`].
    const SIZED_NAME: usize = 264;

    fn name(text: &str) -> i32 {
        let index = NAMES.iter().position(|name| *name == text);
        i32::try_from(index.expect("known name")).unwrap()
    }

    fn package(ue5: i32, niagara_version: i32) -> Package {
        let mut names: Vec<String> = NAMES.map(str::to_owned).into();
        names.resize(SIZED_NAME, "Unused".to_owned());
        names.push("NameProperty".to_owned());
        let mut package = test_package(names);
        package.summary.versions.ue5 = ue5;
        package.summary.custom_versions.push(CustomVersion {
            key: Guid {
                a: 0xFCF57AFA,
                b: 0x50764283,
                c: 0xB9A9E658,
                d: 0xFFA02D32,
            },
            version: niagara_version,
            friendly_name: None,
        });
        package
    }

    fn words(words: &[i32]) -> Vec<u8> {
        words.iter().flat_map(|word| word.to_le_bytes()).collect()
    }

    fn struct_extras(struct_name: &str) -> Vec<u8> {
        let mut extras = words(&[name(struct_name), 0, 0, 0, 0, 0]);
        extras.push(0); // HasPropertyGuid
        extras
    }

    /// A stream with one struct property that has one container property.
    fn owner(struct_name: &str, field: &str, kind: &str, inner: &[&str], value: &[u8]) -> Vec<u8> {
        let mut extras = Vec::new();
        for inner in inner {
            extras.extend(words(&[name(inner), 0]));
        }
        extras.push(0); // HasPropertyGuid
        let mut fields = Vec::new();
        write_legacy_property_tag(&mut fields, name(field), name(kind), &extras, value);
        write_property_terminator(&mut fields, 0);
        let mut stream = Vec::new();
        write_legacy_property_tag(
            &mut stream,
            name("Owner"),
            name("StructProperty"),
            &struct_extras(struct_name),
            &fields,
        );
        write_property_terminator(&mut stream, 0);
        stream
    }

    /// The start of a Niagara variable that reaches `stream` both as a native variable, whose tags
    /// follow its name, and as a tagged struct, whose first tag has that name: 256 filler bytes are
    /// the value of a first property either way.
    fn variable(stream: &[u8]) -> Vec<u8> {
        let sized = i32::try_from(SIZED_NAME).unwrap();
        // Name, type and the size, or: variable name, name and type.
        let mut bytes = words(&[name("Count"), 0, name("FloatProperty"), 0, sized, 0]);
        bytes.extend([0, 1, 0, 0, 0, 0, 0, 0, 0]); // Its size, 256, starts with HasPropertyGuid.
        bytes.extend([0; 256]);
        assert_eq!(bytes.len(), 25 + SIZED_NAME);
        bytes.extend(stream);
        bytes
    }

    fn text(history: i8) -> Vec<u8> {
        let mut base = vec![0; 5]; // Flags and history Base
        for _ in 0..3 {
            push_i32(&mut base, 0); // Namespace, key and source
        }
        if history == 0 {
            return base;
        }
        let mut bytes = vec![0; 4];
        bytes.push(history as u8);
        bytes.extend(base);
        push_i32(&mut bytes, 0); // Arguments
        bytes
    }

    struct Case {
        name: &'static str,
        package: Package,
        /// Puts a stream into a deeper one.
        wrap: fn(&[u8]) -> Vec<u8>,
    }

    fn cases() -> Vec<Case> {
        fn descriptions(key: &[u8], text: &[u8]) -> Vec<u8> {
            let value = [&words(&[0, 1]), key, text].concat();
            let inner = ["StructProperty", "TextProperty"];
            let field = "InputDescriptions";
            owner(
                "NiagaraFunctionSignature",
                field,
                "MapProperty",
                &inner,
                &value,
            )
        }
        fn guids(key: &[u8]) -> Vec<u8> {
            let value = [&words(&[0, 1]), key, &words(&[1, 2, 3, 4])].concat();
            let inner = ["StructProperty"; 2];
            let field = "ParameterGuidMapping";
            owner(
                "NiagaraParameterStore",
                field,
                "MapProperty",
                &inner,
                &value,
            )
        }
        vec![
            Case {
                name: "neither layout fits",
                package: package(0, 63),
                wrap: |stream| descriptions(stream, b"X"),
            },
            Case {
                name: "neither layout fits a formatted text",
                package: package(0, 63),
                wrap: |stream| descriptions(stream, &[text(1), b"X".to_vec()].concat()),
            },
            Case {
                name: "the declared layout fits",
                package: package(0, 64),
                wrap: |stream| guids(&[variable(stream), words(&[0])].concat()),
            },
            Case {
                name: "the declared layout fits after a failed native variable",
                package: package(1009, 64),
                wrap: |stream| guids(&variable(stream)),
            },
            Case {
                name: "no variable of an array fits",
                package: package(0, 64),
                wrap: |stream| {
                    let mut value = words(&[1]);
                    let mut elements = words(&[name("Count"), 0]);
                    elements.extend(stream);
                    elements.extend(words(&[7])); // Offset
                    elements.push(b'X');
                    write_legacy_property_tag(
                        &mut value,
                        name("SortedParameterOffsets"),
                        name("StructProperty"),
                        &struct_extras("NiagaraVariableWithOffset"),
                        &elements,
                    );
                    let inner = ["StructProperty"];
                    let field = "SortedParameterOffsets";
                    owner(
                        "NiagaraParameterStore",
                        field,
                        "ArrayProperty",
                        &inner,
                        &value,
                    )
                },
            },
        ]
    }

    /// Accepts every record. Only one that isn't stateful promises to give the same answer again.
    #[derive(Default)]
    struct Counting {
        calls: AtomicUsize,
        is_stateful: bool,
    }

    impl PropertyDecodeFilter for Counting {
        fn decode(&self, _package: &Package, _record: &PropertyRecord) -> bool {
            self.calls.fetch_add(1, Ordering::Relaxed);
            true
        }

        fn depends_only_on_record_header(&self) -> bool {
            !self.is_stateful
        }
    }

    /// Decodes a stream nested `levels` deep and counts the records it decoded for that.
    fn decode(case: &Case, levels: usize, is_stateful: bool) -> (PropertyStream, usize) {
        let mut bytes = Vec::new();
        write_legacy_property_tag(
            &mut bytes,
            name("Count"),
            name("IntProperty"),
            &[0],
            &words(&[5]),
        );
        write_property_terminator(&mut bytes, 0);
        for _ in 0..levels {
            bytes = (case.wrap)(&bytes);
        }
        let package = &case.package;
        let mut reader = Reader::new(&bytes);
        let mut stream = read_tagged_property_stream(
            &mut reader,
            &package.summary.versions,
            &package.names,
            "Fixture",
        )
        .unwrap();
        assert_eq!(reader.remaining(), 0, "{}", case.name);
        let filter = Counting {
            is_stateful,
            ..Counting::default()
        };
        let scope = DecodeScope::root(Some(&filter));
        decode_property_stream_values_at_depth(&bytes, &mut stream, package, scope).unwrap();
        (stream, filter.calls.into_inner())
    }

    #[test]
    fn a_failure_without_text_budget_says_nothing_about_a_reading_with_one() {
        let failed = FailedReads::default();
        let (spent, whole) = (TextBudget::of(0), TextBudget::default());
        let scope = |budget| DecodeScope {
            failed_reads: Some(&failed),
            text_budget: Some(budget),
            is_reread: true,
            ..DecodeScope::root(None)
        };
        let bytes = Span::new(0, 8).unwrap();
        let reading = || Reading::NiagaraVariable("Count");
        scope(&spent).remember_failure(bytes, reading, None);
        assert!(scope(&spent).failure(bytes, reading).is_some());
        assert!(scope(&whole).failure(bytes, reading).is_none());
    }

    #[test]
    fn a_second_reading_gives_what_it_would_without_a_memory() {
        for case in cases() {
            for levels in 0..=6 {
                let remembered = decode(&case, levels, false);
                WITHOUT_MEMORY.set(true);
                let reference = decode(&case, levels, false);
                WITHOUT_MEMORY.set(false);
                assert_eq!(remembered.0, reference.0, "{}, {levels} levels", case.name);
                assert!(remembered.1 <= reference.1);
                // The case does what it is for: each level is read at least twice.
                assert!(reference.1 >= 1 << levels, "{}: {}", case.name, reference.1);
            }
        }
    }

    #[test]
    fn a_filter_that_keeps_state_is_asked_every_time() {
        for case in cases() {
            let decoded = decode(&case, 4, true);
            WITHOUT_MEMORY.set(true);
            let reference = decode(&case, 4, true);
            WITHOUT_MEMORY.set(false);
            assert_eq!(decoded, reference, "{}", case.name);
        }
    }

    #[test]
    fn nested_second_readings_do_not_double_the_work() {
        for case in cases() {
            let records = [10, 20].map(|levels| decode(&case, levels, false).1);
            println!("{}: {records:?}", case.name);
            assert!(records[1] < 5000, "{}: {records:?}", case.name);
        }
    }
}
