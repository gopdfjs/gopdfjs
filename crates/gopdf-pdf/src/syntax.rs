use std::ops::Range;

use crate::object::ObjectRef;

/// Maximum nesting depth when scanning arrays and dictionaries.
pub(crate) const MAX_NESTING_DEPTH: usize = 64;

/// PDF 1.7 Table 1 whitespace bytes.
#[inline]
pub(crate) fn is_whitespace(b: u8) -> bool {
    matches!(b, b'\0' | b'\t' | b'\n' | 0x0C | b'\r' | b' ')
}

/// PDF 1.7 Table 2 delimiter bytes.
#[inline]
pub(crate) fn is_delimiter(b: u8) -> bool {
    matches!(
        b,
        b'(' | b')' | b'<' | b'>' | b'[' | b']' | b'{' | b'}' | b'/' | b'%'
    )
}

/// Regular (non-whitespace, non-delimiter) byte.
#[inline]
pub(crate) fn is_regular(b: u8) -> bool {
    !is_whitespace(b) && !is_delimiter(b)
}

/// Skip PDF whitespace and `% ... <EOL>` comments.
pub(crate) fn skip_ws_and_comments(bytes: &[u8], mut pos: usize) -> usize {
    while pos < bytes.len() {
        let b = bytes[pos];
        if is_whitespace(b) {
            pos += 1;
        } else if b == b'%' {
            pos += 1;
            while pos < bytes.len() && bytes[pos] != b'\n' && bytes[pos] != b'\r' {
                pos += 1;
            }
        } else {
            break;
        }
    }
    pos
}

/// Skip trailing PDF whitespace and comments at the end of a slice, returning the trimmed subslice.
pub(crate) fn trim_ws_and_comments(bytes: &[u8]) -> &[u8] {
    let start = skip_ws_and_comments(bytes, 0);
    let mut end = bytes.len();
    while end > start && is_whitespace(bytes[end - 1]) {
        end -= 1;
    }
    &bytes[start..end]
}

/// Skip ASCII spaces and tabs.
pub(crate) fn skip_horizontal_ws(bytes: &[u8], mut pos: usize) -> usize {
    while pos < bytes.len() && matches!(bytes[pos], b' ' | b'\t') {
        pos += 1;
    }
    pos
}

/// Consume a single PDF end-of-line marker (`\r\n`, `\n`, or `\r`).
pub(crate) fn consume_eol(bytes: &[u8], pos: usize) -> Option<usize> {
    if pos >= bytes.len() {
        return None;
    }
    match bytes[pos] {
        b'\r' => {
            if bytes.get(pos + 1) == Some(&b'\n') {
                Some(pos + 2)
            } else {
                Some(pos + 1)
            }
        }
        b'\n' => Some(pos + 1),
        _ => None,
    }
}

/// Consume a stream-start EOL (`\r\n` or `\n` per PDF 1.7 §7.3.8.1).
pub(crate) fn consume_stream_eol(bytes: &[u8], pos: usize) -> Option<usize> {
    if bytes.get(pos) == Some(&b'\r') && bytes.get(pos + 1) == Some(&b'\n') {
        Some(pos + 2)
    } else if bytes.get(pos) == Some(&b'\n') {
        Some(pos + 1)
    } else {
        None
    }
}

/// Read a contiguous sequence of regular bytes starting at `pos`.
pub(crate) fn read_token(bytes: &[u8], pos: usize) -> Option<(&[u8], usize)> {
    let mut end = pos;
    while end < bytes.len() && is_regular(bytes[end]) {
        end += 1;
    }
    if end == pos {
        None
    } else {
        Some((&bytes[pos..end], end))
    }
}

/// Read a PDF name starting with `/`, returning the bytes after `/` and the next offset.
pub(crate) fn read_name(bytes: &[u8], pos: usize) -> Result<(&[u8], usize), String> {
    if bytes.get(pos) != Some(&b'/') {
        return Err("expected '/' name prefix".into());
    }
    let start = pos + 1;
    let mut end = start;
    while end < bytes.len() && is_regular(bytes[end]) {
        end += 1;
    }
    Ok((&bytes[start..end], end))
}

/// True if `bytes[pos..]` matches `keyword` and is bounded by EOF, whitespace, or a delimiter.
pub(crate) fn starts_with_keyword(bytes: &[u8], pos: usize, keyword: &[u8]) -> bool {
    let Some(end) = pos.checked_add(keyword.len()) else {
        return false;
    };
    if end > bytes.len() || &bytes[pos..end] != keyword {
        return false;
    }
    match bytes.get(end) {
        None => true,
        Some(&b) => is_whitespace(b) || is_delimiter(b),
    }
}

pub(crate) fn parse_u32_token(token: &[u8]) -> Option<u32> {
    if token.is_empty() || !token.iter().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let mut value: u32 = 0;
    for &b in token {
        value = value.checked_mul(10)?.checked_add(u32::from(b - b'0'))?;
    }
    Some(value)
}

pub(crate) fn parse_u16_token(token: &[u8]) -> Option<u16> {
    if token.is_empty() || !token.iter().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let mut value: u16 = 0;
    for &b in token {
        value = value.checked_mul(10)?.checked_add(u16::from(b - b'0'))?;
    }
    Some(value)
}

pub(crate) fn parse_usize_token(token: &[u8]) -> Option<usize> {
    if token.is_empty() || !token.iter().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let mut value: usize = 0;
    for &b in token {
        value = value.checked_mul(10)?.checked_add(usize::from(b - b'0'))?;
    }
    Some(value)
}

/// True if `token` is a valid PDF integer or real number.
fn is_pdf_number(token: &[u8]) -> bool {
    if token.is_empty() {
        return false;
    }
    let rest = match token[0] {
        b'+' | b'-' => &token[1..],
        _ => token,
    };
    if rest.is_empty() {
        return false;
    }
    let mut saw_digit = false;
    let mut saw_dot = false;
    for &b in rest {
        if b.is_ascii_digit() {
            saw_digit = true;
        } else if b == b'.' && !saw_dot {
            saw_dot = true;
        } else {
            return false;
        }
    }
    saw_digit
}

/// Parse an entire slice (after trimming surrounding whitespace/comments) as `<u32> <u16> R`.
pub(crate) fn parse_indirect_ref(bytes: &[u8]) -> Option<ObjectRef> {
    let pos = skip_ws_and_comments(bytes, 0);
    let (obj_tok, pos) = read_token(bytes, pos)?;
    let obj_num = parse_u32_token(obj_tok)?;
    let pos = skip_ws_and_comments(bytes, pos);
    let (gen_tok, pos) = read_token(bytes, pos)?;
    let gen_num = parse_u16_token(gen_tok)?;
    let pos = skip_ws_and_comments(bytes, pos);
    let (r_tok, pos) = read_token(bytes, pos)?;
    if r_tok != b"R" {
        return None;
    }
    let pos = skip_ws_and_comments(bytes, pos);
    if pos != bytes.len() {
        return None;
    }
    Some(ObjectRef::new(obj_num, gen_num))
}

/// Skip a literal string `(...)`, handling backslash escapes and nested parentheses.
fn skip_literal_string(bytes: &[u8], pos: usize) -> Result<usize, String> {
    if bytes.get(pos) != Some(&b'(') {
        return Err("expected '('".into());
    }
    let mut i = pos + 1;
    let mut depth: usize = 1;
    while i < bytes.len() {
        match bytes[i] {
            b'\\' => {
                i += 1;
                if i >= bytes.len() {
                    return Err("unterminated escape in literal string".into());
                }
                // Handle CRLF line continuation as a single escaped newline.
                if bytes[i] == b'\r' && bytes.get(i + 1) == Some(&b'\n') {
                    i += 2;
                } else {
                    i += 1;
                }
            }
            b'(' => {
                depth += 1;
                i += 1;
            }
            b')' => {
                depth -= 1;
                i += 1;
                if depth == 0 {
                    return Ok(i);
                }
            }
            _ => i += 1,
        }
    }
    Err("unterminated literal string".into())
}

/// Skip a hex string `<...>`, validating ASCII hex digits and PDF whitespace.
fn skip_hex_string(bytes: &[u8], pos: usize) -> Result<usize, String> {
    if bytes.get(pos) != Some(&b'<') {
        return Err("expected '<'".into());
    }
    let mut i = pos + 1;
    while i < bytes.len() {
        let b = bytes[i];
        if b == b'>' {
            return Ok(i + 1);
        }
        if b.is_ascii_hexdigit() || is_whitespace(b) {
            i += 1;
        } else {
            return Err(format!("invalid byte 0x{b:02x} in hex string"));
        }
    }
    Err("unterminated hex string".into())
}

/// Skip a PDF array `[...]`.
fn skip_array(bytes: &[u8], pos: usize, depth: usize) -> Result<usize, String> {
    if depth >= MAX_NESTING_DEPTH {
        return Err("maximum PDF nesting depth exceeded".into());
    }
    if bytes.get(pos) != Some(&b'[') {
        return Err("expected '['".into());
    }
    let mut i = pos + 1;
    loop {
        i = skip_ws_and_comments(bytes, i);
        if i >= bytes.len() {
            return Err("unterminated array".into());
        }
        if bytes[i] == b']' {
            return Ok(i + 1);
        }
        i = skip_pdf_value(bytes, i, depth + 1)?;
    }
}

/// Scan a PDF dictionary `<< ... >>`, returning `(key, value_span)` pairs and the offset after `>>`.
pub(crate) fn scan_dict_entries(
    bytes: &[u8],
    pos: usize,
) -> Result<(Vec<(&[u8], Range<usize>)>, usize), String> {
    scan_dict_entries_depth(bytes, pos, 0)
}

fn scan_dict_entries_depth(
    bytes: &[u8],
    pos: usize,
    depth: usize,
) -> Result<(Vec<(&[u8], Range<usize>)>, usize), String> {
    if depth >= MAX_NESTING_DEPTH {
        return Err("maximum PDF nesting depth exceeded".into());
    }
    if bytes.get(pos) != Some(&b'<') || bytes.get(pos + 1) != Some(&b'<') {
        return Err("expected '<<' dictionary start".into());
    }
    let mut i = pos + 2;
    let mut entries = Vec::new();
    loop {
        i = skip_ws_and_comments(bytes, i);
        if i >= bytes.len() {
            return Err("unterminated dictionary".into());
        }
        if bytes[i] == b'>' {
            if bytes.get(i + 1) == Some(&b'>') {
                return Ok((entries, i + 2));
            }
            return Err("expected '>>' dictionary end".into());
        }
        let (key, after_key) = read_name(bytes, i)?;
        let val_start = skip_ws_and_comments(bytes, after_key);
        if val_start >= bytes.len() {
            return Err("missing dictionary value before EOF".into());
        }
        let val_end = skip_pdf_value(bytes, val_start, depth + 1)?;
        entries.push((key, val_start..val_end));
        i = val_end;
    }
}

/// Skip a single PDF syntactic value starting at `pos` (without building a full AST).
pub(crate) fn skip_pdf_value(bytes: &[u8], pos: usize, depth: usize) -> Result<usize, String> {
    if depth >= MAX_NESTING_DEPTH {
        return Err("maximum PDF nesting depth exceeded".into());
    }
    let pos = skip_ws_and_comments(bytes, pos);
    let Some(&b) = bytes.get(pos) else {
        return Err("unexpected EOF while reading PDF value".into());
    };
    match b {
        b'(' => skip_literal_string(bytes, pos),
        b'<' => {
            if bytes.get(pos + 1) == Some(&b'<') {
                let (_, end) = scan_dict_entries_depth(bytes, pos, depth)?;
                Ok(end)
            } else {
                skip_hex_string(bytes, pos)
            }
        }
        b'[' => skip_array(bytes, pos, depth),
        b'/' => {
            let (_, end) = read_name(bytes, pos)?;
            Ok(end)
        }
        b')' | b'>' | b']' | b'{' | b'}' => Err(format!("unexpected delimiter '{}'", b as char)),
        _ => {
            let (tok, end) = read_token(bytes, pos).ok_or("expected PDF value token")?;
            if matches!(tok, b"true" | b"false" | b"null") {
                return Ok(end);
            }
            if is_pdf_number(tok) {
                // Consume `<u32> <u16> R` as a single indirect reference value when present.
                if parse_u32_token(tok).is_some() {
                    let after_first = skip_ws_and_comments(bytes, end);
                    if let Some((gen_tok, after_gen)) = read_token(bytes, after_first) {
                        if parse_u16_token(gen_tok).is_some() {
                            let before_r = skip_ws_and_comments(bytes, after_gen);
                            if starts_with_keyword(bytes, before_r, b"R") {
                                return Ok(before_r + 1);
                            }
                        }
                    }
                }
                return Ok(end);
            }
            Err(format!(
                "unexpected token '{}'",
                String::from_utf8_lossy(tok)
            ))
        }
    }
}
