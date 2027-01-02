//! Packfile reading (ADR-0013, risk A3 in the risk analysis).
//!
//! # Why this exists
//!
//! Phase 0's reader only handled loose objects. Real repositories get `git gc`'d,
//! and after that every object lives in a `.pack` file, frequently as a delta
//! against another object. The measured consequence is total failure:
//!
//! ```text
//! loose object (.../objects/7d/b0bb...): The system cannot find the path specified
//! ```
//!
//! That is not an edge case. It is "the feature stops working after a week".
//!
//! # Scope
//!
//! Implemented: pack index v2 parsing, pack header/object header parsing, zlib
//! inflate of the object body, and delta application (`OFS_DELTA` and `REF_DELTA`),
//! including delta chains.
//!
//! NOT implemented, and reported as errors rather than guessed:
//! - pack index v1 (pre-2007; only if a repository is very old);
//! - thin packs (a pack that references objects outside itself);
//! - SHA-256 repositories.
//!
//! # The one rule
//!
//! Every failure is a typed error. A reader that returns "no commit" when it cannot
//! decode one would silently lose events, which the spec forbids outright.

use std::fs;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};

use crate::gitread::inflate::{zlib_inflate, MAX_OBJECT_BYTES};

/// Why a packfile could not be used.
#[derive(Debug)]
pub enum PackError {
    /// The `.idx` file could not be read.
    Io {
        /// The file involved.
        path: PathBuf,
        /// The underlying error.
        source: std::io::Error,
    },
    /// The index is not in the v2 format this reader supports.
    UnsupportedIndexVersion(u32),
    /// The pack header is malformed.
    BadHeader(String),
    /// The object was not present in this pack.
    ObjectNotFound(String),
    /// The object type is not one this reader understands.
    UnsupportedObjectType(u8),
    /// A delta could not be applied.
    BadDelta(String),
    /// Decompression failed.
    Inflate(String),
    /// A delta chain exceeded the safety limit.
    DeltaChainTooDeep(usize),
}

impl std::fmt::Display for PackError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            PackError::Io { path, source } => write!(f, "io error at {}: {source}", path.display()),
            PackError::UnsupportedIndexVersion(v) => {
                write!(f, "pack index version {v} is not supported (need v2)")
            }
            PackError::BadHeader(m) => write!(f, "bad pack header: {m}"),
            PackError::ObjectNotFound(o) => write!(f, "object {o} is not in this pack"),
            PackError::UnsupportedObjectType(t) => write!(f, "unsupported object type code {t}"),
            PackError::BadDelta(m) => write!(f, "bad delta: {m}"),
            PackError::Inflate(m) => write!(f, "inflate failed: {m}"),
            PackError::DeltaChainTooDeep(n) => {
                write!(f, "delta chain deeper than the {n}-level safety limit")
            }
        }
    }
}

impl std::error::Error for PackError {}

/// Maximum delta chain depth we will follow.
///
/// Git's own default packing depth is 50, so 128 is comfortably above anything a
/// real repository produces while still bounding the work an adversarial pack can
/// cause.
const MAX_DELTA_DEPTH: usize = 128;

/// The kind of object stored in a pack.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ObjectKind {
    /// A commit object.
    Commit,
    /// A tree object.
    Tree,
    /// A blob.
    Blob,
    /// An annotated tag.
    Tag,
}

impl ObjectKind {
    fn from_code(code: u8) -> Option<Self> {
        match code {
            1 => Some(ObjectKind::Commit),
            2 => Some(ObjectKind::Tree),
            3 => Some(ObjectKind::Blob),
            4 => Some(ObjectKind::Tag),
            _ => None,
        }
    }
}

/// A decoded object.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PackedObject {
    /// Its kind.
    pub kind: ObjectKind,
    /// Its decompressed content, with any delta already applied.
    pub data: Vec<u8>,
}

/// One pack together with its index.
#[derive(Debug)]
pub struct PackFile {
    pack_path: PathBuf,
    idx_path: PathBuf,
    index: fs::File,
}

impl PackFile {
    /// Open a pack by its `.pack` path. Nothing is read until an object is wanted.
    pub fn open(pack_path: &Path) -> Result<Self, PackError> {
        let idx_path = pack_path.with_extension("idx");
        let index = fs::File::open(&idx_path).map_err(|e| PackError::Io {
            path: idx_path.clone(),
            source: e,
        })?;
        Ok(PackFile {
            pack_path: pack_path.to_path_buf(),
            idx_path,
            index,
        })
    }

    fn offset_of(&self, oid: &[u8; 20]) -> Result<Option<u64>, PackError> {
        find_in_index(&mut &self.index, oid).map_err(|e| PackError::Io {
            path: self.idx_path.clone(),
            source: e,
        })
    }

    /// Whether this pack contains an object.
    pub fn contains(&self, oid: &str) -> bool {
        parse_oid(oid).is_some_and(|bytes| matches!(self.offset_of(&bytes), Ok(Some(_))))
    }

    /// Read one object, resolving delta chains.
    pub fn read(&self, oid: &str) -> Result<PackedObject, PackError> {
        let offset = parse_oid(oid)
            .map(|key| self.offset_of(&key))
            .transpose()?
            .flatten()
            .ok_or_else(|| PackError::ObjectNotFound(oid.to_string()))?;
        self.read_at(offset, 0)
    }

    /// Read the object at a byte offset, resolving deltas up to `depth`.
    fn read_at(&self, offset: u64, depth: usize) -> Result<PackedObject, PackError> {
        if depth > MAX_DELTA_DEPTH {
            return Err(PackError::DeltaChainTooDeep(MAX_DELTA_DEPTH));
        }

        let mut file = fs::File::open(&self.pack_path).map_err(|e| PackError::Io {
            path: self.pack_path.clone(),
            source: e,
        })?;
        file.seek(SeekFrom::Start(offset))
            .map_err(|e| PackError::Io {
                path: self.pack_path.clone(),
                source: e,
            })?;

        // Object header: type (3 bits) + size (4 bits, then 7-bit continuation).
        let first = read_byte(&mut file, &self.pack_path)?;
        let type_code = (first >> 4) & 0x07;
        let mut size = u64::from(first & 0x0f);
        let mut shift = 4;
        let mut byte = first;
        while byte & 0x80 != 0 {
            byte = read_byte(&mut file, &self.pack_path)?;
            if shift > 56 {
                return Err(PackError::BadHeader("object size too long".into()));
            }
            size |= u64::from(byte & 0x7f) << shift;
            shift += 7;
        }

        match type_code {
            // OFS_DELTA: the base is given as a negative offset in this pack.
            6 => {
                let mut c = read_byte(&mut file, &self.pack_path)?;
                let mut base_offset = u64::from(c & 0x7f);
                while c & 0x80 != 0 {
                    c = read_byte(&mut file, &self.pack_path)?;
                    if base_offset > offset {
                        break;
                    }
                    base_offset = ((base_offset + 1) << 7) | u64::from(c & 0x7f);
                }
                let base_position = offset.checked_sub(base_offset).ok_or_else(|| {
                    PackError::BadDelta(format!(
                        "OFS_DELTA base offset {base_offset} is beyond the object start"
                    ))
                })?;

                let delta = self.inflate_body(&mut file, size)?;
                let base = self.read_at(base_position, depth + 1)?;
                let data = apply_delta(&base.data, &delta)?;
                Ok(PackedObject {
                    kind: base.kind,
                    data,
                })
            }

            // REF_DELTA: the base is named by object id, possibly in another pack.
            7 => {
                let mut base_oid = [0u8; 20];
                file.read_exact(&mut base_oid).map_err(|e| PackError::Io {
                    path: self.pack_path.clone(),
                    source: e,
                })?;

                let delta = self.inflate_body(&mut file, size)?;

                // The base may live in this pack (common after gc) or elsewhere.
                let base = match self.offset_of(&base_oid)? {
                    Some(base_offset) => self.read_at(base_offset, depth + 1)?,
                    None => {
                        return Err(PackError::BadDelta(format!(
                            "REF_DELTA base {} is not in this pack (thin packs are unsupported)",
                            to_hex(&base_oid)
                        )))
                    }
                };
                let data = apply_delta(&base.data, &delta)?;
                Ok(PackedObject {
                    kind: base.kind,
                    data,
                })
            }

            // Plain objects.
            code => {
                let kind =
                    ObjectKind::from_code(code).ok_or(PackError::UnsupportedObjectType(code))?;
                let data = self.inflate_body(&mut file, size)?;
                Ok(PackedObject { kind, data })
            }
        }
    }

    /// Inflate `size` bytes of zlib data starting at the file's current position.
    fn inflate_body(&self, file: &mut fs::File, size: u64) -> Result<Vec<u8>, PackError> {
        if size > MAX_OBJECT_BYTES as u64 {
            return Err(PackError::Inflate("object too large".into()));
        }
        // Deflate data that does not compress is slightly larger than the object.
        let mut buffer = Vec::new();
        file.take(size + size / 1000 + 1024)
            .read_to_end(&mut buffer)
            .map_err(|e| PackError::Io {
                path: self.pack_path.clone(),
                source: e,
            })?;
        zlib_inflate(&buffer).map_err(PackError::Inflate)
    }
}

fn read_byte(file: &mut fs::File, path: &Path) -> Result<u8, PackError> {
    let mut b = [0u8; 1];
    file.read_exact(&mut b).map_err(|e| PackError::Io {
        path: path.to_path_buf(),
        source: e,
    })?;
    Ok(b[0])
}

/// Find one object's offset in a version 2 index.
///
/// Only the few entries a binary search touches are read: this runs on every commit,
/// and the index of a large repository is tens of megabytes.
fn find_in_index<R: Read + Seek>(
    idx: &mut R,
    oid: &[u8; 20],
) -> Result<Option<u64>, std::io::Error> {
    let bad = |message: &str| std::io::Error::new(std::io::ErrorKind::InvalidData, message);
    let mut read_at = |at: u64, out: &mut [u8]| -> Result<(), std::io::Error> {
        idx.seek(SeekFrom::Start(at))?;
        idx.read_exact(out)
    };

    let mut head = [0u8; 8 + 256 * 4];
    read_at(0, &mut head)?;
    if head[0..4] != [0xff, 0x74, 0x4f, 0x63] || read_u32_be(&head, 4) != 2 {
        return Err(bad("pack index is not version 2"));
    }
    let fanout = |i: usize| u64::from(read_u32_be(&head, 8 + i * 4));
    let first = usize::from(oid[0]);
    let count = fanout(255);
    let (mut low, mut high) = (
        if first == 0 { 0 } else { fanout(first - 1) },
        fanout(first),
    );
    if low > high || high > count {
        return Err(bad("pack index fanout is not sorted"));
    }

    let ids = head.len() as u64;
    let offsets = ids + count * 24;
    while low < high {
        let middle = low + (high - low) / 2;
        let mut found = [0u8; 20];
        read_at(ids + middle * 20, &mut found)?;
        match found.cmp(oid) {
            std::cmp::Ordering::Less => low = middle + 1,
            std::cmp::Ordering::Greater => high = middle,
            std::cmp::Ordering::Equal => {
                let mut raw = [0u8; 4];
                read_at(offsets + middle * 4, &mut raw)?;
                let offset = u32::from_be_bytes(raw);
                if offset & 0x8000_0000 == 0 {
                    return Ok(Some(u64::from(offset)));
                }
                // Packs over 2 GB keep the offset in a second table.
                let mut large = [0u8; 8];
                let at = offsets + count * 4 + u64::from(offset & 0x7fff_ffff) * 8;
                read_at(at, &mut large)?;
                return Ok(Some(u64::from_be_bytes(large)));
            }
        }
    }
    Ok(None)
}

fn read_u32_be(data: &[u8], at: usize) -> u32 {
    u32::from_be_bytes([data[at], data[at + 1], data[at + 2], data[at + 3]])
}

/// Parse a 40-character hex object id.
fn parse_oid(hex: &str) -> Option<[u8; 20]> {
    if hex.len() != 40 {
        return None;
    }
    let mut out = [0u8; 20];
    for (i, chunk) in hex.as_bytes().chunks(2).enumerate() {
        let s = std::str::from_utf8(chunk).ok()?;
        out[i] = u8::from_str_radix(s, 16).ok()?;
    }
    Some(out)
}

fn to_hex(bytes: &[u8]) -> String {
    let mut s = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        s.push_str(&format!("{b:02x}"));
    }
    s
}

// ---------------------------------------------------------------- delta format

/// Apply a Git delta to a base object (format documented in `gitformat-pack`).
///
/// A delta is: source-length varint, target-length varint, then instructions.
/// Each instruction is either a copy (high bit set) or an insert (high bit clear).
pub fn apply_delta(base: &[u8], delta: &[u8]) -> Result<Vec<u8>, PackError> {
    let mut pos = 0usize;

    let source_len = read_varint(delta, &mut pos)?;
    if source_len != base.len() as u64 {
        return Err(PackError::BadDelta(format!(
            "delta expects a {source_len}-byte base but the base is {} bytes",
            base.len()
        )));
    }
    let target_len = read_varint(delta, &mut pos)?;

    if target_len > MAX_OBJECT_BYTES as u64 {
        return Err(PackError::BadDelta("object too large".into()));
    }
    let mut out = Vec::with_capacity(target_len as usize);

    while pos < delta.len() {
        let op = delta[pos];
        pos += 1;
        if op & 0x80 != 0 {
            // Copy from base.
            let mut offset = 0usize;
            let mut size = 0usize;
            for i in 0..4 {
                if op & (1 << i) != 0 {
                    let b = *delta
                        .get(pos)
                        .ok_or_else(|| PackError::BadDelta("truncated copy offset".into()))?;
                    pos += 1;
                    offset |= usize::from(b) << (8 * i);
                }
            }
            for i in 0..3 {
                if op & (1 << (4 + i)) != 0 {
                    let b = *delta
                        .get(pos)
                        .ok_or_else(|| PackError::BadDelta("truncated copy size".into()))?;
                    pos += 1;
                    size |= usize::from(b) << (8 * i);
                }
            }
            // A size of zero means 0x10000, per the format.
            if size == 0 {
                size = 0x10000;
            }

            let end = offset
                .checked_add(size)
                .ok_or_else(|| PackError::BadDelta("copy range overflow".into()))?;
            if end > base.len() {
                return Err(PackError::BadDelta(format!(
                    "copy range {offset}..{end} exceeds base length {}",
                    base.len()
                )));
            }
            out.extend_from_slice(&base[offset..end]);
        } else if op != 0 {
            // Insert the next `op` bytes literally.
            let n = usize::from(op);
            let end = pos
                .checked_add(n)
                .ok_or_else(|| PackError::BadDelta("insert range overflow".into()))?;
            if end > delta.len() {
                return Err(PackError::BadDelta("truncated insert payload".into()));
            }
            out.extend_from_slice(&delta[pos..end]);
            pos = end;
        } else {
            // op == 0 is reserved and never valid.
            return Err(PackError::BadDelta("reserved delta opcode 0".into()));
        }
    }

    if out.len() as u64 != target_len {
        return Err(PackError::BadDelta(format!(
            "delta produced {} bytes but declared {target_len}",
            out.len()
        )));
    }

    Ok(out)
}

/// Read a little-endian base-128 varint.
fn read_varint(data: &[u8], pos: &mut usize) -> Result<u64, PackError> {
    let mut value = 0u64;
    let mut shift = 0u32;
    loop {
        let byte = *data
            .get(*pos)
            .ok_or_else(|| PackError::BadDelta("truncated varint".into()))?;
        *pos += 1;
        value |= u64::from(byte & 0x7f) << shift;
        if byte & 0x80 == 0 {
            return Ok(value);
        }
        shift += 7;
        if shift > 63 {
            return Err(PackError::BadDelta("varint too long".into()));
        }
    }
}

/// Encode a value as a little-endian base-128 varint.
///
/// Only used when constructing deltas (tests and future fixture builders); the reader
/// itself never needs to encode.
pub fn encode_varint(mut value: u64) -> Vec<u8> {
    let mut out = Vec::new();
    loop {
        let mut byte = (value & 0x7f) as u8;
        value >>= 7;
        if value != 0 {
            byte |= 0x80;
        }
        out.push(byte);
        if value == 0 {
            return out;
        }
    }
}

/// Every pack in a repository's object store.
pub fn packs_in(objects_dir: &Path) -> Vec<PathBuf> {
    let pack_dir = objects_dir.join("pack");
    let mut out = Vec::new();
    let Ok(entries) = fs::read_dir(pack_dir) else {
        return out;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.extension().and_then(|e| e.to_str()) == Some("pack") {
            out.push(path);
        }
    }
    out.sort();
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn varint(v: u64) -> Vec<u8> {
        encode_varint(v)
    }

    #[test]
    fn delta_copy_and_insert_round_trip() {
        // base = "hello world" (11 bytes)
        //
        // Delta instructions are built with a helper so the varint encoding cannot be
        // mistyped. An earlier version of this test pushed the length 12 directly,
        // which is invalid: values >= 128 need a continuation byte, and more
        // importantly the encoded target length must match what the instructions
        // actually produce.
        let base = b"hello world";

        // copy(offset=6, size=5) -> "world"
        let copy_world = {
            let mut v = vec![0x80u8 | 0x01 | 0x10];
            v.push(6); // offset byte 0
            v.push(5); // size byte 0
            v
        };
        // insert "!"
        let insert_bang = vec![1u8, b'!'];
        // copy(offset=0, size=5) -> "hello"
        let copy_hello = {
            let mut v = vec![0x80u8 | 0x01 | 0x10];
            v.push(0);
            v.push(5);
            v
        };

        let target: &[u8] = b"world!hello";
        let mut delta = Vec::new();
        delta.extend_from_slice(&varint(base.len() as u64));
        delta.extend_from_slice(&varint(target.len() as u64));
        delta.extend_from_slice(&copy_world);
        delta.extend_from_slice(&insert_bang);
        delta.extend_from_slice(&copy_hello);

        let out = apply_delta(base, &delta).expect("delta applies");
        assert_eq!(out, target);
    }

    #[test]
    fn delta_rejects_a_base_length_mismatch() {
        // Guards against applying a delta to the wrong object, which would corrupt
        // data silently.
        let delta = vec![99u8, 3, 1, b'x'];
        let err = apply_delta(b"abc", &delta).unwrap_err();
        assert!(matches!(err, PackError::BadDelta(_)));
    }

    #[test]
    fn delta_rejects_a_copy_beyond_the_base() {
        let base = b"abc";
        let mut delta = vec![3u8, 5];
        delta.push(0x80 | 0x01 | 0x10); // copy offset 0
        delta.push(0);
        delta.push(9); // size 9 > base length
        assert!(apply_delta(base, &delta).is_err());
    }

    #[test]
    fn delta_rejects_opcode_zero() {
        let mut delta = vec![3u8, 1];
        delta.push(0);
        assert!(apply_delta(b"abc", &delta).is_err());
    }

    #[test]
    fn varints_decode_across_multiple_bytes() {
        // 300 = 0b1_0010_1100 -> little-endian base-128: 0xAC 0x02
        let data = [0xAC, 0x02];
        let mut pos = 0;
        assert_eq!(read_varint(&data, &mut pos).unwrap(), 300);
        assert_eq!(pos, 2);
    }

    #[test]
    fn truncated_varint_is_an_error_not_a_panic() {
        let data = [0x80];
        let mut pos = 0;
        assert!(read_varint(&data, &mut pos).is_err());
    }

    #[test]
    fn object_ids_parse_only_at_the_right_length() {
        assert!(parse_oid(&"a".repeat(40)).is_some());
        assert!(parse_oid(&"a".repeat(39)).is_none());
        assert!(parse_oid("zzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzz").is_none());
    }

    #[test]
    fn hex_round_trips() {
        let bytes = [0xde, 0xad, 0xbe, 0xef];
        assert_eq!(to_hex(&bytes), "deadbeef");
        let hex = format!("{}{}", "deadbeef", "0".repeat(32));
        let parsed = parse_oid(&hex).expect("valid id");
        assert_eq!(&parsed[0..4], &bytes[..], "the first four bytes round-trip");
        assert_eq!(to_hex(&parsed), hex, "and the whole id round-trips");
    }

    #[test]
    fn opening_a_missing_index_reports_io_not_a_panic() {
        let path = std::env::temp_dir().join("devch-nonexistent.pack");
        assert!(matches!(PackFile::open(&path), Err(PackError::Io { .. })));
    }

    #[test]
    fn a_v1_index_is_reported_as_unsupported() {
        // Real .idx v1 files start with a fanout table, not the magic bytes.
        let bogus = vec![0u8; 8 + 256 * 4];
        assert!(find_in_index(&mut std::io::Cursor::new(bogus), &[0; 20]).is_err());
    }
}
