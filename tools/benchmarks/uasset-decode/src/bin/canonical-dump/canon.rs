//! Streaming writer for canonical values, and the occurrence counts taken while writing them.
//! The format is defined by `blood/uasset/docs/canonical-dump.md`.

use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::io::{self, Write};

use sha2::{Digest, Sha256};

const BUFFER_BYTES: usize = 64 * 1024;

pub trait Encode {
    fn encode(&self, canon: &mut Canon<'_>);
}

/// How often each enum tag, and each state of an optional, list or boolean field, was written.
pub struct Coverage {
    tags: BTreeMap<(&'static str, &'static str), u64>,
    fields: BTreeMap<(&'static str, &'static str), u64>,
}

impl Coverage {
    /// Starts every tag of `families` at zero, so the ones that never occur are still listed.
    pub fn new(families: &[(&'static str, &'static [&'static str])]) -> Self {
        let tags = families
            .iter()
            .flat_map(|(family, tags)| tags.iter().map(|tag| ((*family, *tag), 0)))
            .collect();
        Self {
            tags,
            fields: BTreeMap::new(),
        }
    }

    fn tag(&mut self, family: &'static str, tag: &'static str) {
        match self.tags.get_mut(&(family, tag)) {
            Some(count) => *count += 1,
            None => panic!("{family}::{tag} is missing from the coverage families"),
        }
    }

    fn field(&mut self, field: &'static str, state: &'static str) {
        // The opposite state is listed at zero when it never occurs.
        let opposite = match state {
            "some" => "none",
            "none" => "some",
            "filled" => "empty",
            "empty" => "filled",
            "true" => "false",
            _ => "true",
        };
        self.fields.entry((field, opposite)).or_default();
        *self.fields.entry((field, state)).or_default() += 1;
    }

    pub fn write(&self, out: &mut dyn Write) -> io::Result<()> {
        for (section, counts) in [("tag", &self.tags), ("field", &self.fields)] {
            for ((family, name), count) in counts {
                writeln!(out, "{section}\t{family}\t{name}\t{count}")?;
            }
        }
        Ok(())
    }
}

enum Sink<'a> {
    Hash(Sha256),
    Output(&'a mut dyn Write, io::Result<()>),
}

pub struct Canon<'a> {
    buffer: Vec<u8>,
    sink: Sink<'a>,
    bytes: u64,
    comma: bool,
    coverage: Option<&'a mut Coverage>,
    /// The struct field or enum payload being written, for the coverage counts.
    field: &'static str,
}

impl<'a> Canon<'a> {
    fn new(sink: Sink<'a>, coverage: Option<&'a mut Coverage>) -> Self {
        Self {
            buffer: Vec::with_capacity(BUFFER_BYTES + 256),
            sink,
            bytes: 0,
            comma: false,
            coverage,
            field: "",
        }
    }

    fn drain(&mut self) {
        self.bytes += self.buffer.len() as u64;
        match &mut self.sink {
            Sink::Hash(hash) => hash.update(&self.buffer),
            // The first failure is kept and reported by `print`.
            Sink::Output(out, status) => {
                if status.is_ok() {
                    *status = out.write_all(&self.buffer);
                }
            }
        }
        self.buffer.clear();
    }

    fn token(&mut self, write: impl FnOnce(&mut Vec<u8>)) {
        if self.comma {
            self.buffer.push(b',');
        }
        write(&mut self.buffer);
        self.comma = true;
        if self.buffer.len() >= BUFFER_BYTES {
            self.drain();
        }
    }

    pub fn array(&mut self, contents: impl FnOnce(&mut Self)) {
        self.token(|buffer| buffer.push(b'['));
        self.comma = false;
        contents(self);
        self.buffer.push(b']');
        self.comma = true;
    }

    pub fn null(&mut self) {
        self.token(|buffer| buffer.extend_from_slice(b"null"));
    }

    pub fn display(&mut self, value: impl std::fmt::Display) {
        self.token(|buffer| {
            // Writing to a `Vec` cannot fail.
            let _ = write!(buffer, "{value}");
        });
    }

    pub fn string(&mut self, value: &str) {
        self.token(|buffer| buffer.push(b'"'));
        let mut units = [0_u16; 2];
        for character in value.chars() {
            match character {
                '"' | '\\' => self.buffer.extend_from_slice(&[b'\\', character as u8]),
                ' '..='~' => self.buffer.push(character as u8),
                _ => {
                    let mut escaped = String::with_capacity(12);
                    for unit in character.encode_utf16(&mut units) {
                        let _ = write!(escaped, "\\u{unit:04x}");
                    }
                    self.buffer.extend_from_slice(escaped.as_bytes());
                }
            }
            if self.buffer.len() >= BUFFER_BYTES {
                self.drain();
            }
        }
        self.buffer.push(b'"');
    }

    /// Writes an enum tag and counts it.
    pub fn tag(&mut self, family: &'static str, tag: &'static str) {
        if let Some(coverage) = &mut self.coverage {
            coverage.tag(family, tag);
        }
        self.string(tag);
    }

    pub fn enter(&mut self, field: &'static str) {
        self.field = field;
    }

    fn state(&mut self, state: &'static str) {
        if let Some(coverage) = &mut self.coverage {
            coverage.field(self.field, state);
        }
    }

    pub fn list<'v, T: Encode + 'v>(&mut self, values: impl ExactSizeIterator<Item = &'v T>) {
        self.state(if values.len() == 0 { "empty" } else { "filled" });
        let field = self.field;
        self.array(|canon| {
            for value in values {
                canon.enter(field);
                value.encode(canon);
            }
        });
    }
}

/// The SHA-256 (lowercase hex) and length of a value's canonical bytes.
pub fn digest(value: &dyn Encode, coverage: Option<&mut Coverage>) -> (String, u64) {
    let mut canon = Canon::new(Sink::Hash(Sha256::new()), coverage);
    value.encode(&mut canon);
    canon.drain();
    let Sink::Hash(hash) = canon.sink else {
        unreachable!("the sink is fixed at construction");
    };
    (format!("{:x}", hash.finalize()), canon.bytes)
}

/// Streams a value's canonical bytes to `out`.
pub fn print(value: &dyn Encode, out: &mut dyn Write) -> io::Result<()> {
    let mut canon = Canon::new(Sink::Output(out, Ok(())), None);
    value.encode(&mut canon);
    canon.drain();
    match canon.sink {
        Sink::Output(_, status) => status,
        Sink::Hash(_) => unreachable!("the sink is fixed at construction"),
    }
}

macro_rules! integers {
    ($($type:ty),*) => {$(
        impl Encode for $type {
            fn encode(&self, canon: &mut Canon<'_>) {
                canon.display(self);
            }
        }
    )*};
}
integers!(u8, u16, u32, u64, i8, i32, i64, usize);

impl Encode for bool {
    fn encode(&self, canon: &mut Canon<'_>) {
        canon.state(if *self { "true" } else { "false" });
        canon.display(self);
    }
}

impl Encode for f32 {
    fn encode(&self, canon: &mut Canon<'_>) {
        canon.display(format_args!("\"{:08x}\"", self.to_bits()));
    }
}

impl Encode for f64 {
    fn encode(&self, canon: &mut Canon<'_>) {
        canon.display(format_args!("\"{:016x}\"", self.to_bits()));
    }
}

impl Encode for str {
    fn encode(&self, canon: &mut Canon<'_>) {
        canon.string(self);
    }
}

impl Encode for String {
    fn encode(&self, canon: &mut Canon<'_>) {
        canon.string(self);
    }
}

impl Encode for std::borrow::Cow<'static, str> {
    fn encode(&self, canon: &mut Canon<'_>) {
        canon.string(self);
    }
}

impl<T: Encode + ?Sized> Encode for &T {
    fn encode(&self, canon: &mut Canon<'_>) {
        (**self).encode(canon);
    }
}

impl<T: Encode + ?Sized> Encode for Box<T> {
    fn encode(&self, canon: &mut Canon<'_>) {
        (**self).encode(canon);
    }
}

impl<T: Encode> Encode for Option<T> {
    fn encode(&self, canon: &mut Canon<'_>) {
        match self {
            Some(value) => {
                canon.state("some");
                value.encode(canon);
            }
            None => {
                canon.state("none");
                canon.null();
            }
        }
    }
}

impl<T: Encode> Encode for Vec<T> {
    fn encode(&self, canon: &mut Canon<'_>) {
        canon.list(self.iter());
    }
}

/// `[[key,value],...]` in ascending key order.
impl<T: Encode> Encode for BTreeMap<String, T> {
    fn encode(&self, canon: &mut Canon<'_>) {
        canon.state(if self.is_empty() { "empty" } else { "filled" });
        let field = canon.field;
        canon.array(|canon| {
            for (key, value) in self {
                canon.array(|canon| {
                    canon.string(key);
                    canon.enter(field);
                    value.encode(canon);
                });
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text(value: &dyn Encode) -> String {
        let mut out = Vec::new();
        print(value, &mut out).unwrap();
        let out = String::from_utf8(out).unwrap();
        let (hash, bytes) = digest(value, None);
        assert_eq!(bytes, out.len() as u64);
        assert_eq!(hash, format!("{:x}", Sha256::digest(out.as_bytes())));
        out
    }

    #[test]
    fn strings_are_ascii_with_lowercase_utf16_escapes() {
        assert_eq!(text(&"a\"b\\c/ ~"), r#""a\"b\\c/ ~""#);
        assert_eq!(
            text(&"\0\n\t\r\u{1f}\u{7f}"),
            r#""\u0000\u000a\u0009\u000d\u001f\u007f""#
        );
        assert_eq!(
            text(&"é保\u{fffd}\u{ffff}"),
            r#""\u00e9\u4fdd\ufffd\uffff""#
        );
        assert_eq!(text(&"😀\u{10ffff}"), r#""\ud83d\ude00\udbff\udfff""#);
        assert_eq!(text(&""), r#""""#);
    }

    #[test]
    fn floats_are_their_bits() {
        assert_eq!(text(&1.0_f32), r#""3f800000""#);
        assert_eq!(text(&-0.0_f32), r#""80000000""#);
        assert_eq!(text(&f32::from_bits(1)), r#""00000001""#);
        assert_eq!(text(&f32::from_bits(0x7fa0_0001)), r#""7fa00001""#);
        assert_eq!(text(&1.0_f64), r#""3ff0000000000000""#);
        assert_eq!(text(&f64::NEG_INFINITY), r#""fff0000000000000""#);
        assert_eq!(text(&0.0_f64), r#""0000000000000000""#);
        assert_eq!(
            text(&f64::from_bits(0x7ff8_0000_0000_beef)),
            r#""7ff800000000beef""#
        );
    }

    #[test]
    fn containers_separate_values_and_large_values_cross_the_buffer() {
        assert_eq!(text(&vec![Some(1_u8), None]), "[1,null]");
        assert_eq!(
            text(&vec![vec![1_i32], vec![], vec![-2, 3]]),
            "[[1],[],[-2,3]]"
        );
        assert_eq!(text(&vec![u64::MAX]), "[18446744073709551615]");
        assert_eq!(text(&i64::MIN), "-9223372036854775808");
        let map = BTreeMap::from([("b".to_owned(), true), ("a".to_owned(), false)]);
        assert_eq!(text(&map), r#"[["a",false],["b",true]]"#);
        let long = "é".repeat(BUFFER_BYTES);
        assert_eq!(text(&long).len(), 6 * BUFFER_BYTES + 2);
        assert_eq!(text(&vec![7_u8; BUFFER_BYTES]).len(), 2 * BUFFER_BYTES + 1);
    }
}
