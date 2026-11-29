//! Bounded byte access and Unreal primitive wire decoding.

use std::borrow::Cow;
use std::{fmt, mem::size_of};

/// An absolute, half-open byte range in the source file.
#[derive(Clone, Copy, Debug, Default, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct Span {
    offset: u64,
    len: u64,
}

impl Span {
    /// Creates a span after checking that its end is representable.
    #[inline(always)]
    pub fn new(offset: u64, len: u64) -> Result<Self, ArchiveError> {
        offset.checked_add(len).ok_or_else(|| {
            ArchiveError::new(
                ArchiveErrorKind::IntegerOverflow,
                offset,
                "span",
                format!("span length {len} overflows its start offset"),
            )
        })?;
        Ok(Self { offset, len })
    }

    #[must_use]
    pub const fn offset(self) -> u64 {
        self.offset
    }

    #[must_use]
    pub const fn len(self) -> u64 {
        self.len
    }

    #[must_use]
    pub const fn is_empty(self) -> bool {
        self.len == 0
    }

    #[must_use]
    pub const fn end(self) -> u64 {
        self.offset + self.len
    }
}

/// Resource limits applied before allocation or repeated parsing.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ArchiveLimits {
    pub max_array_elements: usize,
    pub max_string_code_units: usize,
    pub max_allocation_bytes: usize,
}

impl Default for ArchiveLimits {
    fn default() -> Self {
        Self {
            max_array_elements: 1_000_000,
            max_string_code_units: 16 * 1024 * 1024,
            max_allocation_bytes: 256 * 1024 * 1024,
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ArchiveErrorKind {
    OutOfBounds,
    InvalidSeek,
    InvalidCount,
    InvalidBoolean,
    AllocationLimit,
    MissingNullTerminator,
    InvalidString,
    InvalidNameReference,
    IntegerOverflow,
}

/// A parse failure with an absolute source offset and logical field path.
#[derive(Clone, Eq, PartialEq)]
pub struct ArchiveError {
    // A small error keeps successful primitive Result values small as well.
    inner: Box<ArchiveErrorData>,
}

#[derive(Clone, Eq, PartialEq)]
struct ArchiveErrorData {
    kind: ArchiveErrorKind,
    offset: u64,
    path: String,
    detail: String,
}

impl ArchiveError {
    #[cold]
    fn new(
        kind: ArchiveErrorKind,
        offset: u64,
        path: impl fmt::Display,
        detail: impl Into<String>,
    ) -> Self {
        Self {
            inner: Box::new(ArchiveErrorData {
                kind,
                offset,
                path: path.to_string(),
                detail: detail.into(),
            }),
        }
    }

    #[must_use]
    pub const fn kind(&self) -> ArchiveErrorKind {
        self.inner.kind
    }

    #[must_use]
    pub const fn offset(&self) -> u64 {
        self.inner.offset
    }

    #[must_use]
    pub fn path(&self) -> &str {
        &self.inner.path
    }

    #[must_use]
    pub fn detail(&self) -> &str {
        &self.inner.detail
    }
}

impl fmt::Display for ArchiveError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            formatter,
            "{:?} at byte {} while reading {}: {}",
            self.inner.kind, self.inner.offset, self.inner.path, self.inner.detail
        )
    }
}

impl fmt::Debug for ArchiveError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("ArchiveError")
            .field("kind", &self.inner.kind)
            .field("offset", &self.inner.offset)
            .field("path", &self.inner.path)
            .field("detail", &self.inner.detail)
            .finish()
    }
}

impl std::error::Error for ArchiveError {}

#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct Guid {
    pub a: u32,
    pub b: u32,
    pub c: u32,
    pub d: u32,
}

impl Guid {
    #[must_use]
    pub const fn is_zero(self) -> bool {
        self.a == 0 && self.b == 0 && self.c == 0 && self.d == 0
    }
}

impl fmt::Display for Guid {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            formatter,
            "{:08x}-{:08x}-{:08x}-{:08x}",
            self.a, self.b, self.c, self.d
        )
    }
}

#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct IoHash([u8; Self::BYTE_LEN]);

impl IoHash {
    pub const BYTE_LEN: usize = 20;

    #[must_use]
    pub const fn from_bytes(bytes: [u8; Self::BYTE_LEN]) -> Self {
        Self(bytes)
    }

    #[must_use]
    pub const fn as_bytes(&self) -> &[u8; Self::BYTE_LEN] {
        &self.0
    }
}

impl Default for IoHash {
    fn default() -> Self {
        Self([0; Self::BYTE_LEN])
    }
}

#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct NameIndex(u32);

impl NameIndex {
    #[must_use]
    pub const fn get(self) -> u32 {
        self.0
    }
}

/// A package-scoped classic `FName` reference.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct NameRef {
    index: NameIndex,
    number: u32,
}

impl NameRef {
    #[must_use]
    pub const fn index(self) -> NameIndex {
        self.index
    }

    #[must_use]
    pub const fn number(self) -> u32 {
        self.number
    }

    pub(crate) const fn from_parts(index: u32, number: u32) -> Self {
        Self {
            index: NameIndex(index),
            number,
        }
    }
}

/// Cursor over an immutable source region. Every operation is bounded by `span_start..span_end`.
#[derive(Clone, Debug)]
pub struct Reader<'a> {
    source: &'a [u8],
    span_start: usize,
    span_end: usize,
    position: usize,
    limits: ArchiveLimits,
}

impl<'a> Reader<'a> {
    #[must_use]
    pub fn new(source: &'a [u8]) -> Self {
        Self::with_limits(source, ArchiveLimits::default())
    }

    #[must_use]
    pub fn with_limits(source: &'a [u8], limits: ArchiveLimits) -> Self {
        Self {
            source,
            span_start: 0,
            span_end: source.len(),
            position: 0,
            limits,
        }
    }

    #[must_use]
    pub const fn span(&self) -> Span {
        Span {
            offset: crate::convert::u64_from_usize(self.span_start),
            len: crate::convert::u64_from_usize(self.span_end - self.span_start),
        }
    }

    /// Returns the absolute cursor offset.
    #[must_use]
    pub const fn tell(&self) -> u64 {
        crate::convert::u64_from_usize(self.position)
    }

    #[must_use]
    pub const fn remaining(&self) -> u64 {
        crate::convert::u64_from_usize(self.span_end - self.position)
    }

    #[inline(always)]
    pub(crate) const fn remaining_usize(&self) -> usize {
        self.span_end - self.position
    }

    #[inline(always)]
    pub(crate) fn remaining_slice(&self) -> &'a [u8] {
        &self.source[self.position..self.span_end]
    }

    #[inline(always)]
    pub(crate) fn advance_unchecked_bounded(&mut self, byte_count: usize) {
        debug_assert!(byte_count <= self.span_end - self.position);
        self.position += byte_count;
    }

    #[cold]
    #[inline(never)]
    fn invalid_seek_error(&self, absolute_offset: u64, path: &dyn fmt::Display) -> ArchiveError {
        ArchiveError::new(
            ArchiveErrorKind::InvalidSeek,
            self.tell(),
            path,
            format!(
                "target {absolute_offset} is outside bounded span {}..{}",
                self.span_start, self.span_end
            ),
        )
    }

    #[cold]
    #[inline(never)]
    fn out_of_bounds_error(&self, byte_count: usize, path: &dyn fmt::Display) -> ArchiveError {
        ArchiveError::new(
            ArchiveErrorKind::OutOfBounds,
            self.tell(),
            path,
            format!(
                "requested {byte_count} bytes with only {} remaining",
                self.span_end - self.position
            ),
        )
    }

    #[cold]
    #[inline(never)]
    fn read_overflow_error(&self, byte_count: usize, path: &dyn fmt::Display) -> ArchiveError {
        ArchiveError::new(
            ArchiveErrorKind::IntegerOverflow,
            self.tell(),
            path,
            format!("read length {byte_count} overflows the cursor"),
        )
    }

    #[cold]
    #[inline(never)]
    fn invalid_bool_error(offset: u64, value: u32, path: &dyn fmt::Display) -> ArchiveError {
        ArchiveError::new(
            ArchiveErrorKind::InvalidBoolean,
            offset,
            path,
            format!("archive bool must be 0 or 1, got {value}"),
        )
    }

    #[inline(always)]
    pub fn seek(
        &mut self,
        absolute_offset: u64,
        path: &(impl fmt::Display + ?Sized),
    ) -> Result<(), ArchiveError> {
        let Ok(target) = usize::try_from(absolute_offset) else {
            return Err(self.invalid_seek_error(absolute_offset, &path));
        };
        if target < self.span_start || target > self.span_end {
            return Err(self.invalid_seek_error(absolute_offset, &path));
        }
        self.position = target;
        Ok(())
    }

    #[inline(always)]
    pub fn skip(
        &mut self,
        byte_count: u64,
        path: &(impl fmt::Display + ?Sized),
    ) -> Result<(), ArchiveError> {
        let target = self.tell().checked_add(byte_count).ok_or_else(|| {
            ArchiveError::new(
                ArchiveErrorKind::IntegerOverflow,
                self.tell(),
                path,
                format!("skip length {byte_count} overflows the cursor"),
            )
        })?;
        self.seek(target, path)
    }

    /// Creates an independently positioned child reader inside this reader's region.
    #[inline(always)]
    pub fn bounded(
        &self,
        span: Span,
        path: &(impl fmt::Display + ?Sized),
    ) -> Result<Self, ArchiveError> {
        let start = usize::try_from(span.offset).ok();
        let end = usize::try_from(span.end()).ok();
        let (Some(start), Some(end)) = (start, end) else {
            return Err(self.child_out_of_bounds_error(span, &path));
        };
        if start < self.span_start || end > self.span_end {
            return Err(self.child_out_of_bounds_error(span, &path));
        }
        Ok(Self {
            source: self.source,
            span_start: start,
            span_end: end,
            position: start,
            limits: self.limits,
        })
    }

    #[cold]
    #[inline(never)]
    fn child_out_of_bounds_error(&self, span: Span, path: &dyn fmt::Display) -> ArchiveError {
        ArchiveError::new(
            ArchiveErrorKind::OutOfBounds,
            span.offset,
            path,
            format!(
                "child span {}..{} is outside parent span {}..{}",
                span.offset,
                span.end(),
                self.span_start,
                self.span_end
            ),
        )
    }

    /// Takes the next `byte_count` bytes as a child reader and advances this reader.
    #[inline(always)]
    pub fn take_bounded(
        &mut self,
        byte_count: u64,
        path: &(impl fmt::Display + ?Sized),
    ) -> Result<Self, ArchiveError> {
        let span = Span::new(self.tell(), byte_count)?;
        let child = self.bounded(span, path)?;
        self.position = child.span_end;
        Ok(child)
    }

    // Keep constant-sized scalar loads visible to callers instead of copying a full
    // Result through an out-of-line byte-reader call for every primitive.
    #[inline(always)]
    pub fn read_bytes(
        &mut self,
        byte_count: usize,
        path: &(impl fmt::Display + ?Sized),
    ) -> Result<&'a [u8], ArchiveError> {
        let Some(end) = self.position.checked_add(byte_count) else {
            return Err(self.read_overflow_error(byte_count, &path));
        };
        if end > self.span_end {
            return Err(self.out_of_bounds_error(byte_count, &path));
        }
        let start = self.position;
        self.position = end;
        Ok(&self.source[start..end])
    }

    #[inline(always)]
    pub fn read_u8(&mut self, path: &(impl fmt::Display + ?Sized)) -> Result<u8, ArchiveError> {
        let pos = self.position;
        if pos >= self.span_end {
            return Err(self.out_of_bounds_error(1, &path));
        }
        self.position = pos + 1;
        Ok(self.source[pos])
    }

    #[inline(always)]
    pub fn read_i8(&mut self, path: &(impl fmt::Display + ?Sized)) -> Result<i8, ArchiveError> {
        Ok(i8::from_le_bytes([self.read_u8(path)?]))
    }

    #[inline(always)]
    pub fn read_u16(&mut self, path: &(impl fmt::Display + ?Sized)) -> Result<u16, ArchiveError> {
        Ok(u16::from_le_bytes(self.read_array(path)?))
    }

    #[inline(always)]
    pub fn read_i16(&mut self, path: &(impl fmt::Display + ?Sized)) -> Result<i16, ArchiveError> {
        Ok(i16::from_le_bytes(self.read_array(path)?))
    }

    #[inline(always)]
    pub fn read_u32(&mut self, path: &(impl fmt::Display + ?Sized)) -> Result<u32, ArchiveError> {
        Ok(u32::from_le_bytes(self.read_array(path)?))
    }

    #[inline(always)]
    pub fn read_bool(&mut self, path: &(impl fmt::Display + ?Sized)) -> Result<bool, ArchiveError> {
        let offset = self.tell();
        match self.read_u32(path)? {
            0 => Ok(false),
            1 => Ok(true),
            value => Err(Self::invalid_bool_error(offset, value, &path)),
        }
    }

    #[inline(always)]
    pub fn read_i32(&mut self, path: &(impl fmt::Display + ?Sized)) -> Result<i32, ArchiveError> {
        Ok(i32::from_le_bytes(self.read_array(path)?))
    }

    #[inline(always)]
    pub fn read_u64(&mut self, path: &(impl fmt::Display + ?Sized)) -> Result<u64, ArchiveError> {
        Ok(u64::from_le_bytes(self.read_array(path)?))
    }

    #[inline(always)]
    pub fn read_i64(&mut self, path: &(impl fmt::Display + ?Sized)) -> Result<i64, ArchiveError> {
        Ok(i64::from_le_bytes(self.read_array(path)?))
    }

    #[inline(always)]
    pub fn read_f32(&mut self, path: &(impl fmt::Display + ?Sized)) -> Result<f32, ArchiveError> {
        Ok(f32::from_le_bytes(self.read_array(path)?))
    }

    #[inline(always)]
    pub fn read_f64(&mut self, path: &(impl fmt::Display + ?Sized)) -> Result<f64, ArchiveError> {
        Ok(f64::from_le_bytes(self.read_array(path)?))
    }

    #[inline]
    pub fn read_guid(&mut self, path: &(impl fmt::Display + ?Sized)) -> Result<Guid, ArchiveError> {
        let pos = self.position;
        if self.span_end - pos >= 16 {
            let bytes = &self.source[pos..pos + 16];
            self.position = pos + 16;
            return Ok(Guid {
                a: u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]),
                b: u32::from_le_bytes([bytes[4], bytes[5], bytes[6], bytes[7]]),
                c: u32::from_le_bytes([bytes[8], bytes[9], bytes[10], bytes[11]]),
                d: u32::from_le_bytes([bytes[12], bytes[13], bytes[14], bytes[15]]),
            });
        }
        self.read_guid_slow(&path)
    }

    #[cold]
    #[inline(never)]
    fn read_guid_slow(&mut self, path: &dyn fmt::Display) -> Result<Guid, ArchiveError> {
        Ok(Guid {
            a: self.read_u32(&format_args!("{path}.A"))?,
            b: self.read_u32(&format_args!("{path}.B"))?,
            c: self.read_u32(&format_args!("{path}.C"))?,
            d: self.read_u32(&format_args!("{path}.D"))?,
        })
    }

    pub fn read_io_hash(
        &mut self,
        path: &(impl fmt::Display + ?Sized),
    ) -> Result<IoHash, ArchiveError> {
        Ok(IoHash(self.read_array(path)?))
    }

    // Probe only complete valid prefixes. A miss preserves the ordinary field/error order.
    #[inline]
    pub(crate) fn try_read_type_header(&mut self, name_count: usize) -> Option<(NameRef, usize)> {
        let pos = self.position;
        if self.span_end - pos < 12 {
            return None;
        }
        let bytes = &self.source[pos..pos + 12];
        let index = u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]);
        let number = u32::from_le_bytes([bytes[4], bytes[5], bytes[6], bytes[7]]);
        let count = u32::from_le_bytes([bytes[8], bytes[9], bytes[10], bytes[11]]);
        if (index | number | count) & 0x8000_0000 != 0 || usize::try_from(index).ok()? >= name_count
        {
            return None;
        }
        let count = usize::try_from(count).ok()?;
        self.position = pos + 12;
        Some((
            NameRef {
                index: NameIndex(index),
                number,
            },
            count,
        ))
    }

    /// The well-formed name reference at the cursor, without advancing or validating it against a
    /// name map. `None` when fewer than 8 bytes remain or either half is negative.
    #[inline(always)]
    pub(crate) fn peek_name_ref(&self) -> Option<NameRef> {
        let pos = self.position;
        if self.span_end - pos < 8 {
            return None;
        }
        let bytes = &self.source[pos..pos + 8];
        let index = u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]);
        let number = u32::from_le_bytes([bytes[4], bytes[5], bytes[6], bytes[7]]);
        if (index | number) & 0x8000_0000 != 0 {
            return None;
        }
        Some(NameRef {
            index: NameIndex(index),
            number,
        })
    }

    #[inline(always)]
    pub fn read_name_ref(
        &mut self,
        path: &(impl fmt::Display + ?Sized),
    ) -> Result<NameRef, ArchiveError> {
        let pos = self.position;
        if self.span_end - pos >= 8 {
            let bytes = &self.source[pos..pos + 8];
            let index = u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]);
            let number = u32::from_le_bytes([bytes[4], bytes[5], bytes[6], bytes[7]]);
            if (index | number) & 0x8000_0000 == 0 {
                self.position = pos + 8;
                return Ok(NameRef {
                    index: NameIndex(index),
                    number,
                });
            }
        }
        self.read_name_ref_slow(&path)
    }

    #[cold]
    #[inline(never)]
    fn read_name_ref_slow(&mut self, path: &dyn fmt::Display) -> Result<NameRef, ArchiveError> {
        let index_offset = self.tell();
        let index = self.read_i32(&format_args!("{path}.NameIndex"))?;
        if index < 0 {
            return Err(ArchiveError::new(
                ArchiveErrorKind::InvalidNameReference,
                index_offset,
                format_args!("{path}.NameIndex"),
                format!("name index must be non-negative, got {index}"),
            ));
        }

        let number_offset = self.tell();
        let number = self.read_i32(&format_args!("{path}.Number"))?;
        if number < 0 {
            return Err(ArchiveError::new(
                ArchiveErrorKind::InvalidNameReference,
                number_offset,
                format_args!("{path}.Number"),
                format!("name number must be non-negative, got {number}"),
            ));
        }

        Ok(NameRef {
            index: NameIndex(crate::convert::u32_from_checked(index)),
            number: crate::convert::u32_from_checked(number),
        })
    }

    /// Reads `FSoftObjectPath` wire format: asset-path `FString` plus optional subpath `FString`.
    pub fn read_soft_object_path(
        &mut self,
        path: &(impl fmt::Display + ?Sized),
    ) -> Result<String, ArchiveError> {
        let asset_path = self.read_fstring(&format_args!("{path}.AssetPath"))?;
        if self.remaining() == 0 {
            return Ok(asset_path);
        }

        let sub_path = self.read_fstring(&format_args!("{path}.SubPath"))?;
        Ok(Self::format_soft_object_path(&asset_path, &sub_path))
    }

    /// Reads Unreal's signed-length, null-terminated serialized `FString`.
    pub fn read_fstring(
        &mut self,
        path: &(impl fmt::Display + ?Sized),
    ) -> Result<String, ArchiveError> {
        self.read_fstring_cow(path).map(Cow::into_owned)
    }

    /// Reads an `FString` like [`Reader::read_fstring`], borrowing the source bytes when the
    /// string is ASCII. Latin-1 and UTF-16 strings are decoded into an owned value; validation
    /// and errors are those of [`Reader::read_fstring`].
    pub fn read_fstring_cow(
        &mut self,
        path: &(impl fmt::Display + ?Sized),
    ) -> Result<Cow<'a, str>, ArchiveError> {
        self.read_framed_string(path, true)
    }

    /// Reads an `FSoftObjectPath` subpath string from the package summary table.
    ///
    /// Unlike a standard `FString`, this `FUtf8String`/workaround framing
    /// (`FSoftObjectPath::SerializePathWithoutFixup`, UE `SoftObjectPath.cpp`)
    /// stores an `i32` code-unit count followed by exactly that many units with
    /// **no guaranteed null terminator** — older saves stripped trailing nulls
    /// entirely. Read exactly `count` units and trim trailing nulls, which
    /// tolerates both the unterminated and null-terminated forms.
    pub(crate) fn read_soft_object_subpath(
        &mut self,
        path: &(impl fmt::Display + ?Sized),
    ) -> Result<String, ArchiveError> {
        self.read_soft_object_subpath_cow(path).map(Cow::into_owned)
    }

    /// [`Reader::read_soft_object_subpath`] borrowing ASCII text from the source.
    pub(crate) fn read_soft_object_subpath_cow(
        &mut self,
        path: &(impl fmt::Display + ?Sized),
    ) -> Result<Cow<'a, str>, ArchiveError> {
        self.read_framed_string(path, false)
    }

    /// Validates and steps over an `FString` exactly as [`Reader::read_fstring`] reads it, with
    /// the same errors, without building the decoded value.
    pub fn skip_fstring(
        &mut self,
        path: &(impl fmt::Display + ?Sized),
    ) -> Result<(), ArchiveError> {
        let length_offset = self.tell();
        match self.read_string_frame(path)? {
            StringFrame::Empty => Ok(()),
            StringFrame::Ansi(code_units) => self
                .read_ansi_content(code_units, length_offset, path, true)
                .map(drop),
            StringFrame::Wide(code_units) => {
                let content = self.read_wide_content(code_units, length_offset, path, true)?;
                if char::decode_utf16(wide_units(content)).any(|unit| unit.is_err()) {
                    return Err(invalid_utf16(content, length_offset, path));
                }
                Ok(())
            }
        }
    }

    fn read_string_frame(
        &mut self,
        path: &(impl fmt::Display + ?Sized),
    ) -> Result<StringFrame, ArchiveError> {
        let length_offset = self.tell();
        let signed_length = self.read_i32(&format_args!("{path}.Length"))?;
        match signed_length {
            0 => Ok(StringFrame::Empty),
            1.. => Ok(StringFrame::Ansi(crate::convert::u32_from_checked(
                signed_length,
            ))),
            i32::MIN => Err(ArchiveError::new(
                ArchiveErrorKind::InvalidCount,
                length_offset,
                format_args!("{path}.Length"),
                "wide string length cannot be i32::MIN",
            )),
            _ => Ok(StringFrame::Wide(signed_length.unsigned_abs())),
        }
    }

    fn read_framed_string(
        &mut self,
        path: &(impl fmt::Display + ?Sized),
        require_terminator: bool,
    ) -> Result<Cow<'a, str>, ArchiveError> {
        let length_offset = self.tell();
        match self.read_string_frame(path)? {
            StringFrame::Empty => Ok(Cow::Borrowed("")),
            StringFrame::Ansi(code_units) => {
                // Unreal's serialized ANSI form is an 8-bit code-unit string. This
                // one-to-one mapping is lossless for byte values and avoids assuming UTF-8.
                // ASCII content (the common case) borrows the source bytes.
                let content =
                    self.read_ansi_content(code_units, length_offset, path, require_terminator)?;
                Ok(encoding_rs::mem::decode_latin1(content))
            }
            StringFrame::Wide(code_units) => self
                .read_wide_string(code_units, length_offset, path, require_terminator)
                .map(Cow::Owned),
        }
    }

    /// Reads an Unreal `TArray` count and invokes `read_element` for each item.
    pub fn read_tarray<T>(
        &mut self,
        path: &(impl fmt::Display + ?Sized),
        minimum_element_size: usize,
        mut read_element: impl FnMut(&mut Self, usize) -> Result<T, ArchiveError>,
    ) -> Result<Vec<T>, ArchiveError> {
        let count_offset = self.tell();
        let count = self.read_count(&format_args!("{path}.Count"))?;
        let capacity = self.checked_vec_capacity_at::<T>(
            count,
            minimum_element_size,
            count_offset,
            &format_args!("{path}.Count"),
        )?;

        let mut values = Vec::with_capacity(capacity);
        for index in 0..count {
            values.push(read_element(self, index)?);
        }
        Ok(values)
    }

    pub fn checked_vec_capacity<T>(
        &self,
        count: usize,
        minimum_element_size: usize,
        path: &(impl fmt::Display + ?Sized),
    ) -> Result<usize, ArchiveError> {
        self.checked_vec_capacity_at::<T>(count, minimum_element_size, self.tell(), path)
    }

    fn checked_vec_capacity_at<T>(
        &self,
        count: usize,
        minimum_element_size: usize,
        offset: u64,
        path: &(impl fmt::Display + ?Sized),
    ) -> Result<usize, ArchiveError> {
        if count > self.limits.max_array_elements {
            return Err(ArchiveError::new(
                ArchiveErrorKind::InvalidCount,
                offset,
                path,
                format!(
                    "count {count} exceeds element limit {}",
                    self.limits.max_array_elements
                ),
            ));
        }
        self.validate_allocation(
            count,
            minimum_element_size.max(size_of::<T>()),
            offset,
            path,
        )?;
        self.validate_remaining(count, minimum_element_size, offset, path)?;
        Ok(count)
    }

    pub(crate) fn read_count(
        &mut self,
        path: &(impl fmt::Display + ?Sized),
    ) -> Result<usize, ArchiveError> {
        let offset = self.tell();
        let count = self.read_i32(path)?;
        if count < 0 {
            return Err(ArchiveError::new(
                ArchiveErrorKind::InvalidCount,
                offset,
                path,
                format!("count must be non-negative, got {count}"),
            ));
        }
        let count = crate::convert::usize_from_checked(count);
        if count > self.limits.max_array_elements {
            return Err(ArchiveError::new(
                ArchiveErrorKind::InvalidCount,
                offset,
                path,
                format!(
                    "count {count} exceeds element limit {}",
                    self.limits.max_array_elements
                ),
            ));
        }
        Ok(count)
    }

    fn validate_allocation(
        &self,
        count: usize,
        element_size: usize,
        offset: u64,
        path: &(impl fmt::Display + ?Sized),
    ) -> Result<(), ArchiveError> {
        let allocation = count.checked_mul(element_size).ok_or_else(|| {
            ArchiveError::new(
                ArchiveErrorKind::IntegerOverflow,
                offset,
                path,
                format!("allocation for {count} elements of {element_size} bytes overflows"),
            )
        })?;
        if allocation > self.limits.max_allocation_bytes {
            return Err(ArchiveError::new(
                ArchiveErrorKind::AllocationLimit,
                offset,
                path,
                format!(
                    "minimum allocation {allocation} exceeds byte limit {}",
                    self.limits.max_allocation_bytes
                ),
            ));
        }
        Ok(())
    }

    fn validate_remaining(
        &self,
        count: usize,
        minimum_element_size: usize,
        offset: u64,
        path: &(impl fmt::Display + ?Sized),
    ) -> Result<(), ArchiveError> {
        let minimum_bytes = count.checked_mul(minimum_element_size).ok_or_else(|| {
            ArchiveError::new(
                ArchiveErrorKind::IntegerOverflow,
                offset,
                path,
                format!(
                    "serialized size for {count} elements of {minimum_element_size} bytes overflows"
                ),
            )
        })?;
        let minimum_bytes = u64::try_from(minimum_bytes).map_err(|_| {
            ArchiveError::new(
                ArchiveErrorKind::IntegerOverflow,
                offset,
                path,
                "minimum serialized size does not fit in u64",
            )
        })?;
        if minimum_bytes > self.remaining() {
            return Err(ArchiveError::new(
                ArchiveErrorKind::OutOfBounds,
                offset,
                path,
                format!(
                    "minimum serialized size {minimum_bytes} exceeds remaining bytes {}",
                    self.remaining()
                ),
            ));
        }
        Ok(())
    }

    fn format_soft_object_path(asset_path: &str, sub_path: &str) -> String {
        if sub_path.is_empty() {
            asset_path.to_owned()
        } else {
            format!("{asset_path}:{sub_path}")
        }
    }

    /// Reads an ANSI string's code units and returns its content without the terminator (or,
    /// for unterminated framing, without trailing nulls).
    fn read_ansi_content(
        &mut self,
        code_units: u32,
        length_offset: u64,
        path: &(impl fmt::Display + ?Sized),
        require_terminator: bool,
    ) -> Result<&'a [u8], ArchiveError> {
        let code_units = self.validate_string_length(code_units, 1, length_offset, path)?;
        let bytes = self.read_bytes(code_units, &format_args!("{path}.Data"))?;

        if !require_terminator {
            let end = bytes
                .iter()
                .rposition(|&byte| byte != 0)
                .map_or(0, |i| i + 1);
            return Ok(&bytes[..end]);
        }

        let Some((&terminator, content)) = bytes.split_last() else {
            return Err(ArchiveError::new(
                ArchiveErrorKind::MissingNullTerminator,
                self.tell(),
                path,
                "non-empty ANSI FString has no payload",
            ));
        };
        if terminator != 0 {
            return Err(ArchiveError::new(
                ArchiveErrorKind::MissingNullTerminator,
                self.tell() - 1,
                path,
                "ANSI FString does not end in a null byte",
            ));
        }
        Ok(content)
    }

    fn read_wide_string(
        &mut self,
        code_units: u32,
        length_offset: u64,
        path: &(impl fmt::Display + ?Sized),
        require_terminator: bool,
    ) -> Result<String, ArchiveError> {
        let content =
            self.read_wide_content(code_units, length_offset, path, require_terminator)?;
        // Decode straight from the little-endian bytes; the error path re-runs the standard
        // decoder so its message is unchanged.
        let mut decoded = String::with_capacity(content.len() / 2);
        for unit in char::decode_utf16(wide_units(content)) {
            match unit {
                Ok(character) => decoded.push(character),
                Err(_) => return Err(invalid_utf16(content, length_offset, path)),
            }
        }
        Ok(decoded)
    }

    /// Reads a wide string's little-endian code units and returns the content bytes without the
    /// terminator (or, for unterminated framing, without trailing null units).
    fn read_wide_content(
        &mut self,
        code_units: u32,
        length_offset: u64,
        path: &(impl fmt::Display + ?Sized),
        require_terminator: bool,
    ) -> Result<&'a [u8], ArchiveError> {
        let capacity = self.validate_string_length(code_units, 2, length_offset, path)?;
        let bytes = self.read_bytes(capacity * 2, &format_args!("{path}.Data"))?;
        let (units, _) = bytes.as_chunks::<2>();

        if !require_terminator {
            let end = units
                .iter()
                .rposition(|&unit| unit != [0, 0])
                .map_or(0, |i| i + 1);
            return Ok(&bytes[..end * 2]);
        }

        let Some((&terminator, _)) = units.split_last() else {
            return Err(ArchiveError::new(
                ArchiveErrorKind::MissingNullTerminator,
                self.tell(),
                path,
                "non-empty wide FString has no payload",
            ));
        };
        if terminator != [0, 0] {
            return Err(ArchiveError::new(
                ArchiveErrorKind::MissingNullTerminator,
                self.tell() - 2,
                path,
                "wide FString does not end in a null code unit",
            ));
        }
        Ok(&bytes[..bytes.len() - 2])
    }

    fn validate_string_length(
        &self,
        code_units: u32,
        bytes_per_unit: usize,
        offset: u64,
        path: &(impl fmt::Display + ?Sized),
    ) -> Result<usize, ArchiveError> {
        let code_units = usize::try_from(code_units).map_err(|_| {
            ArchiveError::new(
                ArchiveErrorKind::IntegerOverflow,
                offset,
                format_args!("{path}.Length"),
                "string length does not fit in usize",
            )
        })?;
        if code_units == 0 || code_units > self.limits.max_string_code_units {
            return Err(ArchiveError::new(
                ArchiveErrorKind::InvalidCount,
                offset,
                format_args!("{path}.Length"),
                format!(
                    "string code-unit count {code_units} is outside 1..={}",
                    self.limits.max_string_code_units
                ),
            ));
        }
        self.validate_allocation(
            code_units,
            bytes_per_unit,
            offset,
            &format_args!("{path}.Length"),
        )?;
        self.validate_remaining(
            code_units,
            bytes_per_unit,
            offset,
            &format_args!("{path}.Length"),
        )?;
        Ok(code_units)
    }

    #[inline(always)]
    fn read_array<const N: usize>(
        &mut self,
        path: &(impl fmt::Display + ?Sized),
    ) -> Result<[u8; N], ArchiveError> {
        self.read_bytes(N, path)?
            .try_into()
            .map_err(|_| unreachable!("read_bytes returned the requested length"))
    }
}

/// An `FString` length prefix: empty, ANSI code-unit count, or wide code-unit count.
enum StringFrame {
    Empty,
    Ansi(u32),
    Wide(u32),
}

fn wide_units(bytes: &[u8]) -> impl Iterator<Item = u16> + '_ {
    bytes
        .as_chunks::<2>()
        .0
        .iter()
        .map(|&unit| u16::from_le_bytes(unit))
}

/// The error `String::from_utf16` reports for invalid wide content, built only on failure.
#[cold]
fn invalid_utf16(
    content: &[u8],
    length_offset: u64,
    path: &(impl fmt::Display + ?Sized),
) -> ArchiveError {
    let units = wide_units(content).collect::<Vec<_>>();
    // `char::decode_utf16` and `String::from_utf16` agree on validity, so this always errs.
    let detail = String::from_utf16(&units).err().map_or_else(
        || "wide FString is invalid UTF-16".to_owned(),
        |error| format!("wide FString is invalid UTF-16: {error}"),
    );
    ArchiveError::new(ArchiveErrorKind::InvalidString, length_offset, path, detail)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_little_endian_primitives() {
        let mut bytes = Vec::new();
        bytes.extend_from_slice(&(-7_i8).to_le_bytes());
        bytes.extend_from_slice(&(-0x1234_i16).to_le_bytes());
        bytes.extend_from_slice(&0x1234_u16.to_le_bytes());
        bytes.extend_from_slice(&(-123_i32).to_le_bytes());
        bytes.extend_from_slice(&0x0123_4567_89ab_cdef_u64.to_le_bytes());
        bytes.extend_from_slice(&(-0x0123_4567_89ab_cdef_i64).to_le_bytes());
        bytes.extend_from_slice(&1.5_f32.to_le_bytes());
        bytes.extend_from_slice(&(-2.25_f64).to_le_bytes());

        let mut reader = Reader::new(&bytes);
        assert_eq!(reader.read_i8("I8").unwrap(), -7);
        assert_eq!(reader.read_i16("I16").unwrap(), -0x1234);
        assert_eq!(reader.read_u16("U16").unwrap(), 0x1234);
        assert_eq!(reader.read_i32("I32").unwrap(), -123);
        assert_eq!(reader.read_u64("U64").unwrap(), 0x0123_4567_89ab_cdef);
        assert_eq!(reader.read_i64("I64").unwrap(), -0x0123_4567_89ab_cdef);
        assert_eq!(reader.read_f32("F32").unwrap(), 1.5);
        assert_eq!(reader.read_f64("F64").unwrap(), -2.25);
        assert_eq!(reader.remaining(), 0);
    }

    #[test]
    fn truncated_read_reports_offset_and_field() {
        let mut reader = Reader::new(&[1, 2, 3]);
        let error = reader.read_u32("Summary.Tag").unwrap_err();

        assert_eq!(error.kind(), ArchiveErrorKind::OutOfBounds);
        assert_eq!(error.offset(), 0);
        assert_eq!(error.path(), "Summary.Tag");
        assert_eq!(reader.tell(), 0);
    }

    #[test]
    fn child_cannot_read_outside_its_span() {
        let source = [0, 1, 2, 3, 4, 5];
        let root = Reader::new(&source);
        let mut child = root.bounded(Span::new(2, 2).unwrap(), "Export[0]").unwrap();

        assert_eq!(child.read_u16("Export[0].Value").unwrap(), 0x0302);
        let error = child.read_u8("Export[0].Overflow").unwrap_err();
        assert_eq!(error.kind(), ArchiveErrorKind::OutOfBounds);
        assert_eq!(error.offset(), 4);
    }

    #[test]
    fn take_bounded_advances_parent_without_sharing_cursor() {
        let source = [1, 2, 3, 4];
        let mut root = Reader::new(&source);
        let mut child = root.take_bounded(2, "Payload").unwrap();

        assert_eq!(root.tell(), 2);
        assert_eq!(child.read_u16("Payload.Value").unwrap(), 0x0201);
        assert_eq!(root.read_u16("Tail").unwrap(), 0x0403);
    }

    #[test]
    fn checked_seek_and_skip_preserve_cursor_on_failure() {
        let mut reader = Reader::new(&[0; 4]);
        reader.skip(3, "Padding").unwrap();
        let error = reader.skip(2, "Overflow").unwrap_err();

        assert_eq!(error.kind(), ArchiveErrorKind::InvalidSeek);
        assert_eq!(reader.tell(), 3);
    }

    #[test]
    fn rejects_cursor_and_child_span_boundary_violations() {
        let source = [0; 8];
        let root = Reader::new(&source);
        let mut child = root.bounded(Span::new(2, 4).unwrap(), "Child").unwrap();

        let below = child.seek(1, "Below").unwrap_err();
        assert_eq!(below.kind(), ArchiveErrorKind::InvalidSeek);
        assert_eq!(child.tell(), 2);

        let overflow = child.skip(u64::MAX, "Overflow").unwrap_err();
        assert_eq!(overflow.kind(), ArchiveErrorKind::IntegerOverflow);
        assert_eq!(child.tell(), 2);

        let outside = child
            .bounded(Span::new(1, 2).unwrap(), "Outside")
            .unwrap_err();
        assert_eq!(outside.kind(), ArchiveErrorKind::OutOfBounds);
    }

    #[test]
    fn reads_guid_hash_and_name_reference() {
        let mut bytes = Vec::new();
        for value in [1_u32, 2, 3, 4] {
            bytes.extend_from_slice(&value.to_le_bytes());
        }
        bytes.extend(0_u8..20);
        bytes.extend_from_slice(&7_i32.to_le_bytes());
        bytes.extend_from_slice(&2_i32.to_le_bytes());

        let mut reader = Reader::new(&bytes);
        assert_eq!(
            reader.read_guid("Guid").unwrap(),
            Guid {
                a: 1,
                b: 2,
                c: 3,
                d: 4
            }
        );
        assert_eq!(
            reader.read_io_hash("Hash").unwrap().as_bytes(),
            &std::array::from_fn::<_, 20, _>(|index| u8::try_from(index).unwrap())
        );
        let name = reader.read_name_ref("Name").unwrap();
        assert_eq!(name.index().get(), 7);
        assert_eq!(name.number(), 2);
    }

    #[test]
    fn rejects_negative_name_components() {
        let mut bytes = Vec::new();
        bytes.extend_from_slice(&(-1_i32).to_le_bytes());
        bytes.extend_from_slice(&0_i32.to_le_bytes());

        let error = Reader::new(&bytes).read_name_ref("Name").unwrap_err();
        assert_eq!(error.kind(), ArchiveErrorKind::InvalidNameReference);
        assert_eq!(error.path(), "Name.NameIndex");

        let mut bytes = Vec::new();
        bytes.extend_from_slice(&0_i32.to_le_bytes());
        bytes.extend_from_slice(&(-1_i32).to_le_bytes());
        let error = Reader::new(&bytes).read_name_ref("Name").unwrap_err();
        assert_eq!(error.kind(), ArchiveErrorKind::InvalidNameReference);
        assert_eq!(error.path(), "Name.Number");
    }

    #[test]
    fn reads_empty_ansi_and_wide_fstrings() {
        let mut bytes = Vec::new();
        bytes.extend_from_slice(&0_i32.to_le_bytes());
        bytes.extend_from_slice(&6_i32.to_le_bytes());
        bytes.extend_from_slice(b"Hello\0");
        bytes.extend_from_slice(&(-2_i32).to_le_bytes());
        for unit in "猫\0".encode_utf16() {
            bytes.extend_from_slice(&unit.to_le_bytes());
        }

        let mut reader = Reader::new(&bytes);
        assert_eq!(reader.read_fstring("Empty").unwrap(), "");
        assert_eq!(reader.read_fstring("Ansi").unwrap(), "Hello");
        assert_eq!(reader.read_fstring("Wide").unwrap(), "猫");
    }

    #[test]
    fn rejects_missing_string_terminator() {
        let mut bytes = Vec::new();
        bytes.extend_from_slice(&4_i32.to_le_bytes());
        bytes.extend_from_slice(b"nope");

        let error = Reader::new(&bytes).read_fstring("Text").unwrap_err();
        assert_eq!(error.kind(), ArchiveErrorKind::MissingNullTerminator);
        assert_eq!(error.offset(), 7);
    }

    #[test]
    fn rejects_minimum_signed_string_lengths() {
        let bytes = i32::MIN.to_le_bytes();

        let fstring_error = Reader::new(&bytes).read_fstring("Text").unwrap_err();
        assert_eq!(fstring_error.kind(), ArchiveErrorKind::InvalidCount);
        assert_eq!(fstring_error.path(), "Text.Length");

        let subpath_error = Reader::new(&bytes)
            .read_soft_object_subpath("SubPath")
            .unwrap_err();
        assert_eq!(subpath_error.kind(), ArchiveErrorKind::InvalidCount);
        assert_eq!(subpath_error.path(), "SubPath.Length");
    }

    #[test]
    fn rejects_span_end_overflow() {
        let error = Span::new(u64::MAX, 1).unwrap_err();
        assert_eq!(error.kind(), ArchiveErrorKind::IntegerOverflow);
        assert_eq!(error.path(), "span");
    }

    #[test]
    fn ansi_strings_preserve_every_byte_including_utf8_looking_sequences() {
        for content in [
            (0_u8..=127).collect::<Vec<_>>(),
            (0_u8..=255).collect::<Vec<_>>(),
            vec![0xC3, 0xA9],
        ] {
            let mut bytes = Vec::new();
            bytes.extend_from_slice(&i32::try_from(content.len() + 1).unwrap().to_le_bytes());
            bytes.extend_from_slice(&content);
            bytes.push(0);
            let expected: String = content.iter().map(|&byte| char::from(byte)).collect();
            let mut reader = Reader::new(&bytes);
            assert_eq!(reader.read_fstring("Text").unwrap(), expected);
            assert_eq!(reader.remaining(), 0);
        }
    }

    #[test]
    fn rejects_invalid_utf16() {
        let mut bytes = Vec::new();
        bytes.extend_from_slice(&(-2_i32).to_le_bytes());
        bytes.extend_from_slice(&0xD800_u16.to_le_bytes());
        bytes.extend_from_slice(&0_u16.to_le_bytes());

        let error = Reader::new(&bytes).read_fstring("Text").unwrap_err();
        assert_eq!(error.kind(), ArchiveErrorKind::InvalidString);
        assert_eq!(
            error.detail(),
            "wide FString is invalid UTF-16: invalid utf-16: lone surrogate found"
        );
    }

    #[test]
    fn skip_fstring_validates_exactly_like_read_fstring() {
        fn framed(length: i32, payload: &[u8]) -> Vec<u8> {
            let mut bytes = length.to_le_bytes().to_vec();
            bytes.extend_from_slice(payload);
            bytes.extend_from_slice(b"trailing");
            bytes
        }
        fn wide(units: &[u16]) -> Vec<u8> {
            units.iter().flat_map(|unit| unit.to_le_bytes()).collect()
        }
        let cases = [
            framed(0, b""),
            framed(6, b"Hello\0"),
            framed(4, &[0xE9, 0x80, 0xFF, 0]),
            framed(3, b"abc"),
            framed(1, b""),
            framed(-6, &wide(&[0x48, 0xE9, 0xD834, 0xDD1E, 0x4E2D, 0])),
            framed(-3, &wide(&[0xD800, 0x41, 0])),
            framed(-2, &wide(&[0xDC00, 0])),
            framed(-2, &wide(&[0x41, 0x42])),
            framed(-1, &[0]),
            framed(i32::MIN, b""),
            framed(1_000_000, b"x\0"),
            vec![1, 0],
        ];
        for bytes in cases {
            let mut read = Reader::new(&bytes);
            let mut skipped = Reader::new(&bytes);
            let expected = read.read_fstring("Text").map(drop);
            assert_eq!(skipped.skip_fstring("Text"), expected, "{bytes:?}");
            assert_eq!(skipped.tell(), read.tell(), "{bytes:?}");
        }
    }

    #[test]
    fn reads_soft_object_subpath_without_trailing_null() {
        // Real `FSoftObjectPath` summary entries store the subpath as an
        // `FUtf8String`/workaround string whose `i32` count covers exactly the
        // content bytes, with no null terminator (e.g. Blueprint
        // `:UserConstructionScript`). A strict FString reader rejects these and
        // killed the whole package parse; the tolerant reader must accept them.
        let subpath = b"UserConstructionScript";
        let mut bytes = Vec::new();
        bytes.extend_from_slice(&(subpath.len() as i32).to_le_bytes());
        bytes.extend_from_slice(subpath);
        // A second, empty entry confirms the cursor stopped exactly after 22 bytes.
        bytes.extend_from_slice(&0_i32.to_le_bytes());

        let mut reader = Reader::new(&bytes);
        assert_eq!(
            reader.read_soft_object_subpath("Sub").unwrap(),
            "UserConstructionScript"
        );
        assert_eq!(reader.read_soft_object_subpath("Empty").unwrap(), "");
        assert_eq!(reader.remaining(), 0);

        // The strict reader must still reject the same unterminated bytes, so we
        // did not weaken normal FString parsing.
        let strict = Reader::new(&bytes).read_fstring("Sub").unwrap_err();
        assert_eq!(strict.kind(), ArchiveErrorKind::MissingNullTerminator);
    }

    #[test]
    fn reads_soft_object_subpath_tolerating_trailing_nulls() {
        // Newer saves include the null in the count; trimming trailing nulls
        // yields the same string from either framing. Also exercises the wide form.
        let mut bytes = Vec::new();
        bytes.extend_from_slice(&11_i32.to_le_bytes());
        bytes.extend_from_slice(b"EventGraph\0");
        bytes.extend_from_slice(&(-2_i32).to_le_bytes());
        for unit in "猫\0".encode_utf16() {
            bytes.extend_from_slice(&unit.to_le_bytes());
        }

        let mut reader = Reader::new(&bytes);
        assert_eq!(
            reader.read_soft_object_subpath("Ansi").unwrap(),
            "EventGraph"
        );
        assert_eq!(reader.read_soft_object_subpath("Wide").unwrap(), "猫");
        assert_eq!(reader.remaining(), 0);
    }

    #[test]
    fn reads_generic_tarray() {
        let mut bytes = Vec::new();
        bytes.extend_from_slice(&3_i32.to_le_bytes());
        for value in [10_u16, 20, 30] {
            bytes.extend_from_slice(&value.to_le_bytes());
        }

        let values = Reader::new(&bytes)
            .read_tarray("Values", size_of::<u16>(), |reader, index| {
                reader.read_u16(&format!("Values[{index}]"))
            })
            .unwrap();
        assert_eq!(values, [10, 20, 30]);
    }

    #[test]
    fn rejects_negative_and_excessive_array_counts_before_allocation() {
        let limits = ArchiveLimits {
            max_array_elements: 2,
            ..ArchiveLimits::default()
        };

        let negative = (-1_i32).to_le_bytes();
        let error = Reader::with_limits(&negative, limits)
            .read_tarray::<u8>("Values", 1, |reader, _| reader.read_u8("Value"))
            .unwrap_err();
        assert_eq!(error.kind(), ArchiveErrorKind::InvalidCount);

        let excessive = 3_i32.to_le_bytes();
        let error = Reader::with_limits(&excessive, limits)
            .read_tarray::<u8>("Values", 1, |reader, _| reader.read_u8("Value"))
            .unwrap_err();
        assert_eq!(error.kind(), ArchiveErrorKind::InvalidCount);
    }

    #[test]
    fn rejects_array_minimum_allocation_over_limit() {
        let limits = ArchiveLimits {
            max_array_elements: 10,
            max_allocation_bytes: 7,
            ..ArchiveLimits::default()
        };
        let bytes = 2_i32.to_le_bytes();

        let error = Reader::with_limits(&bytes, limits)
            .read_tarray::<u32>("Values", 4, |reader, _| reader.read_u32("Value"))
            .unwrap_err();
        assert_eq!(error.kind(), ArchiveErrorKind::AllocationLimit);
    }
}

#[cfg(test)]
mod latin1_codec_tests {
    use super::*;

    fn check(content: &[u8]) {
        let mut wire = i32::try_from(content.len() + 1)
            .unwrap()
            .to_le_bytes()
            .to_vec();
        wire.extend(content);
        wire.push(0);
        wire.push(0xaa);
        let mut reader = Reader::new(&wire);
        let expected: String = content.iter().map(|&byte| char::from(byte)).collect();
        assert_eq!(reader.read_fstring("String").unwrap(), expected);
        assert_eq!(reader.tell(), u64::try_from(wire.len() - 1).unwrap());
    }

    #[test]
    fn ansi_codec_preserves_every_byte_pair_including_valid_utf8_and_embedded_nulls() {
        for a in 0u8..=255 {
            for b in 0u8..=255 {
                check(&[a, b]);
            }
        }
        for length in [
            0, 1, 2, 7, 8, 15, 16, 17, 31, 32, 33, 63, 64, 65, 255, 256, 257, 1024,
        ] {
            for pattern in 0..5 {
                let bytes: Vec<_> = (0..length)
                    .map(|index| match pattern {
                        0 => b'a',
                        1 => 255,
                        2 => {
                            if index % 2 == 0 {
                                0xc3
                            } else {
                                0xa9
                            }
                        }
                        3 => {
                            if index % 2 == 0 {
                                0
                            } else {
                                128
                            }
                        }
                        _ => u8::try_from((index * 73 + 19) % 256).unwrap(),
                    })
                    .collect();
                check(&bytes);
            }
        }
    }
}
