//! Internal PDF object layer (RFC 0059 milestones 1–2).
//!
//! Parses classic PDF cross-reference tables, trailer dictionaries, and `/Prev`
//! revision chains, resolves indirect objects lazily into owned PDF values with
//! per-object caching, and preserves stream payload byte ranges against the
//! immutable source buffer without decoding filters.

mod error;
mod object;
mod syntax;
mod xref;

use std::collections::BTreeMap;

pub use error::{PdfError, UnsupportedFeature};
pub use object::{Dictionary, Object, ObjectRef, RawObject, Stream, StreamData};
use object::{IndirectParseStep, ParsedObject};
pub use xref::{PdfHeader, Trailer, XrefEntry, XrefRevision};

/// Indexed PDF document backed by an immutable byte buffer.
///
/// Only the header, `startxref`, classic cross-reference table(s), and trailer
/// chain are parsed by [`Document::parse`]. Indirect objects are parsed on demand
/// via [`Document::object`] or [`Document::resolve_object`] and cached after
/// successful parses.
#[derive(Debug, Clone)]
pub struct Document {
    bytes: Vec<u8>,
    header: PdfHeader,
    xref: BTreeMap<u32, XrefEntry>,
    revisions: Vec<XrefRevision>,
    cache: BTreeMap<ObjectRef, ParsedObject>,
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

    /// Lazily parse and cache the indirect object identified by `reference`, returning its owned value.
    ///
    /// Only successful parses are stored in the cache.
    pub fn object(&mut self, reference: ObjectRef) -> Result<&Object, PdfError> {
        let mut visiting = Vec::new();
        self.ensure_resolved(reference, &mut visiting)?;
        Ok(&self.cache[&reference].value)
    }

    /// Return a previously resolved owned PDF value without triggering parsing.
    pub fn cached_value(&self, reference: ObjectRef) -> Option<&Object> {
        self.cache.get(&reference).map(|entry| &entry.value)
    }

    /// Return the raw (undecoded) payload bytes for `stream` backed by this document.
    pub fn stream_bytes<'a>(&'a self, stream: &'a Stream) -> Option<&'a [u8]> {
        stream.bytes(&self.bytes)
    }

    /// Lazily resolve `reference` and return its raw stream payload bytes if it is a stream object.
    pub fn resolve_stream_bytes(
        &mut self,
        reference: ObjectRef,
    ) -> Result<Option<&[u8]>, PdfError> {
        let mut visiting = Vec::new();
        self.ensure_resolved(reference, &mut visiting)?;
        match &self.cache[&reference].value {
            Object::Stream(stream) => Ok(stream.bytes(&self.bytes)),
            _ => Ok(None),
        }
    }

    /// Lazily parse and cache the indirect object identified by `reference`.
    ///
    /// Only successful parses are stored in the cache.
    pub fn resolve_object(&mut self, reference: ObjectRef) -> Result<&RawObject, PdfError> {
        let mut visiting = Vec::new();
        self.ensure_resolved(reference, &mut visiting)?;
        Ok(&self.cache[&reference].raw)
    }

    /// Resolve and cache `reference`, returning its body bytes inside the document buffer.
    pub fn object_bytes(&mut self, reference: ObjectRef) -> Result<&[u8], PdfError> {
        self.resolve_object(reference)?;
        let raw = &self.cache[&reference].raw;
        Ok(raw.body_bytes(&self.bytes))
    }

    /// Return a previously resolved object without triggering parsing.
    pub fn cached_object(&self, reference: ObjectRef) -> Option<&RawObject> {
        self.cache.get(&reference).map(|entry| &entry.raw)
    }

    /// Number of successfully parsed objects currently held in the cache.
    pub fn cached_object_count(&self) -> usize {
        self.cache.len()
    }

    /// Total number of cache-miss indirect object parse attempts performed.
    pub fn parse_invocations(&self) -> usize {
        self.parse_count
    }

    fn ensure_resolved(
        &mut self,
        reference: ObjectRef,
        visiting: &mut Vec<ObjectRef>,
    ) -> Result<(), PdfError> {
        if self.cache.contains_key(&reference) {
            return Ok(());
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

        if visiting.contains(&reference) {
            return Err(PdfError::InvalidObject {
                reference,
                offset,
                detail: "cyclic indirect /Length reference".into(),
            });
        }

        self.parse_count += 1;
        match object::parse_indirect_object_start(&self.bytes, reference, offset)? {
            IndirectParseStep::Done(parsed) => {
                self.cache.insert(reference, parsed);
                Ok(())
            }
            IndirectParseStep::NeedsIndirectLength(pending) => {
                let length_ref = pending.length_ref;
                visiting.push(reference);
                let length_result = self.ensure_resolved(length_ref, visiting);
                visiting.pop();
                length_result?;

                let length = match &self.cache[&length_ref].value {
                    Object::Integer(len) => *len,
                    _ => {
                        return Err(PdfError::InvalidObject {
                            reference,
                            offset,
                            detail: "indirect stream /Length must resolve to an integer".into(),
                        });
                    }
                };

                let parsed = object::finish_stream_object(&self.bytes, pending, length)?;
                self.cache.insert(reference, parsed);
                Ok(())
            }
        }
    }
}
