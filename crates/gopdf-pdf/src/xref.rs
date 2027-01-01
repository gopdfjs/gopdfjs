use std::collections::{BTreeMap, BTreeSet};

use crate::error::{PdfError, UnsupportedFeature};
use crate::object::{Object, ObjectRef};
use crate::syntax::{
    consume_eol, is_whitespace, parse_indirect_ref, parse_name, parse_u16_token, parse_u32_token,
    parse_usize_token, parse_value, read_token, scan_dict_entries, skip_horizontal_ws,
    skip_ws_and_comments, starts_with_keyword, trim_ws_and_comments,
};

/// Parsed `%PDF-major.minor` file header.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PdfHeader {
    pub major: u8,
    pub minor: u8,
}

/// Cross-reference entry for a single object number.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum XrefEntry {
    InUse { offset: usize, generation: u16 },
    Free { next_free: u32, generation: u16 },
}

/// Parsed subset of a classic PDF trailer dictionary.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Trailer {
    pub size: u32,
    pub root: Option<ObjectRef>,
    pub info: Option<ObjectRef>,
    pub prev: Option<usize>,
    pub id: Option<[Vec<u8>; 2]>,
}

/// One revision in a classic xref `/Prev` chain.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct XrefRevision {
    pub xref_offset: usize,
    pub trailer: Trailer,
}

const TAIL_SEARCH_WINDOW: usize = 1024;
const MIN_XREF_ENTRY_BYTES: usize = 19;

/// Parse `%PDF-major.minor<eol>` at byte offset 0.
pub(crate) fn parse_header(bytes: &[u8]) -> Result<(PdfHeader, usize), PdfError> {
    if !bytes.starts_with(b"%PDF-") {
        return Err(PdfError::InvalidHeader(
            "input does not start with %PDF-".into(),
        ));
    }
    let Some(&major_byte) = bytes.get(5) else {
        return Err(PdfError::InvalidHeader("truncated PDF version".into()));
    };
    let Some(&dot_byte) = bytes.get(6) else {
        return Err(PdfError::InvalidHeader("truncated PDF version".into()));
    };
    let Some(&minor_byte) = bytes.get(7) else {
        return Err(PdfError::InvalidHeader("truncated PDF version".into()));
    };
    if !matches!(major_byte, b'1'..=b'9') || dot_byte != b'.' || !minor_byte.is_ascii_digit() {
        return Err(PdfError::InvalidHeader(
            "malformed PDF version number".into(),
        ));
    }
    let after_ws = skip_horizontal_ws(bytes, 8);
    let header_end = consume_eol(bytes, after_ws)
        .ok_or_else(|| PdfError::InvalidHeader("missing EOL after %PDF-x.y header".into()))?;
    Ok((
        PdfHeader {
            major: major_byte - b'0',
            minor: minor_byte - b'0',
        },
        header_end,
    ))
}

/// Locate `%%EOF` and its preceding `startxref` byte offset within the tail window.
pub(crate) fn find_startxref(bytes: &[u8]) -> Result<usize, PdfError> {
    let window_start = bytes.len().saturating_sub(TAIL_SEARCH_WINDOW);
    let window = &bytes[window_start..];

    let eof_rel = rfind_subslice(window, b"%%EOF")
        .ok_or_else(|| PdfError::InvalidStartXref("missing %%EOF marker".into()))?;
    let after_eof = window_start + eof_rel + b"%%EOF".len();
    if !bytes[after_eof..].iter().all(|&b| is_whitespace(b)) {
        return Err(PdfError::InvalidStartXref(
            "unexpected trailing bytes after %%EOF".into(),
        ));
    }

    let eof_abs = window_start + eof_rel;
    let search_slice = &bytes[window_start..eof_abs];
    let mut scan_end = search_slice.len();
    let keyword_abs = loop {
        let Some(rel) = rfind_subslice(&search_slice[..scan_end], b"startxref") else {
            return Err(PdfError::InvalidStartXref(
                "missing startxref keyword".into(),
            ));
        };
        let abs = window_start + rel;
        let before_ok = abs == 0 || is_whitespace(bytes[abs - 1]);
        let after_pos = abs + b"startxref".len();
        let after_ok = bytes.get(after_pos).is_some_and(|&b| is_whitespace(b));
        if before_ok && after_ok {
            break abs;
        }
        scan_end = rel;
    };

    let before_eof = &bytes[..eof_abs];
    let offset_start = skip_ws_and_comments(before_eof, keyword_abs + b"startxref".len());
    let (offset_tok, after_offset) = read_token(before_eof, offset_start)
        .ok_or_else(|| PdfError::InvalidStartXref("missing startxref offset".into()))?;
    let offset = parse_usize_token(offset_tok).ok_or_else(|| {
        PdfError::InvalidStartXref(format!(
            "invalid startxref offset '{}'",
            String::from_utf8_lossy(offset_tok)
        ))
    })?;
    let trailing = skip_ws_and_comments(before_eof, after_offset);
    if trailing != eof_abs {
        return Err(PdfError::InvalidStartXref(
            "unexpected bytes between startxref offset and %%EOF".into(),
        ));
    }
    if offset >= bytes.len() {
        return Err(PdfError::InvalidOffset {
            obj_num: None,
            offset,
            file_len: bytes.len(),
        });
    }
    Ok(offset)
}

/// Follow classic xref sections and `/Prev` chains, applying newest-revision shadowing.
pub(crate) fn parse_xref_chain(
    bytes: &[u8],
    header_end: usize,
    startxref_offset: usize,
) -> Result<(BTreeMap<u32, XrefEntry>, Vec<XrefRevision>), PdfError> {
    let mut visited_offsets = BTreeSet::new();
    let mut merged: BTreeMap<u32, XrefEntry> = BTreeMap::new();
    let mut revisions: Vec<XrefRevision> = Vec::new();
    let mut current_offset = startxref_offset;

    loop {
        if current_offset < header_end || current_offset >= bytes.len() {
            return Err(PdfError::InvalidOffset {
                obj_num: None,
                offset: current_offset,
                file_len: bytes.len(),
            });
        }
        if !visited_offsets.insert(current_offset) {
            return Err(PdfError::InvalidTrailer(format!(
                "cyclic /Prev chain at offset {current_offset}"
            )));
        }

        if starts_with_keyword(bytes, current_offset, b"xref") {
            let (rev_entries, ranges, trailer) =
                parse_classic_section(bytes, header_end, current_offset)?;

            for &(start, end) in &ranges {
                if end > trailer.size {
                    return Err(PdfError::InvalidXref(format!(
                        "subsection range {start}..{end} exceeds trailer /Size {}",
                        trailer.size
                    )));
                }
            }
            for &(obj_num, entry) in &rev_entries {
                if let XrefEntry::Free { next_free, .. } = entry {
                    if next_free >= trailer.size {
                        return Err(PdfError::InvalidXref(format!(
                            "free entry for object {obj_num} references next_free {next_free} >= /Size {}",
                            trailer.size
                        )));
                    }
                }
                // Newest revision always wins (including free entries shadowing older in-use ones).
                merged.entry(obj_num).or_insert(entry);
            }

            let next_prev = trailer.prev;
            revisions.push(XrefRevision {
                xref_offset: current_offset,
                trailer,
            });

            match next_prev {
                Some(prev_offset) => {
                    if prev_offset >= bytes.len() {
                        return Err(PdfError::InvalidOffset {
                            obj_num: None,
                            offset: prev_offset,
                            file_len: bytes.len(),
                        });
                    }
                    if visited_offsets.contains(&prev_offset) {
                        return Err(PdfError::InvalidTrailer(format!(
                            "cyclic /Prev chain at offset {prev_offset}"
                        )));
                    }
                    current_offset = prev_offset;
                }
                None => break,
            }
        } else if looks_like_xref_stream(bytes, current_offset) {
            return Err(PdfError::Unsupported(UnsupportedFeature::XrefStream));
        } else {
            return Err(PdfError::InvalidXref(format!(
                "expected 'xref' keyword at offset {current_offset}"
            )));
        }
    }

    let newest_size = revisions[0].trailer.size;
    for &obj_num in merged.keys() {
        if obj_num >= newest_size {
            return Err(PdfError::InvalidXref(format!(
                "object number {obj_num} >= newest trailer /Size {newest_size}"
            )));
        }
    }

    Ok((merged, revisions))
}

fn parse_classic_section(
    bytes: &[u8],
    header_end: usize,
    xref_offset: usize,
) -> Result<(Vec<(u32, XrefEntry)>, Vec<(u32, u32)>, Trailer), PdfError> {
    let mut pos = xref_offset + b"xref".len();
    let mut entries = Vec::new();
    let mut ranges: Vec<(u32, u32)> = Vec::new();

    loop {
        pos = skip_ws_and_comments(bytes, pos);
        if starts_with_keyword(bytes, pos, b"trailer") {
            break;
        }
        if pos >= bytes.len() {
            return Err(PdfError::InvalidXref(
                "unexpected EOF before trailer keyword".into(),
            ));
        }

        let (first_tok, after_first) = read_token(bytes, pos).ok_or_else(|| {
            PdfError::InvalidXref("missing subsection start object number".into())
        })?;
        let first_obj = parse_u32_token(first_tok).ok_or_else(|| {
            PdfError::InvalidXref(format!(
                "invalid subsection start '{}'",
                String::from_utf8_lossy(first_tok)
            ))
        })?;

        let after_sep = skip_horizontal_ws(bytes, after_first);
        if after_sep == after_first {
            return Err(PdfError::InvalidXref(
                "missing whitespace in subsection header".into(),
            ));
        }

        let (count_tok, after_count) = read_token(bytes, after_sep)
            .ok_or_else(|| PdfError::InvalidXref("missing subsection entry count".into()))?;
        let count = parse_u32_token(count_tok).ok_or_else(|| {
            PdfError::InvalidXref(format!(
                "invalid subsection count '{}'",
                String::from_utf8_lossy(count_tok)
            ))
        })?;

        let after_header_ws = skip_horizontal_ws(bytes, after_count);
        pos = consume_eol(bytes, after_header_ws)
            .ok_or_else(|| PdfError::InvalidXref("missing EOL after subsection header".into()))?;

        let end_obj = first_obj
            .checked_add(count)
            .ok_or_else(|| PdfError::InvalidXref("subsection range overflows u32".into()))?;

        if ranges.iter().any(|&(s, e)| first_obj < e && s < end_obj) {
            return Err(PdfError::InvalidXref(format!(
                "overlapping xref subsection range {first_obj}..{end_obj}"
            )));
        }

        let count_usize = usize::try_from(count)
            .map_err(|_| PdfError::InvalidXref("subsection count overflows usize".into()))?;
        let min_bytes_needed = count_usize
            .checked_mul(MIN_XREF_ENTRY_BYTES)
            .ok_or_else(|| PdfError::InvalidXref("subsection size overflows usize".into()))?;
        if min_bytes_needed > bytes.len().saturating_sub(pos) {
            return Err(PdfError::InvalidXref(format!(
                "truncated xref subsection {first_obj}..{end_obj}"
            )));
        }

        entries.reserve(count_usize);
        for i in 0..count {
            let obj_num = first_obj + i;
            let (entry, next_pos) = parse_xref_entry(bytes, pos, obj_num, header_end)?;
            entries.push((obj_num, entry));
            pos = next_pos;
        }
        ranges.push((first_obj, end_obj));
    }

    if ranges.is_empty() {
        return Err(PdfError::InvalidXref(
            "xref section must contain at least one subsection".into(),
        ));
    }

    let trailer = parse_trailer(bytes, pos)?;
    Ok((entries, ranges, trailer))
}

fn parse_xref_entry(
    bytes: &[u8],
    pos: usize,
    obj_num: u32,
    header_end: usize,
) -> Result<(XrefEntry, usize), PdfError> {
    let entry_slice = bytes.get(pos..pos + 18).ok_or_else(|| {
        PdfError::InvalidXref(format!("truncated xref entry for object {obj_num}"))
    })?;

    let field1 = &entry_slice[0..10];
    if !field1.iter().all(|b| b.is_ascii_digit()) {
        return Err(PdfError::InvalidXref(format!(
            "invalid 10-digit field for object {obj_num}"
        )));
    }
    if entry_slice[10] != b' ' {
        return Err(PdfError::InvalidXref(format!(
            "missing space after offset field for object {obj_num}"
        )));
    }
    let gen_bytes = &entry_slice[11..16];
    let generation = parse_u16_token(gen_bytes).ok_or_else(|| {
        PdfError::InvalidXref(format!(
            "invalid generation '{}' for object {obj_num}",
            String::from_utf8_lossy(gen_bytes)
        ))
    })?;
    if entry_slice[16] != b' ' {
        return Err(PdfError::InvalidXref(format!(
            "missing space after generation field for object {obj_num}"
        )));
    }
    let flag = entry_slice[17];
    let eol_start = pos + 18;
    let next_pos = if bytes.get(eol_start..eol_start + 2) == Some(b"\r\n") {
        eol_start + 2
    } else if bytes.get(eol_start..eol_start + 2) == Some(b" \n")
        || bytes.get(eol_start..eol_start + 2) == Some(b" \r")
    {
        eol_start + 2
    } else if matches!(bytes.get(eol_start), Some(b'\n' | b'\r')) {
        eol_start + 1
    } else {
        return Err(PdfError::InvalidXref(format!(
            "invalid line terminator in xref entry for object {obj_num}"
        )));
    };

    match flag {
        b'n' => {
            if obj_num == 0 {
                return Err(PdfError::InvalidXref("object 0 cannot be in use".into()));
            }
            let offset = parse_usize_token(field1).ok_or_else(|| {
                PdfError::InvalidXref(format!("invalid offset digits for object {obj_num}"))
            })?;
            if offset < header_end || offset >= bytes.len() {
                return Err(PdfError::InvalidOffset {
                    obj_num: Some(obj_num),
                    offset,
                    file_len: bytes.len(),
                });
            }
            Ok((XrefEntry::InUse { offset, generation }, next_pos))
        }
        b'f' => {
            let next_free = parse_u32_token(field1).ok_or_else(|| {
                PdfError::InvalidXref(format!(
                    "invalid next-free object number for object {obj_num}"
                ))
            })?;
            Ok((
                XrefEntry::Free {
                    next_free,
                    generation,
                },
                next_pos,
            ))
        }
        _ => Err(PdfError::InvalidXref(format!(
            "invalid xref flag byte 0x{flag:02x} for object {obj_num}"
        ))),
    }
}

fn parse_trailer(bytes: &[u8], trailer_kw_pos: usize) -> Result<Trailer, PdfError> {
    let dict_start = skip_ws_and_comments(bytes, trailer_kw_pos + b"trailer".len());
    let (entries, _) = scan_dict_entries(bytes, dict_start).map_err(PdfError::InvalidTrailer)?;

    let mut size: Option<u32> = None;
    let mut root: Option<ObjectRef> = None;
    let mut info: Option<ObjectRef> = None;
    let mut prev: Option<usize> = None;
    let mut id: Option<[Vec<u8>; 2]> = None;

    for (key, span) in entries {
        let val = trim_ws_and_comments(&bytes[span]);
        match key.as_slice() {
            b"Encrypt" => {
                if val != b"null" {
                    return Err(PdfError::Unsupported(UnsupportedFeature::EncryptedPdf));
                }
            }
            b"XRefStm" => {
                if val != b"null" {
                    return Err(PdfError::Unsupported(UnsupportedFeature::XrefStream));
                }
            }
            b"Size" => {
                let parsed = parse_u32_token(val).filter(|&n| n >= 1).ok_or_else(|| {
                    PdfError::InvalidTrailer(format!(
                        "invalid /Size value '{}'",
                        String::from_utf8_lossy(val)
                    ))
                })?;
                size = Some(parsed);
            }
            b"Prev" => {
                if val == b"null" {
                    prev = None;
                } else {
                    let parsed = parse_usize_token(val).ok_or_else(|| {
                        PdfError::InvalidTrailer(format!(
                            "invalid /Prev value '{}'",
                            String::from_utf8_lossy(val)
                        ))
                    })?;
                    prev = Some(parsed);
                }
            }
            b"Root" => {
                if val == b"null" {
                    root = None;
                } else {
                    let parsed = parse_indirect_ref(val).ok_or_else(|| {
                        PdfError::InvalidTrailer(format!(
                            "invalid /Root value '{}'",
                            String::from_utf8_lossy(val)
                        ))
                    })?;
                    root = Some(parsed);
                }
            }
            b"Info" => {
                if val == b"null" {
                    info = None;
                } else {
                    let parsed = parse_indirect_ref(val).ok_or_else(|| {
                        PdfError::InvalidTrailer(format!(
                            "invalid /Info value '{}'",
                            String::from_utf8_lossy(val)
                        ))
                    })?;
                    info = Some(parsed);
                }
            }
            b"ID" => {
                if val == b"null" {
                    id = None;
                } else {
                    let (parsed, end) = parse_value(val, 0, 0).map_err(PdfError::InvalidTrailer)?;
                    if skip_ws_and_comments(val, end) != val.len() {
                        return Err(PdfError::InvalidTrailer(
                            "unexpected trailing bytes in /ID value".into(),
                        ));
                    }
                    match parsed {
                        Object::Array(mut items) if items.len() == 2 => {
                            let second = items.pop().expect("len checked");
                            let first = items.pop().expect("len checked");
                            match (first, second) {
                                (Object::String(a), Object::String(b)) => {
                                    id = Some([a, b]);
                                }
                                _ => {
                                    return Err(PdfError::InvalidTrailer(
                                        "/ID array entries must be PDF strings".into(),
                                    ));
                                }
                            }
                        }
                        _ => {
                            return Err(PdfError::InvalidTrailer(
                                "/ID must be an array of two PDF strings".into(),
                            ));
                        }
                    }
                }
            }
            _ => {}
        }
    }

    let size = size.ok_or_else(|| PdfError::InvalidTrailer("missing /Size entry".into()))?;
    Ok(Trailer {
        size,
        root,
        info,
        prev,
        id,
    })
}

fn looks_like_xref_stream(bytes: &[u8], offset: usize) -> bool {
    let pos = skip_horizontal_ws(bytes, offset);
    let Some((obj_tok, after_obj)) = read_token(bytes, pos) else {
        return false;
    };
    if parse_u32_token(obj_tok).is_none() {
        return false;
    }
    let pos = skip_ws_and_comments(bytes, after_obj);
    if pos == after_obj {
        return false;
    }
    let Some((gen_tok, after_gen)) = read_token(bytes, pos) else {
        return false;
    };
    if parse_u16_token(gen_tok).is_none() {
        return false;
    }
    let pos = skip_ws_and_comments(bytes, after_gen);
    if pos == after_gen || !starts_with_keyword(bytes, pos, b"obj") {
        return false;
    }
    let dict_pos = skip_ws_and_comments(bytes, pos + b"obj".len());
    let Ok((entries, _)) = scan_dict_entries(bytes, dict_pos) else {
        return false;
    };
    entries.iter().any(|(key, span)| {
        key.as_slice() == b"Type"
            && parse_name(bytes, skip_ws_and_comments(bytes, span.start)).is_ok_and(
                |(name, end)| skip_ws_and_comments(bytes, end) >= span.end && name == b"XRef",
            )
    })
}

fn rfind_subslice(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    if needle.is_empty() || needle.len() > haystack.len() {
        return None;
    }
    haystack
        .windows(needle.len())
        .rposition(|window| window == needle)
}
