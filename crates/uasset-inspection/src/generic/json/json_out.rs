//! A compact JSON byte writer for the generic inspection stream.
//!
//! Its output is byte for byte what `serde_json` writes for the same document. Writing fixed keys
//! as whole fragments and checking each package name for escapes once is what serde's per-key,
//! per-value interface cannot do.

use std::io;

use serde::Serialize;
use uasset_parser::archive::{Guid, NameRef};
use uasset_parser::package::{Package, PackageIndex};

/// Bytes gathered before they are handed to the caller's writer.
const FLUSH_BYTES: usize = 64 * 1024;

#[derive(Clone, Copy, Eq, PartialEq)]
enum NameText {
    Unknown,
    Plain,
    Escaped,
}

pub(super) struct JsonOut<'a> {
    package: &'a Package,
    buffer: Vec<u8>,
    writer: Option<&'a mut dyn io::Write>,
    /// Whether each package name needs escaping, decided at its first use.
    names: Vec<NameText>,
}

impl<'a> JsonOut<'a> {
    /// Hands the document to `writer` in blocks.
    pub(super) fn streaming(package: &'a Package, writer: &'a mut dyn io::Write) -> Self {
        Self {
            writer: Some(writer),
            ..Self::buffered(package, FLUSH_BYTES + FLUSH_BYTES / 4)
        }
    }

    /// Keeps the whole document; [`Self::finish`] returns it.
    pub(super) fn buffered(package: &'a Package, capacity: usize) -> Self {
        Self {
            package,
            buffer: Vec::with_capacity(capacity),
            writer: None,
            names: vec![NameText::Unknown; package.names.len()],
        }
    }

    pub(super) fn package(&self) -> &'a Package {
        self.package
    }

    /// Passes a full buffer on.
    #[inline]
    pub(super) fn flush_full(&mut self) -> io::Result<()> {
        if self.buffer.len() < FLUSH_BYTES {
            return Ok(());
        }
        self.flush()
    }

    #[cold]
    fn flush(&mut self) -> io::Result<()> {
        if let Some(writer) = &mut self.writer {
            writer.write_all(&self.buffer)?;
            self.buffer.clear();
        }
        Ok(())
    }

    /// Writes what is left, returning the document when there is no writer to hand it to.
    pub(super) fn finish(mut self) -> io::Result<Vec<u8>> {
        self.flush()?;
        Ok(self.buffer)
    }

    /// Appends text that is already JSON.
    #[inline]
    pub(super) fn raw(&mut self, json: &str) {
        self.buffer.extend_from_slice(json.as_bytes());
    }

    #[inline]
    pub(super) fn string(&mut self, text: &str) -> io::Result<()> {
        if needs_escape(text.as_bytes()) {
            return self.value(text);
        }
        self.plain(text);
        Ok(())
    }

    /// Writes a string known to need no escaping.
    #[inline]
    pub(super) fn plain(&mut self, text: &str) {
        self.buffer.reserve(text.len() + 2);
        self.buffer.push(b'"');
        self.buffer.extend_from_slice(text.as_bytes());
        self.buffer.push(b'"');
    }

    pub(super) fn name(&mut self, name: NameRef) -> io::Result<()> {
        let Some((base, number)) = self.package.resolve_name_parts(name) else {
            self.raw("\"<unresolved>\"");
            return Ok(());
        };
        let Some(state) = usize::try_from(name.index().get())
            .ok()
            .and_then(|index| self.names.get_mut(index))
        else {
            return self.string(base);
        };
        if *state == NameText::Unknown {
            *state = if needs_escape(base.as_bytes()) {
                NameText::Escaped
            } else {
                NameText::Plain
            };
        }
        if *state == NameText::Escaped {
            return if number == 0 {
                self.value(base)
            } else {
                self.value(&format!("{base}_{}", number - 1))
            };
        }
        if number == 0 {
            self.plain(base);
            return Ok(());
        }
        self.buffer.reserve(base.len() + 13);
        self.buffer.push(b'"');
        self.buffer.extend_from_slice(base.as_bytes());
        self.buffer.push(b'_');
        self.value(&(number - 1))?;
        self.buffer.push(b'"');
        Ok(())
    }

    pub(super) fn object(&mut self, index: PackageIndex) -> io::Result<()> {
        match (index, self.package.resolve_index_str(index)) {
            (PackageIndex::Null, _) | (_, None) => {
                self.raw("null");
                Ok(())
            }
            (_, Some(path)) => self.string(path),
        }
    }

    pub(super) fn guid(&mut self, guid: &Guid) {
        const HEX: &[u8; 16] = b"0123456789abcdef";
        let mut text = [b'-'; 37];
        text[0] = b'"';
        text[36] = b'"';
        for (word, digits) in [guid.a, guid.b, guid.c, guid.d]
            .into_iter()
            .zip(text[1..].chunks_mut(9))
        {
            for (digit, output) in digits.iter_mut().take(8).enumerate() {
                *output = HEX[((word >> (28 - digit * 4)) & 0x0f) as usize];
            }
        }
        self.buffer.extend_from_slice(&text);
    }

    /// Single-precision values are written as the double they widen to.
    #[inline]
    pub(super) fn float(&mut self, value: f32) -> io::Result<()> {
        self.value(&f64::from(value))
    }

    /// Serializes a number, or any part of the document that is not worth writing by hand.
    #[inline]
    pub(super) fn value<T: Serialize + ?Sized>(&mut self, value: &T) -> io::Result<()> {
        let block = Block {
            buffer: &mut self.buffer,
            writer: self.writer.as_deref_mut(),
        };
        serde_json::to_writer(block, value).map_err(io::Error::from)
    }

    /// Writes `[item,item]`.
    #[inline]
    pub(super) fn array<T>(
        &mut self,
        items: impl IntoIterator<Item = T>,
        mut write: impl FnMut(&mut Self, T) -> io::Result<()>,
    ) -> io::Result<()> {
        self.raw("[");
        for (index, item) in items.into_iter().enumerate() {
            if index > 0 {
                self.raw(",");
            }
            write(self, item)?;
            self.flush_full()?;
        }
        self.raw("]");
        Ok(())
    }
}

/// Where Serde writes one value: into the buffer, passing it on as it fills. A writer that limits
/// the output can then stop a value whose escapes make it far larger than the package's bytes.
struct Block<'b, 'w> {
    buffer: &'b mut Vec<u8>,
    writer: Option<&'b mut (dyn io::Write + 'w)>,
}

impl io::Write for Block<'_, '_> {
    #[inline]
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.write_all(bytes).map(|()| bytes.len())
    }

    #[inline]
    fn write_all(&mut self, bytes: &[u8]) -> io::Result<()> {
        self.buffer.extend_from_slice(bytes);
        if self.buffer.len() >= FLUSH_BYTES
            && let Some(writer) = &mut self.writer
        {
            writer.write_all(self.buffer)?;
            self.buffer.clear();
        }
        Ok(())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

/// Whether JSON must escape any byte: a control character, a quote or a backslash.
#[inline]
fn needs_escape(text: &[u8]) -> bool {
    let Some(last) = text.last_chunk::<8>() else {
        return text
            .iter()
            .any(|&byte| byte < 0x20 || byte == b'"' || byte == b'\\');
    };
    let (chunks, _) = text.as_chunks::<8>();
    // The last eight bytes overlap the final whole chunk instead of needing a byte loop.
    chunks
        .iter()
        .fold(word_needs_escape(*last), |found, chunk| {
            found | word_needs_escape(*chunk)
        })
        != 0
}

/// Nonzero when one of eight bytes needs escaping.
#[inline]
fn word_needs_escape(bytes: [u8; 8]) -> u64 {
    const ONES: u64 = u64::from_ne_bytes([1; 8]);
    const HIGH: u64 = u64::from_ne_bytes([0x80; 8]);
    let word = u64::from_ne_bytes(bytes);
    let zero_bytes = |word: u64| word.wrapping_sub(ONES) & !word;
    let control = word.wrapping_sub(ONES * 0x20) & !word;
    let quote = zero_bytes(word ^ (ONES * u64::from(b'"')));
    let backslash = zero_bytes(word ^ (ONES * u64::from(b'\\')));
    (control | quote | backslash) & HIGH
}

#[cfg(test)]
mod tests {
    use super::{FLUSH_BYTES, needs_escape};

    /// A value many times larger than a block reaches the writer in blocks, so a writer that
    /// limits the output stops it early.
    #[test]
    fn a_value_that_grows_when_escaped_is_written_in_blocks() {
        struct Limited {
            taken: usize,
            largest: usize,
        }
        impl std::io::Write for Limited {
            fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
                self.largest = self.largest.max(bytes.len());
                self.taken += bytes.len();
                if self.taken > 4 * FLUSH_BYTES {
                    return Err(std::io::Error::other("limit"));
                }
                Ok(bytes.len())
            }

            fn flush(&mut self) -> std::io::Result<()> {
                Ok(())
            }
        }
        let bytes = include_bytes!("../../../../../fixtures/graph-pin-text/4.27/BP_Keys.uasset");
        let path = "\u{1}".repeat(1024 * 1024);
        let mut writer = Limited {
            taken: 0,
            largest: 0,
        };
        assert!(crate::generic::write_inspection_json(&path, bytes, &mut writer).is_err());
        assert!(writer.largest < 2 * FLUSH_BYTES, "{}", writer.largest);
        assert!(writer.taken < 6 * FLUSH_BYTES, "{}", writer.taken);
    }

    #[test]
    fn finds_every_byte_json_escapes_at_every_position() {
        for length in 0..40_usize {
            let clean = vec![b'a'; length];
            assert!(!needs_escape(&clean), "length {length}");
            for position in 0..length {
                for byte in 0..=u8::MAX {
                    let mut text = clean.clone();
                    text[position] = byte;
                    let expected = byte < 0x20 || byte == b'"' || byte == b'\\';
                    assert_eq!(needs_escape(&text), expected, "{byte:#04x} at {position}");
                }
            }
        }
        for text in ["é", "日本語テキスト", "a\u{7f}b", "emoji 🎮 text here"] {
            assert!(!needs_escape(text.as_bytes()), "{text}");
            assert_eq!(serde_json::to_string(text).unwrap(), format!("\"{text}\""));
        }
    }
}
