//! The package list: one path per line, optionally with one mutation applied after reading.

use std::error::Error;
use std::str::FromStr;

use crate::Fallible;
use crate::canon::{Canon, Encode};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Mutation {
    /// Keep the first `length` bytes.
    Truncate { length: u64 },
    /// Exclusive-or one byte with `mask`.
    Xor { offset: u64, mask: u8 },
    /// Overwrite four bytes with a little-endian value.
    U32 { offset: u64, value: u32 },
}

impl Mutation {
    /// A mutation that does not fit inside the file leaves it unchanged.
    pub fn apply(self, bytes: &mut Vec<u8>) {
        match self {
            Self::Truncate { length } => {
                bytes.truncate(usize::try_from(length).unwrap_or(usize::MAX));
            }
            Self::Xor { offset, mask } => {
                if let Some(byte) = position(offset).and_then(|at| bytes.get_mut(at)) {
                    *byte ^= mask;
                }
            }
            Self::U32 { offset, value } => {
                let field = position(offset)
                    .and_then(|at| Some(at..at.checked_add(4)?))
                    .and_then(|range| bytes.get_mut(range));
                if let Some(field) = field {
                    field.copy_from_slice(&value.to_le_bytes());
                }
            }
        }
    }
}

fn position(offset: u64) -> Option<usize> {
    usize::try_from(offset).ok()
}

impl Encode for Mutation {
    fn encode(&self, canon: &mut Canon<'_>) {
        canon.array(|canon| match *self {
            Self::Truncate { length } => {
                canon.string("trunc");
                length.encode(canon);
            }
            Self::Xor { offset, mask } => {
                canon.string("xor");
                offset.encode(canon);
                mask.encode(canon);
            }
            Self::U32 { offset, value } => {
                canon.string("u32");
                offset.encode(canon);
                value.encode(canon);
            }
        });
    }
}

#[derive(Debug, Eq, PartialEq)]
pub struct Entry {
    pub path: String,
    pub mutation: Option<Mutation>,
}

/// Digits only: `str::parse` would also take a leading `+`.
fn number<T: FromStr<Err: Error + Send + Sync + 'static>>(text: &str) -> Fallible<T> {
    if !text.bytes().all(|byte| byte.is_ascii_digit()) {
        return Err(format!("not a decimal number: {text}").into());
    }
    Ok(text.parse()?)
}

pub fn parse_line(line: &str) -> Fallible<Entry> {
    let parts: Vec<&str> = line.split('\t').collect();
    let (path, mutation) = match parts.as_slice() {
        [path] => (path, None),
        [path, "trunc", length] => (
            path,
            Some(Mutation::Truncate {
                length: number(length)?,
            }),
        ),
        [path, "xor", offset, mask] => (
            path,
            Some(Mutation::Xor {
                offset: number(offset)?,
                mask: number(mask)?,
            }),
        ),
        [path, "u32", offset, value] => (
            path,
            Some(Mutation::U32 {
                offset: number(offset)?,
                value: number(value)?,
            }),
        ),
        _ => return Err("expected <path> or <path>\\t<trunc|xor|u32>\\t<args>".into()),
    };
    if path.is_empty() {
        return Err("empty path; every line must name a package".into());
    }
    Ok(Entry {
        path: (*path).to_owned(),
        mutation,
    })
}

pub fn read(contents: &str) -> Fallible<Vec<Entry>> {
    contents
        .lines()
        .enumerate()
        .map(|(index, line)| {
            parse_line(line).map_err(|error| format!("list line index {index}: {error}").into())
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mutated(line: &str) -> Vec<u8> {
        let mut bytes = vec![0x10, 0x11, 0x12, 0x13, 0x14, 0x15];
        let entry = parse_line(line).unwrap();
        assert_eq!(entry.path, "p q");
        if let Some(mutation) = entry.mutation {
            mutation.apply(&mut bytes);
        }
        bytes
    }

    #[test]
    fn a_plain_path_changes_nothing() {
        assert_eq!(mutated("p q"), [0x10, 0x11, 0x12, 0x13, 0x14, 0x15]);
    }

    #[test]
    fn truncation_keeps_a_prefix() {
        assert_eq!(mutated("p q\ttrunc\t2"), [0x10, 0x11]);
        assert_eq!(mutated("p q\ttrunc\t0"), [0_u8; 0]);
        assert_eq!(mutated("p q\ttrunc\t7").len(), 6);
    }

    #[test]
    fn xor_changes_one_byte_inside_the_file() {
        assert_eq!(
            mutated("p q\txor\t5\t128"),
            [0x10, 0x11, 0x12, 0x13, 0x14, 0x95]
        );
        assert_eq!(mutated("p q\txor\t6\t1"), mutated("p q"));
    }

    #[test]
    fn u32_is_little_endian_and_must_fit() {
        assert_eq!(
            mutated("p q\tu32\t2\t4026531841"),
            [0x10, 0x11, 0x01, 0x00, 0x00, 0xf0]
        );
        assert_eq!(mutated("p q\tu32\t3\t0"), mutated("p q"));
        assert_eq!(mutated("p q\tu32\t18446744073709551615\t0"), mutated("p q"));
    }

    #[test]
    fn malformed_lines_are_rejected() {
        for line in [
            "",
            "p\t",
            "p\tflip\t1",
            "p\ttrunc",
            "p\txor\t1\t256",
            "p\tu32\t-1\t0",
            "p\ttrunc\t+1",
        ] {
            assert!(parse_line(line).is_err(), "{line:?}");
        }
        assert_eq!(read("a\r\nb\n").unwrap().len(), 2);
        assert!(read("a\n\nb\n").is_err());
    }
}
