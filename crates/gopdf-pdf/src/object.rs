use std::collections::BTreeMap;
use std::ops::Range;

use crate::error::{PdfError, UnsupportedFeature};
use crate::syntax::{
    consume_eol, consume_stream_eol, parse_u16_token, parse_u32_token, parse_value, read_token,
    skip_horizontal_ws, skip_ws_and_comments, starts_with_keyword,
};

/// PDF dictionary mapping decoded name bytes to owned PDF objects.
pub type Dictionary = BTreeMap<Vec<u8>, Object>;

/// Indirect object identifier (`obj_num gen_num R`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct ObjectRef {
    pub obj_num: u32,
    pub gen_num: u16,
}

impl ObjectRef {
    pub const fn new(obj_num: u32, gen_num: u16) -> Self {
        Self { obj_num, gen_num }
    }
}

/// Stream payload storage.
///
/// Parsed streams retain a validated byte range into the owning `Document`'s
/// immutable source bytes without copying or decoding filters.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StreamData {
    /// Validated payload byte range into the owning `Document`'s immutable source bytes.
    SourceRange(Range<usize>),
    /// Owned payload bytes (for newly created or replaced streams).
    Owned(Vec<u8>),
}

/// PDF stream object consisting of its dictionary and raw (undecoded) payload.
#[derive(Debug, Clone, PartialEq)]
pub struct Stream {
    pub dict: Dictionary,
    pub data: StreamData,
}

impl Stream {
    /// Byte range into the owning `Document` buffer, or `None` for owned payloads.
    pub fn data_range(&self) -> Option<Range<usize>> {
        match &self.data {
            StreamData::SourceRange(range) => Some(range.clone()),
            StreamData::Owned(_) => None,
        }
    }

    /// Length of the raw stream payload in bytes.
    pub fn len(&self) -> usize {
        match &self.data {
            StreamData::SourceRange(range) => range.len(),
            StreamData::Owned(bytes) => bytes.len(),
        }
    }

    /// True if the raw stream payload is empty.
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Return the raw stream payload bytes against `source`.
    pub fn bytes<'a>(&'a self, source: &'a [u8]) -> Option<&'a [u8]> {
        match &self.data {
            StreamData::SourceRange(range) => source.get(range.clone()),
            StreamData::Owned(bytes) => Some(bytes.as_slice()),
        }
    }
}

/// Owned representation of supported PDF object values (RFC 0059 milestone 2).
#[derive(Debug, Clone, PartialEq)]
pub enum Object {
    Null,
    Bool(bool),
    Integer(i64),
    Real(f64),
    Name(Vec<u8>),
    String(Vec<u8>),
    Array(Vec<Object>),
    Dictionary(Dictionary),
    Reference(ObjectRef),
    Stream(Stream),
}

impl Object {
    pub fn is_null(&self) -> bool {
        matches!(self, Self::Null)
    }

    pub fn as_bool(&self) -> Option<bool> {
        match self {
            Self::Bool(v) => Some(*v),
            _ => None,
        }
    }

    pub fn as_i64(&self) -> Option<i64> {
        match self {
            Self::Integer(v) => Some(*v),
            _ => None,
        }
    }

    pub fn as_f64(&self) -> Option<f64> {
        match self {
            Self::Real(v) => Some(*v),
            _ => None,
        }
    }

    pub fn as_name(&self) -> Option<&[u8]> {
        match self {
            Self::Name(v) => Some(v.as_slice()),
            _ => None,
        }
    }

    pub fn as_str_bytes(&self) -> Option<&[u8]> {
        match self {
            Self::String(v) => Some(v.as_slice()),
            _ => None,
        }
    }

    pub fn as_array(&self) -> Option<&[Object]> {
        match self {
            Self::Array(v) => Some(v.as_slice()),
            _ => None,
        }
    }

    pub fn as_dict(&self) -> Option<&Dictionary> {
        match self {
            Self::Dictionary(v) => Some(v),
            _ => None,
        }
    }

    pub fn as_reference(&self) -> Option<ObjectRef> {
        match self {
            Self::Reference(v) => Some(*v),
            _ => None,
        }
    }

    pub fn as_stream(&self) -> Option<&Stream> {
        match self {
            Self::Stream(v) => Some(v),
            _ => None,
        }
    }

    pub fn dict_get(&self, key: &[u8]) -> Option<&Object> {
        match self {
            Self::Dictionary(dict) => dict.get(key),
            Self::Stream(stream) => stream.dict.get(key),
            _ => None,
        }
    }
}

/// Byte spans for a lazily resolved indirect object inside the immutable PDF buffer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RawObject {
    pub reference: ObjectRef,
    /// Full span covering `N G obj ... endobj`.
    pub span: Range<usize>,
    /// Trimmed span covering the object body between `obj` and `endobj`.
    pub body_span: Range<usize>,
}

impl RawObject {
    /// Slice the object body bytes from the owning document buffer.
    pub fn body_bytes<'a>(&self, source: &'a [u8]) -> &'a [u8] {
        &source[self.body_span.clone()]
    }
}

/// Cached pair of raw spans and parsed owned value for a resolved indirect object.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct ParsedObject {
    pub raw: RawObject,
    pub value: Object,
}

/// Intermediate state for a stream whose `/Length` is an indirect reference.
pub(crate) struct PendingStream {
    pub expected: ObjectRef,
    pub offset: usize,
    pub body_start: usize,
    pub dict: Dictionary,
    pub data_start: usize,
    pub length_ref: ObjectRef,
}

pub(crate) enum IndirectParseStep {
    Done(ParsedObject),
    NeedsIndirectLength(PendingStream),
}

fn make_invalid_object(reference: ObjectRef, offset: usize, detail: String) -> PdfError {
    PdfError::InvalidObject {
        reference,
        offset,
        detail,
    }
}

/// Parse an indirect object header and value at `offset`.
///
/// Direct-length streams and non-stream objects finish immediately. Streams with
/// an indirect `/Length` reference return [`IndirectParseStep::NeedsIndirectLength`]
/// so the caller can lazily resolve the length object without borrow conflicts.
pub(crate) fn parse_indirect_object_start(
    bytes: &[u8],
    expected: ObjectRef,
    offset: usize,
) -> Result<IndirectParseStep, PdfError> {
    if offset >= bytes.len() {
        return Err(PdfError::InvalidOffset {
            obj_num: Some(expected.obj_num),
            offset,
            file_len: bytes.len(),
        });
    }

    let make_err = |detail: String| make_invalid_object(expected, offset, detail);

    let pos = skip_horizontal_ws(bytes, offset);
    let (obj_tok, after_obj) =
        read_token(bytes, pos).ok_or_else(|| make_err("missing object number".into()))?;
    let found_obj = parse_u32_token(obj_tok).ok_or_else(|| {
        make_err(format!(
            "invalid object number '{}'",
            String::from_utf8_lossy(obj_tok)
        ))
    })?;

    let pos = skip_ws_and_comments(bytes, after_obj);
    if pos == after_obj {
        return Err(make_err("missing whitespace after object number".into()));
    }
    let (gen_tok, after_gen) =
        read_token(bytes, pos).ok_or_else(|| make_err("missing generation number".into()))?;
    let found_gen = parse_u16_token(gen_tok).ok_or_else(|| {
        make_err(format!(
            "invalid generation number '{}'",
            String::from_utf8_lossy(gen_tok)
        ))
    })?;

    let pos = skip_ws_and_comments(bytes, after_gen);
    if pos == after_gen {
        return Err(make_err(
            "missing whitespace after generation number".into(),
        ));
    }
    if !starts_with_keyword(bytes, pos, b"obj") {
        return Err(make_err("missing 'obj' keyword".into()));
    }

    if found_obj != expected.obj_num || found_gen != expected.gen_num {
        return Err(make_err(format!(
            "header mismatch: found {found_obj} {found_gen} obj"
        )));
    }

    let body_start = skip_ws_and_comments(bytes, pos + b"obj".len());
    let (value, val_end) = parse_value(bytes, body_start, 0).map_err(make_err)?;

    if let Object::Dictionary(dict) = value {
        if dict.get(b"Type".as_slice()) == Some(&Object::Name(b"ObjStm".to_vec())) {
            return Err(PdfError::Unsupported(UnsupportedFeature::ObjectStream));
        }

        let next_pos = skip_ws_and_comments(bytes, val_end);
        if starts_with_keyword(bytes, next_pos, b"stream") {
            let after_stream_kw = next_pos + b"stream".len();
            let data_start = consume_stream_eol(bytes, after_stream_kw)
                .ok_or_else(|| make_err("expected LF or CRLF after 'stream' keyword".into()))?;

            return match dict.get(b"Length".as_slice()) {
                Some(Object::Integer(len)) => {
                    let len = *len;
                    let parsed = finish_stream_with_length(
                        bytes, expected, offset, body_start, dict, data_start, len,
                    )?;
                    Ok(IndirectParseStep::Done(parsed))
                }
                Some(Object::Reference(length_ref)) => {
                    let length_ref = *length_ref;
                    Ok(IndirectParseStep::NeedsIndirectLength(PendingStream {
                        expected,
                        offset,
                        body_start,
                        dict,
                        data_start,
                        length_ref,
                    }))
                }
                None => Err(make_err("stream dictionary missing /Length".into())),
                Some(_) => Err(make_err(
                    "invalid stream /Length value: expected integer or indirect reference".into(),
                )),
            };
        }

        let parsed = finish_non_stream(
            bytes,
            expected,
            offset,
            body_start,
            val_end,
            Object::Dictionary(dict),
        )?;
        return Ok(IndirectParseStep::Done(parsed));
    }

    let parsed = finish_non_stream(bytes, expected, offset, body_start, val_end, value)?;
    Ok(IndirectParseStep::Done(parsed))
}

/// Complete parsing of a stream object once its indirect `/Length` has been resolved.
pub(crate) fn finish_stream_object(
    bytes: &[u8],
    pending: PendingStream,
    length: i64,
) -> Result<ParsedObject, PdfError> {
    finish_stream_with_length(
        bytes,
        pending.expected,
        pending.offset,
        pending.body_start,
        pending.dict,
        pending.data_start,
        length,
    )
}

fn finish_non_stream(
    bytes: &[u8],
    expected: ObjectRef,
    offset: usize,
    body_start: usize,
    body_end: usize,
    value: Object,
) -> Result<ParsedObject, PdfError> {
    let endobj_pos = skip_ws_and_comments(bytes, body_end);
    if !starts_with_keyword(bytes, endobj_pos, b"endobj") {
        return Err(make_invalid_object(
            expected,
            offset,
            "missing 'endobj' keyword".into(),
        ));
    }
    let endobj_end = endobj_pos + b"endobj".len();
    Ok(ParsedObject {
        raw: RawObject {
            reference: expected,
            span: offset..endobj_end,
            body_span: body_start..body_end,
        },
        value,
    })
}

fn finish_stream_with_length(
    bytes: &[u8],
    expected: ObjectRef,
    offset: usize,
    body_start: usize,
    dict: Dictionary,
    data_start: usize,
    length: i64,
) -> Result<ParsedObject, PdfError> {
    let make_err = |detail: String| make_invalid_object(expected, offset, detail);

    if length < 0 {
        return Err(make_err(format!(
            "stream /Length must be non-negative, got {length}"
        )));
    }
    let len_usize =
        usize::try_from(length).map_err(|_| make_err("stream /Length overflows usize".into()))?;
    let data_end = data_start
        .checked_add(len_usize)
        .ok_or_else(|| make_err("stream /Length overflows usize".into()))?;
    if data_end > bytes.len() {
        return Err(make_err("stream /Length exceeds file length".into()));
    }

    // Per PDF 1.7 §7.3.8.1, at most one optional EOL precedes `endstream`.
    let endstream_pos = consume_eol(bytes, data_end).unwrap_or(data_end);
    if !starts_with_keyword(bytes, endstream_pos, b"endstream") {
        return Err(make_err(
            "missing 'endstream' keyword at stream /Length boundary".into(),
        ));
    }
    let body_end = endstream_pos + b"endstream".len();

    let endobj_pos = skip_ws_and_comments(bytes, body_end);
    if !starts_with_keyword(bytes, endobj_pos, b"endobj") {
        return Err(make_err("missing 'endobj' keyword".into()));
    }
    let endobj_end = endobj_pos + b"endobj".len();

    let stream = Stream {
        dict,
        data: StreamData::SourceRange(data_start..data_end),
    };

    Ok(ParsedObject {
        raw: RawObject {
            reference: expected,
            span: offset..endobj_end,
            body_span: body_start..body_end,
        },
        value: Object::Stream(stream),
    })
}
