use std::collections::BTreeMap;
use std::io::Write;

use crate::error::{PdfError, UnsupportedFeature};
use crate::object::{Dictionary, Object, ObjectRef, Stream, StreamData};
use crate::syntax;

/// Maximum byte offset representable in a classic 10-digit xref entry field.
///
/// Stored as `u64` (not `usize`) so the bound is enforced consistently on both
/// 64-bit native targets and 32-bit `wasm32-unknown-unknown`.
pub(crate) const MAX_CLASSIC_XREF_OFFSET: u64 = 9_999_999_999;

/// Pending replacement or newly allocated indirect object stored in `Document`.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct EditedObject {
    pub gen_num: u16,
    pub value: Object,
}

/// Prior revision metadata needed to emit an incremental trailer dictionary.
pub(crate) struct TrailerMetadata<'a> {
    pub prior_size: u32,
    pub prior_xref_offset: usize,
    pub root: Option<ObjectRef>,
    pub info: Option<ObjectRef>,
    pub id: Option<&'a [Vec<u8>; 2]>,
}

const UPPER_HEX: &[u8; 16] = b"0123456789ABCDEF";

/// Serialize pending edits as a deterministic classic incremental update appended to `source`.
pub(crate) fn write_incremental(
    source: &[u8],
    edits: &BTreeMap<u32, EditedObject>,
    trailer: &TrailerMetadata<'_>,
) -> Result<Vec<u8>, PdfError> {
    write_incremental_with_base_offset(source, edits, trailer, 0)
}

/// Internal entry point accepting a logical `base_offset` to test 10-digit xref overflow limits.
pub(crate) fn write_incremental_with_base_offset(
    source: &[u8],
    edits: &BTreeMap<u32, EditedObject>,
    trailer: &TrailerMetadata<'_>,
    base_offset: u64,
) -> Result<Vec<u8>, PdfError> {
    if edits.is_empty() {
        return Ok(source.to_vec());
    }

    let prior_xref_offset = u64::try_from(trailer.prior_xref_offset)
        .map_err(|_| PdfError::Serialization("prior xref offset overflows u64".into()))?;
    if prior_xref_offset > MAX_CLASSIC_XREF_OFFSET {
        return Err(PdfError::Serialization(format!(
            "prior xref offset {prior_xref_offset} exceeds classic 10-digit limit {MAX_CLASSIC_XREF_OFFSET}"
        )));
    }

    let mut out = Vec::with_capacity(source.len().saturating_add(256));
    out.extend_from_slice(source);

    if !matches!(out.last(), Some(b'\n' | b'\r')) {
        out.push(b'\n');
    }

    let mut written_entries: Vec<(u32, u64, u16)> = Vec::with_capacity(edits.len());
    for (&obj_num, edited) in edits {
        if obj_num == 0 {
            return Err(PdfError::Serialization(
                "object number 0 is reserved for the free-list head".into(),
            ));
        }
        if obj_num == u32::MAX {
            return Err(PdfError::Serialization(
                "object number u32::MAX exceeds maximum trailer /Size".into(),
            ));
        }

        let offset = checked_offset(base_offset, out.len())?;
        write!(out, "{obj_num} {} obj\n", edited.gen_num).expect("writing to Vec cannot fail");
        write_indirect_value(&mut out, source, &edited.value)?;
        out.extend_from_slice(b"\nendobj\n");
        written_entries.push((obj_num, offset, edited.gen_num));
    }

    let xref_offset = checked_offset(base_offset, out.len())?;
    out.extend_from_slice(b"xref\n");

    let mut run_start = 0;
    while run_start < written_entries.len() {
        let first_obj = written_entries[run_start].0;
        let mut run_end = run_start + 1;
        while run_end < written_entries.len()
            && written_entries[run_end].0 == written_entries[run_end - 1].0 + 1
        {
            run_end += 1;
        }
        let slice = &written_entries[run_start..run_end];
        writeln!(out, "{first_obj} {}", slice.len()).expect("writing to Vec cannot fail");
        for &(_, offset, gen_num) in slice {
            writeln!(out, "{offset:010} {gen_num:05} n ").expect("writing to Vec cannot fail");
        }
        run_start = run_end;
    }

    let max_obj = written_entries.last().map(|&(n, _, _)| n).unwrap_or(0);
    let min_needed = max_obj
        .checked_add(1)
        .ok_or_else(|| PdfError::Serialization("object number overflows trailer /Size".into()))?;
    let new_size = trailer.prior_size.max(min_needed);

    write!(out, "trailer\n<< /Size {new_size}").expect("writing to Vec cannot fail");
    if let Some(root) = trailer.root {
        write!(out, " /Root {} {} R", root.obj_num, root.gen_num)
            .expect("writing to Vec cannot fail");
    }
    if let Some(info) = trailer.info {
        write!(out, " /Info {} {} R", info.obj_num, info.gen_num)
            .expect("writing to Vec cannot fail");
    }
    if let Some([id1, id2]) = trailer.id {
        out.extend_from_slice(b" /ID [");
        write_hex_string(&mut out, id1);
        out.push(b' ');
        write_hex_string(&mut out, id2);
        out.push(b']');
    }
    writeln!(
        out,
        " /Prev {prior_xref_offset} >>\nstartxref\n{xref_offset}\n%%EOF"
    )
    .expect("writing to Vec cannot fail");

    Ok(out)
}

/// Metadata needed to emit a compact trailer dictionary (no `/Prev` chain).
pub(crate) struct CompactMetadata<'a> {
    pub header: crate::xref::PdfHeader,
    pub root: Option<ObjectRef>,
    pub info: Option<ObjectRef>,
    pub id: Option<&'a [Vec<u8>; 2]>,
}

/// Serialize every live object as a single fresh revision: one xref table, one trailer,
/// no `/Prev` chain. Unlike [`write_incremental`], the original bytes are not preserved as a
/// prefix, so a shrunk object can shrink the whole output.
///
/// `objects` must contain the current value (edited or original) for every object number
/// present in `live`, each paired with the generation to emit.
pub(crate) fn write_compact(
    source: &[u8],
    live: &[(u32, u16)],
    objects: &BTreeMap<u32, Object>,
    meta: &CompactMetadata<'_>,
) -> Result<Vec<u8>, PdfError> {
    let mut out = Vec::with_capacity(source.len());
    write!(
        out,
        "%PDF-{}.{}\n%\u{e2}\u{e3}\u{cf}\u{d3}\n",
        meta.header.major, meta.header.minor
    )
    .expect("writing to Vec cannot fail");

    let mut written_entries: Vec<(u32, u64, u16)> = Vec::with_capacity(live.len());
    for &(obj_num, gen_num) in live {
        let value = objects
            .get(&obj_num)
            .ok_or_else(|| PdfError::Serialization(format!("missing resolved object {obj_num}")))?;
        let offset = checked_offset(0, out.len())?;
        write!(out, "{obj_num} {gen_num} obj\n").expect("writing to Vec cannot fail");
        write_indirect_value(&mut out, source, value)?;
        out.extend_from_slice(b"\nendobj\n");
        written_entries.push((obj_num, offset, gen_num));
    }

    let xref_offset = checked_offset(0, out.len())?;
    out.extend_from_slice(b"xref\n");
    out.extend_from_slice(b"0 1\n0000000000 65535 f \n");

    let mut run_start = 0;
    while run_start < written_entries.len() {
        let first_obj = written_entries[run_start].0;
        let mut run_end = run_start + 1;
        while run_end < written_entries.len()
            && written_entries[run_end].0 == written_entries[run_end - 1].0 + 1
        {
            run_end += 1;
        }
        let slice = &written_entries[run_start..run_end];
        writeln!(out, "{first_obj} {}", slice.len()).expect("writing to Vec cannot fail");
        for &(_, offset, gen_num) in slice {
            writeln!(out, "{offset:010} {gen_num:05} n ").expect("writing to Vec cannot fail");
        }
        run_start = run_end;
    }

    let max_obj = written_entries.last().map(|&(n, _, _)| n).unwrap_or(0);
    let size = max_obj
        .checked_add(1)
        .ok_or_else(|| PdfError::Serialization("object number overflows trailer /Size".into()))?;

    write!(out, "trailer\n<< /Size {size}").expect("writing to Vec cannot fail");
    if let Some(root) = meta.root {
        write!(out, " /Root {} {} R", root.obj_num, root.gen_num)
            .expect("writing to Vec cannot fail");
    }
    if let Some(info) = meta.info {
        write!(out, " /Info {} {} R", info.obj_num, info.gen_num)
            .expect("writing to Vec cannot fail");
    }
    if let Some([id1, id2]) = meta.id {
        out.extend_from_slice(b" /ID [");
        write_hex_string(&mut out, id1);
        out.push(b' ');
        write_hex_string(&mut out, id2);
        out.push(b']');
    }
    writeln!(out, " >>\nstartxref\n{xref_offset}\n%%EOF").expect("writing to Vec cannot fail");

    Ok(out)
}

fn checked_offset(base_offset: u64, buf_len: usize) -> Result<u64, PdfError> {
    let len_u64 = u64::try_from(buf_len)
        .map_err(|_| PdfError::Serialization("output buffer length overflows u64".into()))?;
    let offset = base_offset
        .checked_add(len_u64)
        .ok_or_else(|| PdfError::Serialization("xref offset overflows u64".into()))?;
    if offset > MAX_CLASSIC_XREF_OFFSET {
        return Err(PdfError::Serialization(format!(
            "xref offset {offset} exceeds classic 10-digit limit {MAX_CLASSIC_XREF_OFFSET}"
        )));
    }
    Ok(offset)
}

fn write_indirect_value(out: &mut Vec<u8>, source: &[u8], value: &Object) -> Result<(), PdfError> {
    match value {
        Object::Stream(stream) => write_stream(out, source, stream),
        other => write_direct_value(out, other, 0),
    }
}

fn write_direct_value(out: &mut Vec<u8>, value: &Object, depth: usize) -> Result<(), PdfError> {
    match value {
        Object::Null => out.extend_from_slice(b"null"),
        Object::Bool(true) => out.extend_from_slice(b"true"),
        Object::Bool(false) => out.extend_from_slice(b"false"),
        Object::Integer(n) => {
            write!(out, "{n}").expect("writing to Vec cannot fail");
        }
        Object::Real(v) => write_real(out, *v)?,
        Object::Name(name) => write_name(out, name)?,
        Object::String(bytes) => write_string(out, bytes),
        Object::Array(items) => {
            if depth >= syntax::MAX_NESTING_DEPTH {
                return Err(PdfError::Serialization(
                    "maximum PDF nesting depth exceeded".into(),
                ));
            }
            out.push(b'[');
            for (idx, item) in items.iter().enumerate() {
                if idx > 0 {
                    out.push(b' ');
                }
                write_direct_value(out, item, depth + 1)?;
            }
            out.push(b']');
        }
        Object::Dictionary(dict) => write_dictionary(out, dict, depth)?,
        Object::Reference(r) => {
            write!(out, "{} {} R", r.obj_num, r.gen_num).expect("writing to Vec cannot fail");
        }
        Object::Stream(_) => {
            return Err(PdfError::Serialization(
                "stream objects must be indirect and cannot appear inside arrays or dictionaries"
                    .into(),
            ));
        }
    }
    Ok(())
}

fn write_real(out: &mut Vec<u8>, value: f64) -> Result<(), PdfError> {
    if !value.is_finite() {
        return Err(PdfError::Serialization(
            "cannot serialize non-finite real number".into(),
        ));
    }
    if value == 0.0 {
        out.extend_from_slice(b"0.0");
        return Ok(());
    }
    let mut formatted = format!("{value}");
    if !formatted.contains('.') {
        formatted.push_str(".0");
    }
    if !formatted
        .bytes()
        .all(|b| b.is_ascii_digit() || b == b'-' || b == b'.')
    {
        return Err(PdfError::Serialization(format!(
            "real number '{formatted}' is not representable in PDF decimal syntax"
        )));
    }
    out.extend_from_slice(formatted.as_bytes());
    Ok(())
}

fn write_name(out: &mut Vec<u8>, name: &[u8]) -> Result<(), PdfError> {
    if name.contains(&0) {
        return Err(PdfError::Serialization(
            "PDF name cannot contain null byte 0x00".into(),
        ));
    }
    out.push(b'/');
    for &b in name {
        if (0x21..=0x7E).contains(&b) && b != b'#' && !syntax::is_delimiter(b) {
            out.push(b);
        } else {
            out.push(b'#');
            out.push(UPPER_HEX[(b >> 4) as usize]);
            out.push(UPPER_HEX[(b & 0x0F) as usize]);
        }
    }
    Ok(())
}

fn write_string(out: &mut Vec<u8>, bytes: &[u8]) {
    let is_printable_literal = bytes
        .iter()
        .all(|&b| (0x20..=0x7E).contains(&b) || matches!(b, b'\n' | b'\r' | b'\t' | 0x08 | 0x0C));
    if is_printable_literal {
        out.push(b'(');
        for &b in bytes {
            match b {
                b'\\' => out.extend_from_slice(br"\\"),
                b'(' => out.extend_from_slice(br"\("),
                b')' => out.extend_from_slice(br"\)"),
                b'\n' => out.extend_from_slice(br"\n"),
                b'\r' => out.extend_from_slice(br"\r"),
                b'\t' => out.extend_from_slice(br"\t"),
                0x08 => out.extend_from_slice(br"\b"),
                0x0C => out.extend_from_slice(br"\f"),
                other => out.push(other),
            }
        }
        out.push(b')');
    } else {
        write_hex_string(out, bytes);
    }
}

fn write_hex_string(out: &mut Vec<u8>, bytes: &[u8]) {
    out.push(b'<');
    for &b in bytes {
        out.push(UPPER_HEX[(b >> 4) as usize]);
        out.push(UPPER_HEX[(b & 0x0F) as usize]);
    }
    out.push(b'>');
}

fn write_dictionary(out: &mut Vec<u8>, dict: &Dictionary, depth: usize) -> Result<(), PdfError> {
    if depth >= syntax::MAX_NESTING_DEPTH {
        return Err(PdfError::Serialization(
            "maximum PDF nesting depth exceeded".into(),
        ));
    }
    if dict.is_empty() {
        out.extend_from_slice(b"<< >>");
        return Ok(());
    }
    out.extend_from_slice(b"<<");
    for (key, value) in dict {
        out.push(b' ');
        write_name(out, key)?;
        out.push(b' ');
        write_direct_value(out, value, depth + 1)?;
    }
    out.extend_from_slice(b" >>");
    Ok(())
}

fn write_stream(out: &mut Vec<u8>, source: &[u8], stream: &Stream) -> Result<(), PdfError> {
    match stream.dict.get(b"Type".as_slice()) {
        Some(Object::Name(name)) if name.as_slice() == b"ObjStm" => {
            return Err(PdfError::Unsupported(UnsupportedFeature::ObjectStream));
        }
        Some(Object::Name(name)) if name.as_slice() == b"XRef" => {
            return Err(PdfError::Unsupported(UnsupportedFeature::XrefStream));
        }
        _ => {}
    }

    match stream.dict.get(b"Length".as_slice()) {
        None | Some(Object::Reference(_)) => {}
        Some(Object::Integer(n)) if *n >= 0 => {}
        Some(Object::Integer(_)) => {
            return Err(PdfError::Serialization(
                "stream /Length must be non-negative".into(),
            ));
        }
        Some(_) => {
            return Err(PdfError::Serialization(
                "stream /Length must be a non-negative integer or indirect reference".into(),
            ));
        }
    }

    let payload = match &stream.data {
        StreamData::Owned(bytes) => bytes.as_slice(),
        StreamData::SourceRange(range) => {
            if range.start > range.end || range.end > source.len() {
                return Err(PdfError::Serialization(format!(
                    "stream source range {}..{} is out of bounds for document length {}",
                    range.start,
                    range.end,
                    source.len()
                )));
            }
            &source[range.clone()]
        }
    };

    let payload_len = i64::try_from(payload.len())
        .map_err(|_| PdfError::Serialization("stream payload length overflows i64".into()))?;
    let mut emitted_dict = stream.dict.clone();
    emitted_dict.insert(b"Length".to_vec(), Object::Integer(payload_len));

    write_dictionary(out, &emitted_dict, 0)?;
    out.extend_from_slice(b"\nstream\n");
    out.extend_from_slice(payload);
    out.extend_from_slice(b"\nendstream");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_edits() -> BTreeMap<u32, EditedObject> {
        let mut edits = BTreeMap::new();
        edits.insert(
            1,
            EditedObject {
                gen_num: 0,
                value: Object::Integer(42),
            },
        );
        edits
    }

    fn sample_trailer() -> TrailerMetadata<'static> {
        TrailerMetadata {
            prior_size: 2,
            prior_xref_offset: 10,
            root: Some(ObjectRef::new(1, 0)),
            info: None,
            id: None,
        }
    }

    #[test]
    fn checked_offset_enforces_ten_digit_boundary() {
        assert_eq!(
            checked_offset(MAX_CLASSIC_XREF_OFFSET, 0),
            Ok(MAX_CLASSIC_XREF_OFFSET)
        );
        assert_eq!(
            checked_offset(MAX_CLASSIC_XREF_OFFSET - 5, 5),
            Ok(MAX_CLASSIC_XREF_OFFSET)
        );
        assert!(matches!(
            checked_offset(MAX_CLASSIC_XREF_OFFSET, 1),
            Err(PdfError::Serialization(msg)) if msg.contains("10-digit limit")
        ));
        assert!(matches!(
            checked_offset(u64::MAX, 1),
            Err(PdfError::Serialization(msg)) if msg.contains("overflows u64")
        ));
    }

    #[test]
    fn write_incremental_rejects_object_offset_over_ten_digits() {
        let source = b"%PDF-1.4\n";
        let edits = sample_edits();
        let trailer = sample_trailer();
        let base_offset = MAX_CLASSIC_XREF_OFFSET - (source.len() as u64) + 1;
        let err = write_incremental_with_base_offset(source, &edits, &trailer, base_offset)
            .expect_err("expected object offset overflow error");
        assert!(matches!(
            err,
            PdfError::Serialization(msg) if msg.contains("10-digit limit")
        ));
    }

    #[test]
    fn write_incremental_rejects_xref_offset_over_ten_digits() {
        let source = b"%PDF-1.4\n";
        let edits = sample_edits();
        let trailer = sample_trailer();
        // Object 1 starts at exactly MAX_CLASSIC_XREF_OFFSET (valid),
        // but writing its body pushes xref_offset past the 10-digit limit.
        let base_offset = MAX_CLASSIC_XREF_OFFSET - (source.len() as u64);
        let err = write_incremental_with_base_offset(source, &edits, &trailer, base_offset)
            .expect_err("expected xref offset overflow error");
        assert!(matches!(
            err,
            PdfError::Serialization(msg) if msg.contains("10-digit limit")
        ));
    }
}
