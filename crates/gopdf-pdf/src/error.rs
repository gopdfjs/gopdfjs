use std::fmt;

use crate::object::ObjectRef;

/// Features explicitly rejected by this milestone with typed errors.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UnsupportedFeature {
    /// Document trailer declares an `/Encrypt` dictionary or reference.
    EncryptedPdf,
    /// Cross-reference stream (`/Type /XRef`) or hybrid `/XRefStm` entry.
    XrefStream,
    /// Compressed object stream (`/Type /ObjStm`).
    ObjectStream,
}

impl fmt::Display for UnsupportedFeature {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::EncryptedPdf => f.write_str("encrypted PDFs are not supported"),
            Self::XrefStream => f.write_str("cross-reference streams are not supported"),
            Self::ObjectStream => f.write_str("object streams are not supported"),
        }
    }
}

/// Typed errors returned by the `gopdf-pdf` object layer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PdfError {
    /// Missing or malformed `%PDF-x.y` file header.
    InvalidHeader(String),
    /// Missing or malformed `startxref` / `%%EOF` footer.
    InvalidStartXref(String),
    /// Malformed classic `xref` table, subsection range, overlap, or entry.
    InvalidXref(String),
    /// Missing or malformed `trailer` dictionary, or cyclic `/Prev` chain.
    InvalidTrailer(String),
    /// A `startxref`, `/Prev`, or in-use xref byte offset is out of valid bounds.
    InvalidOffset {
        obj_num: Option<u32>,
        offset: usize,
        file_len: usize,
    },
    /// An indirect object at an indexed byte offset is malformed or mismatched.
    InvalidObject {
        reference: ObjectRef,
        offset: usize,
        detail: String,
    },
    /// The requested object number is absent from the merged xref index.
    ObjectNotFound(ObjectRef),
    /// The newest xref revision marks the requested object number as free (`f`).
    FreeObject {
        requested: ObjectRef,
        entry_generation: u16,
    },
    /// The object is in use, but its indexed generation differs from the request.
    GenerationMismatch {
        obj_num: u32,
        requested: u16,
        actual: u16,
    },
    /// The input uses a PDF feature outside this milestone's supported scope.
    Unsupported(UnsupportedFeature),
    /// Incremental serialization failed (invalid object number, value, range, or offset).
    Serialization(String),
}

impl fmt::Display for PdfError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidHeader(msg) => write!(f, "invalid PDF header: {msg}"),
            Self::InvalidStartXref(msg) => write!(f, "invalid startxref: {msg}"),
            Self::InvalidXref(msg) => write!(f, "invalid xref table: {msg}"),
            Self::InvalidTrailer(msg) => write!(f, "invalid trailer: {msg}"),
            Self::InvalidOffset {
                obj_num: Some(obj_num),
                offset,
                file_len,
            } => write!(
                f,
                "invalid byte offset {offset} for object {obj_num} (file length {file_len})"
            ),
            Self::InvalidOffset {
                obj_num: None,
                offset,
                file_len,
            } => write!(f, "invalid byte offset {offset} (file length {file_len})"),
            Self::InvalidObject {
                reference,
                offset,
                detail,
            } => write!(
                f,
                "invalid indirect object {} {} at offset {offset}: {detail}",
                reference.obj_num, reference.gen_num
            ),
            Self::ObjectNotFound(reference) => {
                write!(
                    f,
                    "object {} {} not found in xref index",
                    reference.obj_num, reference.gen_num
                )
            }
            Self::FreeObject {
                requested,
                entry_generation,
            } => write!(
                f,
                "object {} {} is free (entry generation {entry_generation})",
                requested.obj_num, requested.gen_num
            ),
            Self::GenerationMismatch {
                obj_num,
                requested,
                actual,
            } => write!(
                f,
                "generation mismatch for object {obj_num}: requested {requested}, actual {actual}"
            ),
            Self::Unsupported(feature) => write!(f, "unsupported PDF feature: {feature}"),
            Self::Serialization(msg) => write!(f, "serialization error: {msg}"),
        }
    }
}

impl std::error::Error for PdfError {}
