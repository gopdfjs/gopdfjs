use std::ops::Range;

use crate::error::{PdfError, UnsupportedFeature};
use crate::syntax::{
    consume_stream_eol, is_delimiter, is_whitespace, parse_indirect_ref, parse_u16_token,
    parse_u32_token, parse_usize_token, read_token, scan_dict_entries, skip_horizontal_ws,
    skip_pdf_value, skip_ws_and_comments, starts_with_keyword, trim_ws_and_comments,
};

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

/// Parse and validate a single indirect object at `offset`.
pub(crate) fn parse_indirect_object(
    bytes: &[u8],
    expected: ObjectRef,
    offset: usize,
) -> Result<RawObject, PdfError> {
    if offset >= bytes.len() {
        return Err(PdfError::InvalidOffset {
            obj_num: Some(expected.obj_num),
            offset,
            file_len: bytes.len(),
        });
    }

    let make_err = |detail: String| PdfError::InvalidObject {
        reference: expected,
        offset,
        detail,
    };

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
    let body_end =
        if bytes.get(body_start) == Some(&b'<') && bytes.get(body_start + 1) == Some(&b'<') {
            let (entries, after_dict) = scan_dict_entries(bytes, body_start).map_err(make_err)?;
            if entries.iter().any(|(key, span)| {
                *key == b"Type" && trim_ws_and_comments(&bytes[span.clone()]) == b"/ObjStm"
            }) {
                return Err(PdfError::Unsupported(UnsupportedFeature::ObjectStream));
            }

            let next_pos = skip_ws_and_comments(bytes, after_dict);
            if starts_with_keyword(bytes, next_pos, b"stream") {
                let after_stream_kw = next_pos + b"stream".len();
                let data_start = consume_stream_eol(bytes, after_stream_kw)
                    .ok_or_else(|| make_err("expected LF or CRLF after 'stream' keyword".into()))?;
                parse_stream_end(bytes, &entries, data_start, &make_err)?
            } else {
                after_dict
            }
        } else {
            skip_pdf_value(bytes, body_start, 0).map_err(make_err)?
        };

    let endobj_pos = skip_ws_and_comments(bytes, body_end);
    if !starts_with_keyword(bytes, endobj_pos, b"endobj") {
        return Err(make_err("missing 'endobj' keyword".into()));
    }
    let endobj_end = endobj_pos + b"endobj".len();

    Ok(RawObject {
        reference: expected,
        span: offset..endobj_end,
        body_span: body_start..body_end,
    })
}

fn parse_stream_end(
    bytes: &[u8],
    dict_entries: &[(&[u8], Range<usize>)],
    data_start: usize,
    make_err: &dyn Fn(String) -> PdfError,
) -> Result<usize, PdfError> {
    let length_span = dict_entries
        .iter()
        .rev()
        .find(|(key, _)| *key == b"Length")
        .map(|(_, span)| span.clone())
        .ok_or_else(|| make_err("stream dictionary missing /Length".into()))?;
    let length_val = trim_ws_and_comments(&bytes[length_span]);

    if let Some(len) = parse_usize_token(length_val) {
        let data_end = data_start
            .checked_add(len)
            .ok_or_else(|| make_err("stream /Length overflows usize".into()))?;
        if data_end > bytes.len() {
            return Err(make_err("stream /Length exceeds file length".into()));
        }
        let mut pos = data_end;
        while pos < bytes.len() && is_whitespace(bytes[pos]) {
            pos += 1;
        }
        if !starts_with_keyword(bytes, pos, b"endstream") {
            return Err(make_err(
                "missing 'endstream' keyword at stream /Length boundary".into(),
            ));
        }
        return Ok(pos + b"endstream".len());
    }

    if parse_indirect_ref(length_val).is_some() {
        // Milestone 1 does not eagerly resolve nested indirect objects for /Length.
        let needle = b"endstream";
        let mut search = data_start;
        while let Some(rel) = bytes[search..]
            .windows(needle.len())
            .position(|w| w == needle)
        {
            let candidate = search + rel;
            let before_ok = candidate == data_start || is_whitespace(bytes[candidate - 1]);
            let after_pos = candidate + needle.len();
            let after_ok = match bytes.get(after_pos) {
                None => true,
                Some(&b) => is_whitespace(b) || is_delimiter(b),
            };
            if before_ok && after_ok {
                return Ok(after_pos);
            }
            search = candidate + 1;
        }
        return Err(make_err(
            "missing 'endstream' keyword for indirect-length stream".into(),
        ));
    }

    Err(make_err(format!(
        "invalid stream /Length value '{}'",
        String::from_utf8_lossy(length_val)
    )))
}
