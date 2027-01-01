use flate2::{write::ZlibEncoder, Compression};
use std::io::Write;

mod image_reencode;
mod quality;

pub use quality::Quality;

/// Compression preset → flate2 level mapping.
fn compression_level(level: &str) -> Compression {
    match level {
        "extreme" => Compression::best(),
        "low" => Compression::fast(),
        _ => Compression::default(), // "recommended"
    }
}

/// Re-compress all FlateDecode streams found in the raw PDF bytes.
///
/// Strategy:
///   1. Scan for FlateDecode stream markers in the raw bytes.
///   2. Inflate each stream back to raw bytes.
///   3. Re-deflate at the target compression level.
///   4. Splice the re-compressed stream back into the output buffer.
///
/// This is a byte-level operation — it does not parse the full PDF object graph,
/// which keeps the implementation simple and allocation-predictable.
///
/// `on_progress` receives **0.0** at start, monotonic values in
/// `(0, 1)` based on scan offset, and **1.0** before success return — never silent when the host
/// wires a JS callback (see Worker + `reportProgress`).
pub fn compress_pdf<F: FnMut(f32)>(
    bytes: &[u8],
    level: &str,
    on_progress: F,
) -> Result<Vec<u8>, String> {
    compress_pdf_with_quality(bytes, level, None, on_progress)
}

/// [`compress_pdf`] plus RFC 0008 Phase 2 lossy image XObject re-encode.
///
/// `quality`: `None` preserves exact Phase 1 behavior (output and progress
/// callback timing are unchanged from `compress_pdf`) — Phase 2 never runs.
/// `Some(q)` with `q` outside `1..=100` returns a typed error **before** the
/// Phase 1 byte scan or any document parsing begins, per RFC 0008 §4 ("Invalid
/// quality values return a typed error before any PDF mutation"). On a valid
/// quality, Phase 2 runs first — parsing the input via `gopdf-pdf`, re-encoding
/// supported JPEG image XObjects, and writing an incremental update — then
/// Phase 1's stream recompression runs on that result exactly as it would on
/// any other input.
///
/// If the input cannot be parsed as a PDF object graph at all (`gopdf-pdf`
/// parse failure), Phase 2 is skipped and Phase 1 still runs on the original
/// bytes — malformed-but-byte-scannable input keeps working as it did before
/// Phase 2 existed.
pub fn compress_pdf_with_quality<F: FnMut(f32)>(
    bytes: &[u8],
    level: &str,
    quality: Option<u8>,
    mut on_progress: F,
) -> Result<Vec<u8>, String> {
    let quality = quality.map(Quality::new).transpose()?;

    let phase2_input: std::borrow::Cow<[u8]> = match quality {
        None => std::borrow::Cow::Borrowed(bytes),
        Some(quality) => match gopdf_pdf::Document::parse(bytes) {
            Ok(mut doc) => {
                image_reencode::reencode_images(&mut doc, quality).map_err(|e| e.to_string())?;
                if doc.has_edits() {
                    std::borrow::Cow::Owned(doc.write_incremental().map_err(|e| e.to_string())?)
                } else {
                    std::borrow::Cow::Borrowed(bytes)
                }
            }
            // Not parseable as a PDF object graph — Phase 1's byte scan doesn't
            // need a valid object graph, so fall back to it on the original bytes.
            Err(_) => std::borrow::Cow::Borrowed(bytes),
        },
    };

    compress_pdf_phase1(&phase2_input, level, &mut on_progress)
}

fn compress_pdf_phase1<F: FnMut(f32)>(
    bytes: &[u8],
    level: &str,
    on_progress: &mut F,
) -> Result<Vec<u8>, String> {
    let compression = compression_level(level);
    let len = bytes.len().max(1) as f32;

    let mut report = |cursor: usize| {
        on_progress((cursor as f32 / len).clamp(0.0, 1.0));
    };

    report(0);

    // Locate every real `stream` keyword (not the `stream` inside `endstream`) and `endstream`.
    // Read only from `bytes` — no full-buffer clone (important for 200MB+ inputs).
    let mut i = 0;
    let mut result: Vec<u8> = Vec::with_capacity(bytes.len());

    while i < bytes.len() {
        if let Some(stream_start) = find_stream_start(bytes, i) {
            let header_end = stream_start.end;
            result.extend_from_slice(&bytes[i..header_end]);

            let rest = &bytes[header_end..];
            if let Some(end_offset) = find_bytes(rest, b"endstream") {
                let raw_stream = &rest[..end_offset];

                match inflate_stream(raw_stream) {
                    Ok(inflated) => {
                        let recompressed = deflate_stream(&inflated, compression)?;
                        result.extend_from_slice(&recompressed);
                    }
                    Err(_) => {
                        // Not a deflated stream (e.g. raw image data) — pass through unchanged
                        result.extend_from_slice(raw_stream);
                    }
                }

                i = header_end + end_offset;
                report(i);
            } else {
                result.extend_from_slice(&bytes[i..]);
                on_progress(1.0);
                return Ok(result);
            }
        } else {
            result.extend_from_slice(&bytes[i..]);
            break;
        }
    }

    on_progress(1.0);
    Ok(result)
}

// ── Helpers ───────────────────────────────────────────────────────────────────

struct StreamBounds {
    /// Byte offset of the first byte AFTER the "stream\n" or "stream\r\n" marker.
    end: usize,
}

/// Find the next `stream\n` / `stream\r\n` keyword, skipping the substring **`stream` inside
/// `endstream`**, which would otherwise be a false positive.
fn find_stream_start(bytes: &[u8], from: usize) -> Option<StreamBounds> {
    let marker_lf = b"stream\n";
    let marker_crlf = b"stream\r\n";
    let slice = &bytes[from..];
    let mut offset = 0usize;

    while offset < slice.len() {
        let rel_crlf = find_bytes(&slice[offset..], marker_crlf).map(|p| offset + p);
        let rel_lf = find_bytes(&slice[offset..], marker_lf).map(|p| offset + p);

        let (rel_pos, mlen) = match (rel_crlf, rel_lf) {
            (Some(a), Some(b)) if a < b => (a, marker_crlf.len()),
            (Some(a), Some(b)) if b < a => (b, marker_lf.len()),
            (Some(a), Some(_b)) => (a, marker_crlf.len()),
            (Some(a), None) => (a, marker_crlf.len()),
            (None, Some(b)) => (b, marker_lf.len()),
            (None, None) => return None,
        };

        let abs_stream = from + rel_pos;
        if abs_stream >= 3 && bytes[abs_stream - 3..abs_stream] == *b"end" {
            offset = rel_pos + 1;
            continue;
        }

        return Some(StreamBounds {
            end: abs_stream + mlen,
        });
    }

    None
}

fn find_bytes(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    if needle.is_empty() || haystack.len() < needle.len() {
        return None;
    }
    haystack.windows(needle.len()).position(|w| w == needle)
}

fn inflate_stream(data: &[u8]) -> Result<Vec<u8>, String> {
    use flate2::read::ZlibDecoder;
    use std::io::Read;

    let mut decoder = ZlibDecoder::new(data);
    let mut out = Vec::new();
    decoder
        .read_to_end(&mut out)
        .map_err(|e| format!("inflate error: {e}"))?;
    Ok(out)
}

fn deflate_stream(data: &[u8], level: Compression) -> Result<Vec<u8>, String> {
    let mut encoder = ZlibEncoder::new(Vec::new(), level);
    encoder
        .write_all(data)
        .map_err(|e| format!("deflate write error: {e}"))?;
    encoder
        .finish()
        .map_err(|e| format!("deflate finish error: {e}"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use flate2::read::ZlibDecoder;
    use std::io::{Read, Write};

    fn zlib_payload(data: &[u8]) -> Vec<u8> {
        let mut enc = ZlibEncoder::new(Vec::new(), Compression::default());
        enc.write_all(data).unwrap();
        enc.finish().unwrap()
    }

    fn inflate(z: &[u8]) -> Vec<u8> {
        let mut d = ZlibDecoder::new(z);
        let mut out = Vec::new();
        d.read_to_end(&mut out).unwrap();
        out
    }

    /// 构造最小 `stream`…`endstream` 片段，中间为合法 zlib 包。
    fn pdf_with_zlib_stream(stream_header: &[u8], payload: &[u8], tail: &[u8]) -> Vec<u8> {
        let mut pdf = Vec::new();
        pdf.extend_from_slice(b"%PDF-1.4\n");
        pdf.extend_from_slice(stream_header);
        pdf.extend_from_slice(&zlib_payload(payload));
        pdf.extend_from_slice(b"\nendstream\n");
        pdf.extend_from_slice(tail);
        pdf
    }

    #[test]
    fn no_stream_marker_copies_input() {
        let pdf = b"%PDF-1.4\n% small doc without streams\n%%EOF\n";
        let out = compress_pdf(pdf, "recommended", |_| {}).unwrap();
        assert_eq!(out.as_slice(), pdf.as_slice());
    }

    #[test]
    fn zlib_stream_preserves_inflated_payload_after_roundtrip() {
        let payload: Vec<u8> = "The quick brown fox jumps over the lazy dog. "
            .repeat(8)
            .into_bytes();
        let pdf = pdf_with_zlib_stream(b"stream\n", &payload, b"%%EOF\n");
        for level in ["low", "recommended", "extreme"] {
            let out = compress_pdf(&pdf, level, |_| {}).unwrap();
            let start = find_bytes(&out, b"stream\n").expect("stream") + b"stream\n".len();
            let rel = find_bytes(&out[start..], b"endstream").expect("endstream");
            let body = &out[start..start + rel];
            let round = inflate(body);
            assert_eq!(
                round, payload,
                "inflated stream body should match original payload (level={level})"
            );
        }
    }

    #[test]
    fn non_zlib_body_passes_through_unchanged() {
        let mut pdf = Vec::new();
        pdf.extend_from_slice(b"%PDF-1.4\nstream\n");
        pdf.extend_from_slice(b"plain-bytes-not-zlib");
        pdf.extend_from_slice(b"\nendstream\n%%EOF\n");
        let out = compress_pdf(&pdf, "recommended", |_| {}).unwrap();
        assert_eq!(out.as_slice(), pdf.as_slice());
    }

    #[test]
    fn progress_reports_zero_and_one_and_monotonic() {
        let pdf = pdf_with_zlib_stream(b"stream\n", b"hello", b"%%EOF\n");
        let mut samples: Vec<f32> = Vec::new();
        compress_pdf(&pdf, "recommended", |p| samples.push(p)).unwrap();
        assert_eq!(samples.first().copied(), Some(0.0));
        assert_eq!(samples.last().copied(), Some(1.0));
        for w in samples.windows(2) {
            assert!(
                w[1] + f32::EPSILON >= w[0],
                "progress should be non-decreasing: {:?}",
                samples
            );
        }
    }

    #[test]
    fn stream_crlf_marker_supported() {
        let payload = b"x".repeat(64);
        let pdf = pdf_with_zlib_stream(b"stream\r\n", &payload, b"%%EOF\n");
        let out = compress_pdf(&pdf, "recommended", |_| {}).unwrap();
        let hdr = find_bytes(&out, b"stream\r\n")
            .map(|p| (p, b"stream\r\n".len()))
            .or_else(|| find_bytes(&out, b"stream\n").map(|p| (p, b"stream\n".len())))
            .expect("stream keyword with EOL");
        let pos = hdr.0 + hdr.1;
        let rel = find_bytes(&out[pos..], b"endstream").unwrap();
        assert_eq!(inflate(&out[pos..pos + rel]), payload);
    }

    // ── RFC 0008 Phase 2 — `compress_pdf_with_quality` ────────────────────────

    #[test]
    fn quality_none_matches_compress_pdf_output_and_progress_exactly() {
        let payload: Vec<u8> = "quality=None must be identical to Phase 1".repeat(4).into_bytes();
        let pdf = pdf_with_zlib_stream(b"stream\n", &payload, b"%%EOF\n");

        let mut phase1_samples = Vec::new();
        let phase1_out = compress_pdf(&pdf, "recommended", |p| phase1_samples.push(p)).unwrap();

        let mut quality_none_samples = Vec::new();
        let quality_none_out =
            compress_pdf_with_quality(&pdf, "recommended", None, |p| quality_none_samples.push(p))
                .unwrap();

        assert_eq!(phase1_out, quality_none_out);
        assert_eq!(phase1_samples, quality_none_samples);
    }

    #[test]
    fn quality_zero_is_rejected_before_any_mutation() {
        let pdf = pdf_with_zlib_stream(b"stream\n", b"hello", b"%%EOF\n");
        let mut progress_calls = 0;
        let err = compress_pdf_with_quality(&pdf, "recommended", Some(0), |_| {
            progress_calls += 1;
        })
        .unwrap_err();

        assert!(err.contains("quality"), "error should mention quality: {err}");
        assert_eq!(
            progress_calls, 0,
            "no progress callback before quality validation fails"
        );
    }

    #[test]
    fn quality_101_is_rejected() {
        let pdf = pdf_with_zlib_stream(b"stream\n", b"hello", b"%%EOF\n");
        assert!(compress_pdf_with_quality(&pdf, "recommended", Some(101), |_| {})
            .unwrap_err()
            .contains("quality"));
    }

    #[test]
    fn unparseable_object_graph_falls_back_to_phase1_with_quality_set() {
        // This module's own byte-scan fixtures have no valid xref table, so
        // `gopdf_pdf::Document::parse` rejects them — Phase 2 must not error out
        // on that; it should fall back to running Phase 1 on the original bytes,
        // exactly as if quality had been None.
        let payload = b"quality set but object graph is unparseable".repeat(2);
        let pdf = pdf_with_zlib_stream(b"stream\n", &payload, b"%%EOF\n");

        let with_quality =
            compress_pdf_with_quality(&pdf, "recommended", Some(80), |_| {}).unwrap();
        let without_quality = compress_pdf(&pdf, "recommended", |_| {}).unwrap();

        assert_eq!(with_quality, without_quality);
    }
}
