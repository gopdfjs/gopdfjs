//! Internal PDF object layer (RFC 0059 milestone 1).
//!
//! Parses classic PDF cross-reference tables, trailer dictionaries, and `/Prev`
//! revision chains, and resolves indirect objects lazily with per-object caching.

mod error;
mod object;
mod syntax;
mod xref;

use std::collections::BTreeMap;

pub use error::{PdfError, UnsupportedFeature};
pub use object::{ObjectRef, RawObject};
pub use xref::{PdfHeader, Trailer, XrefEntry, XrefRevision};

/// Indexed PDF document backed by an immutable byte buffer.
///
/// Only the header, `startxref`, classic cross-reference table(s), and trailer
/// chain are parsed by [`Document::parse`]. Indirect objects are parsed on demand
/// via [`Document::resolve_object`] and cached after successful parses.
#[derive(Debug, Clone)]
pub struct Document {
    bytes: Vec<u8>,
    header: PdfHeader,
    xref: BTreeMap<u32, XrefEntry>,
    revisions: Vec<XrefRevision>,
    cache: BTreeMap<ObjectRef, RawObject>,
    parse_count: usize,
}

impl Document {
    /// Parse the PDF header, classic xref chain, and trailer dictionaries.
    pub fn parse(bytes: &[u8]) -> Result<Self, PdfError> {
        Self::from_bytes(bytes.to_vec())
    }

    /// Owned variant of [`Document::parse`] that avoids copying the input buffer.
    pub fn from_bytes(bytes: Vec<u8>) -> Result<Self, PdfError> {
        let (header, header_end) = xref::parse_header(&bytes)?;
        let startxref = xref::find_startxref(&bytes)?;
        let (xref, revisions) = xref::parse_xref_chain(&bytes, header_end, startxref)?;
        Ok(Self {
            bytes,
            header,
            xref,
            revisions,
            cache: BTreeMap::new(),
            parse_count: 0,
        })
    }

    /// Parsed `%PDF-major.minor` header.
    pub fn header(&self) -> PdfHeader {
        self.header
    }

    /// Original immutable PDF bytes.
    pub fn bytes(&self) -> &[u8] {
        &self.bytes
    }

    /// Newest trailer dictionary in the `/Prev` revision chain.
    pub fn trailer(&self) -> &Trailer {
        &self.revisions[0].trailer
    }

    /// All parsed xref revisions ordered from newest (`[0]`) to oldest.
    pub fn revisions(&self) -> &[XrefRevision] {
        &self.revisions
    }

    /// Catalog `/Root` reference from the newest revision that specifies one.
    pub fn root(&self) -> Option<ObjectRef> {
        self.revisions.iter().find_map(|rev| rev.trailer.root)
    }

    /// Merged (newest-wins) xref entry for `obj_num`.
    pub fn xref_entry(&self, obj_num: u32) -> Option<XrefEntry> {
        self.xref.get(&obj_num).copied()
    }

    /// Merged (newest-wins) xref index map keyed by object number.
    pub fn xref_entries(&self) -> &BTreeMap<u32, XrefEntry> {
        &self.xref
    }

    /// Lazily parse and cache the indirect object identified by `reference`.
    ///
    /// Only successful parses are stored in the cache.
    pub fn resolve_object(&mut self, reference: ObjectRef) -> Result<&RawObject, PdfError> {
        if self.cache.contains_key(&reference) {
            return Ok(&self.cache[&reference]);
        }

        let entry = self
            .xref
            .get(&reference.obj_num)
            .copied()
            .ok_or(PdfError::ObjectNotFound(reference))?;

        let (offset, actual_gen) = match entry {
            XrefEntry::Free { generation, .. } => {
                return Err(PdfError::FreeObject {
                    requested: reference,
                    entry_generation: generation,
                });
            }
            XrefEntry::InUse { offset, generation } => (offset, generation),
        };

        if actual_gen != reference.gen_num {
            return Err(PdfError::GenerationMismatch {
                obj_num: reference.obj_num,
                requested: reference.gen_num,
                actual: actual_gen,
            });
        }

        self.parse_count += 1;
        let raw = object::parse_indirect_object(&self.bytes, reference, offset)?;
        Ok(self.cache.entry(reference).or_insert(raw))
    }

    /// Resolve and cache `reference`, returning its body bytes inside the document buffer.
    pub fn object_bytes(&mut self, reference: ObjectRef) -> Result<&[u8], PdfError> {
        self.resolve_object(reference)?;
        let raw = &self.cache[&reference];
        Ok(raw.body_bytes(&self.bytes))
    }

    /// Return a previously resolved object without triggering parsing.
    pub fn cached_object(&self, reference: ObjectRef) -> Option<&RawObject> {
        self.cache.get(&reference)
    }

    /// Number of successfully parsed objects currently held in the cache.
    pub fn cached_object_count(&self) -> usize {
        self.cache.len()
    }

    /// Total number of cache-miss indirect object parse attempts performed.
    pub fn parse_invocations(&self) -> usize {
        self.parse_count
    }
}
