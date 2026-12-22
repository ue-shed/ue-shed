//! Compact transfer files: a snapshot packed for copying between machines, unpacked back into the
//! block format before it is installed.
//!
//! A snapshot compresses each section as independent 64 KiB blocks so a query decodes only what it
//! touches; that costs ratio. A transfer file holds the same snapshot as one zstd frame with a
//! long-distance window: an 8-byte magic, then the frame, whose content is the snapshot's header as
//! stored followed by every section's decoded bytes in order. Nothing follows the frame.
//!
//! Unpacking recompresses each section exactly as a writer does (64 KiB blocks at level 3, a block
//! that does not shrink stored raw), so with the same zstd build the result is byte for byte the
//! snapshot that was packed. Each section's decoded checksum must match the header, the frame
//! carries zstd's own content checksum, and the unpacked file is then checked as any written
//! snapshot is. A build whose zstd stores some block differently still unpacks the same decoded
//! sections; only the header's stored lengths and checksums are rewritten to what it stored.
//!
//! Both directions stream: a section is packed and unpacked 16 MiB at a time, and the decoder's
//! window is bounded at 128 MiB, so a file that asks for more is refused rather than decoded.

use super::*;
use std::io::{BufRead, BufReader, BufWriter};

/// Starts every compact transfer file.
pub(super) const TRANSFER_MAGIC: &[u8; 8] = b"UESHZ001";
/// zstd level a compact export uses unless asked for another.
pub(crate) const DEFAULT_TRANSFER_LEVEL: i32 = 9;
/// The window a transfer frame may use: 128 MiB.
const TRANSFER_WINDOW_LOG: u32 = 27;
/// Decoded bytes packed or unpacked at a time.
const TRANSFER_BATCH_BYTES: usize = COMPRESSION_BATCH_BYTES;

/// Whether `path` starts with the transfer magic.
pub(super) fn is_transfer_file(path: &Path) -> Result<bool, CatalogError> {
    let mut file = File::open(path).map_err(io_unavailable("open the snapshot file"))?;
    let mut magic = [0; 8];
    let mut read = 0;
    while read < magic.len() {
        match file.read(&mut magic[read..]) {
            Ok(0) => return Ok(false),
            Ok(count) => read += count,
            Err(error) if error.kind() == std::io::ErrorKind::Interrupted => {}
            Err(error) => return Err(io_unavailable("read the snapshot file")(error)),
        }
    }
    Ok(&magic == TRANSFER_MAGIC)
}

/// Packs the verified block-format snapshot at `source` into `output` at zstd `level`, a section
/// a batch of blocks at a time. Returns the bytes written.
pub(super) fn pack(source: &Path, output: &mut File, level: i32) -> Result<u64, CatalogError> {
    let (mut file, header, _) = open_snapshot_file(source, SnapshotCheck::Stored)?;
    output
        .write_all(TRANSFER_MAGIC)
        .map_err(io_unavailable("write the transfer file"))?;
    let writer = BufWriter::new(&mut *output);
    let mut encoder = zstd::stream::write::Encoder::new(writer, level)
        .map_err(|error| corrupt(format!("could not start a transfer file: {error}")))?;
    let configure = |encoder: &mut zstd::stream::write::Encoder<'_, _>| {
        encoder.include_checksum(true)?;
        encoder.long_distance_matching(true)?;
        encoder.window_log(TRANSFER_WINDOW_LOG)
    };
    configure(&mut encoder)
        .map_err(|error| corrupt(format!("could not configure a transfer file: {error}")))?;
    encoder
        .write_all(&header.encode())
        .map_err(io_unavailable("write the transfer file"))?;
    let starts = header.starts()?;
    for (section, start) in header.sections.iter().zip(starts) {
        let ranges = block_ranges(&mut file, start, section.stored, section.length)?;
        let mut hash = crc32fast::Hasher::new();
        let mut block = 0;
        while block < ranges.len() {
            let last = (block + TRANSFER_BATCH_BYTES / BLOCK_BYTES as usize).min(ranges.len());
            let (first_start, _) = ranges[block];
            let (last_start, last_stored) = ranges[last - 1];
            let stored = read_range(
                &mut file,
                first_start,
                last_start + last_stored - first_start,
            )?;
            let decoded_len = (block..last)
                .map(|index| block_length(section.length, index))
                .sum();
            let (decoded, part) =
                decode_blocks_hashed(&stored, first_start, &ranges[block..last], decoded_len)?;
            hash.combine(&part);
            encoder
                .write_all(&decoded)
                .map_err(io_unavailable("write the transfer file"))?;
            block = last;
        }
        if u64::from(hash.finalize()) != section.hash {
            return Err(corrupt("binary section checksum mismatch"));
        }
    }
    let mut writer = encoder
        .finish()
        .map_err(io_unavailable("finish the transfer file"))?;
    writer
        .flush()
        .map_err(io_unavailable("write the transfer file"))?;
    drop(writer);
    output
        .sync_all()
        .map_err(io_unavailable("sync the transfer file"))?;
    output
        .stream_position()
        .map_err(io_unavailable("measure the transfer file"))
}

/// Unpacks the transfer file at `source` into `output` (empty, at its start) in the block format
/// and returns the header written: the packed one, with stored lengths and checksums as this build
/// stored them. Fails on a damaged or truncated file, bytes after the frame, a frame that needs a
/// window over 128 MiB, or a section whose decoded checksum does not match.
pub(super) fn unpack(source: &Path, output: &mut File) -> Result<SnapshotHeader, CatalogError> {
    let file = File::open(source).map_err(io_unavailable("open the transfer file"))?;
    let mut reader = BufReader::new(file);
    let mut magic = [0; 8];
    read_transfer(&mut reader, &mut magic)?;
    if &magic != TRANSFER_MAGIC {
        return Err(corrupt("not a compact Project Index transfer file"));
    }
    let mut decoder = zstd::stream::read::Decoder::with_buffer(reader)
        .map_err(|error| corrupt(format!("transfer file does not decode: {error}")))?
        .single_frame();
    decoder
        .window_log_max(TRANSFER_WINDOW_LOG)
        .map_err(|error| corrupt(format!("transfer file does not decode: {error}")))?;
    let mut head = vec![0; HEADER_BYTES as usize];
    read_transfer(&mut decoder, &mut head)?;
    let packed = SnapshotHeader::decode(&head)?;
    let mut written = packed.clone();
    output
        .write_all(&head)
        .map_err(io_unavailable("write the unpacked snapshot"))?;
    for (section, packed) in written.sections.iter_mut().zip(&packed.sections) {
        let header = write_section_from(output, packed.length, |raw| {
            read_transfer(&mut decoder, raw)
        })?;
        if header.hash != packed.hash {
            return Err(corrupt("binary section checksum mismatch"));
        }
        *section = header;
    }
    let mut extra = [0; 1];
    if decoder
        .read(&mut extra)
        .map_err(|error| corrupt(format!("transfer file does not decode: {error}")))?
        != 0
    {
        return Err(corrupt("transfer file holds more than its snapshot"));
    }
    let mut reader = decoder.finish();
    if !reader
        .fill_buf()
        .map_err(io_unavailable("read the transfer file"))?
        .is_empty()
    {
        return Err(corrupt("bytes follow the transfer file's frame"));
    }
    if written != packed {
        output
            .seek(SeekFrom::Start(0))
            .map_err(io_unavailable("seek the unpacked snapshot"))?;
        output
            .write_all(&written.encode())
            .map_err(io_unavailable("write the unpacked snapshot"))?;
    }
    output
        .sync_all()
        .map_err(io_unavailable("sync the unpacked snapshot"))?;
    Ok(written)
}

/// Fills `buffer` from a transfer stream; running out first means the file is truncated.
fn read_transfer(reader: &mut impl Read, buffer: &mut [u8]) -> Result<(), CatalogError> {
    reader.read_exact(buffer).map_err(|error| {
        if error.kind() == std::io::ErrorKind::UnexpectedEof {
            corrupt("truncated transfer file")
        } else {
            corrupt(format!("transfer file does not decode: {error}"))
        }
    })
}

/// Writes one section of `length` decoded bytes at the file's position as a writer stores it, a
/// batch of whole blocks at a time that `fill` reads into the buffer it is given: its block index,
/// written last over a placeholder, then its blocks. Leaves the file after the section and returns
/// its header.
fn write_section_from(
    file: &mut File,
    length: u64,
    mut fill: impl FnMut(&mut [u8]) -> Result<(), CatalogError>,
) -> Result<SectionHeader, CatalogError> {
    if length > MAX_SECTION_BYTES {
        return Err(corrupt("Catalog section exceeds 512 MiB"));
    }
    let count = length.div_ceil(BLOCK_BYTES);
    let index_len = 4 + count * 8;
    let start = file
        .stream_position()
        .map_err(io_unavailable("seek binary snapshot"))?;
    file.write_all(&vec![0; index_len as usize])
        .map_err(io_unavailable("write binary section"))?;
    let (mut hash, mut blocks_hash) = (crc32fast::Hasher::new(), crc32fast::Hasher::new());
    let mut ends = Vec::with_capacity(count as usize);
    let mut stored = 0_u64;
    let mut remaining = length;
    let mut raw = Vec::new();
    while remaining > 0 {
        // Batches hold whole blocks, so blocks fall where a writer puts them.
        let batch = remaining.min(TRANSFER_BATCH_BYTES as u64) as usize;
        raw.resize(batch, 0);
        fill(&mut raw)?;
        remaining -= batch as u64;
        hash.update(&raw);
        for frame in compress_blocks(&raw, COMPRESSION_LEVEL)? {
            file.write_all(&frame)
                .map_err(io_unavailable("write binary section"))?;
            blocks_hash.update(&frame);
            stored += frame.len() as u64;
            ends.push(stored);
        }
    }
    let mut index = Vec::with_capacity(index_len as usize);
    put32(&mut index, ends.len())?;
    for end in &ends {
        put64(&mut index, *end);
    }
    file.seek(SeekFrom::Start(start))
        .map_err(io_unavailable("seek binary snapshot"))?;
    file.write_all(&index)
        .map_err(io_unavailable("write binary section"))?;
    file.seek(SeekFrom::Start(start + index_len + stored))
        .map_err(io_unavailable("seek binary snapshot"))?;
    let mut stored_hash = crc32fast::Hasher::new();
    stored_hash.update(&index);
    stored_hash.combine(&blocks_hash);
    if index_len + stored > MAX_SECTION_BYTES {
        return Err(corrupt("Catalog section exceeds 512 MiB"));
    }
    Ok(SectionHeader {
        stored: index_len + stored,
        length,
        hash: u64::from(hash.finalize()),
        stored_hash: u64::from(stored_hash.finalize()),
    })
}
