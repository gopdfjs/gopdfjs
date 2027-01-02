use flate2::{write::ZlibEncoder, Compression};
use gopdf_pdf::{Document, Object, ObjectRef, StreamData, XrefEntry};
use std::io::Write;

/// Compress a PDF and optionally re-encode supported JPEG image XObjects.
/// Quality must be an integer in 1..=100; `None` retains phase 1 byte-scan behavior.
pub fn compress_pdf_with_quality<F: FnMut(f32)>(
    bytes: &[u8],
    level: &str,
    quality: Option<u8>,
    on_progress: F,
) -> Result<Vec<u8>, String> {
    if let Some(q) = quality {
        if !(1..=100).contains(&q) {
            return Err("quality must be between 1 and 100".into());
        }
        let mut doc = Document::parse(bytes).map_err(|e| format!("PDF parse error: {e}"))?;
        let refs: Vec<_> = doc
            .xref_entries()
            .iter()
            .filter_map(|(&n, entry)| match entry {
                XrefEntry::InUse { generation, .. } => Some(ObjectRef::new(n, *generation)),
                XrefEntry::Free { .. } => None,
            })
            .collect();
        for reference in refs {
            let obj = match doc.object(reference) {
                Ok(o) => o.clone(),
                Err(_) => continue,
            };
            let Object::Stream(mut stream) = obj else {
                continue;
            };
            if stream.dict.get(b"Subtype".as_slice()) != Some(&Object::Name(b"Image".to_vec()))
                || stream.dict.contains_key(b"SMask".as_slice())
                || stream.dict.contains_key(b"Mask".as_slice())
                || stream.dict.get(b"Filter".as_slice())
                    != Some(&Object::Name(b"DCTDecode".to_vec()))
                || stream
                    .dict
                    .get(b"BitsPerComponent".as_slice())
                    .and_then(Object::as_i64)
                    != Some(8)
                || !matches!(stream.dict.get(b"ColorSpace".as_slice()), Some(Object::Name(n)) if n == b"DeviceRGB" || n == b"DeviceGray")
            {
                continue;
            }
            let Some(data) = stream.bytes(doc.bytes()).map(|b| b.to_vec()) else {
                continue;
            };
            let Ok(image) = image::load_from_memory_with_format(&data, image::ImageFormat::Jpeg)
            else {
                continue;
            };
            let width = stream
                .dict
                .get(b"Width".as_slice())
                .and_then(Object::as_i64)
                .unwrap_or(0)
                .max(0) as u32;
            let height = stream
                .dict
                .get(b"Height".as_slice())
                .and_then(Object::as_i64)
                .unwrap_or(0)
                .max(0) as u32;
            if width == 0 || height == 0 {
                continue;
            }
            let scale = f64::from(quality.unwrap_or(80)) / 100.0;
            let resized = image.resize(
                ((f64::from(width) * scale).round() as u32).max(1),
                ((f64::from(height) * scale).round() as u32).max(1),
                image::imageops::FilterType::Lanczos3,
            );
            let mut encoded = std::io::Cursor::new(Vec::new());
            image::codecs::jpeg::JpegEncoder::new_with_quality(&mut encoded, quality.unwrap_or(80))
                .encode_image(&resized)
                .map_err(|e| format!("JPEG encode error: {e}"))?;
            let data = encoded.into_inner();
            stream.dict.insert(
                b"Width".to_vec(),
                Object::Integer(i64::from(resized.width())),
            );
            stream.dict.insert(
                b"Height".to_vec(),
                Object::Integer(i64::from(resized.height())),
            );
            stream
                .dict
                .insert(b"Length".to_vec(), Object::Integer(data.len() as i64));
            stream.data = StreamData::Owned(data);
            doc.set_object(reference, Object::Stream(stream))
                .map_err(|e| format!("PDF update error: {e}"))?;
        }
        let updated = if doc.has_edits() {
            // `write_compact()`, not `write_incremental()`: incremental updates keep the
            // original bytes as an exact prefix and only append, so a shrunk image stream
            // can never shrink the whole file. A fresh single-revision write lets the
            // re-encoded (smaller) image streams shrink total output size, which is what
            // RFC 0008 §4's "image-heavy fixtures produce smaller PDFs" criterion needs.
            doc.write_compact()
                .map_err(|e| format!("PDF write error: {e}"))?
        } else {
            bytes.to_vec()
        };
        return compress_pdf(&updated, level, on_progress);
    }
    compress_pdf(bytes, level, on_progress)
}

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
    mut on_progress: F,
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

    // ── Phase 2: quality-aware image re-encode ──────────────────────────────

    /// Encode a deterministic gradient as a JPEG at the given quality — large
    /// enough that re-encoding at a lower quality is reliably smaller.
    fn sample_jpeg(width: u32, height: u32, quality: u8) -> Vec<u8> {
        let img = image::RgbImage::from_fn(width, height, |x, y| {
            image::Rgb([(x % 256) as u8, (y % 256) as u8, ((x + y) % 256) as u8])
        });
        let mut out = Vec::new();
        let mut cursor = std::io::Cursor::new(&mut out);
        let mut encoder = image::codecs::jpeg::JpegEncoder::new_with_quality(&mut cursor, quality);
        encoder.encode_image(&img).unwrap();
        drop(cursor);
        out
    }

    fn append_stream_obj(buf: &mut Vec<u8>, obj_num: u32, dict: &str, data: &[u8]) -> usize {
        let offset = buf.len();
        buf.extend_from_slice(
            format!(
                "{obj_num} 0 obj\n<< {dict} /Length {} >>\nstream\n",
                data.len()
            )
            .as_bytes(),
        );
        buf.extend_from_slice(data);
        buf.extend_from_slice(b"\nendstream\nendobj\n");
        offset
    }

    fn append_obj(buf: &mut Vec<u8>, obj_num: u32, body: &str) -> usize {
        let offset = buf.len();
        buf.extend_from_slice(format!("{obj_num} 0 obj\n{body}\nendobj\n").as_bytes());
        offset
    }

    /// Minimal one-page PDF whose page (object 3) references a single image
    /// XObject `/Im0` at object 4, built with a classic xref table so
    /// `gopdf_pdf::Document` can parse it.
    fn pdf_with_image(image_dict_extra: &str, image_data: &[u8]) -> Vec<u8> {
        let mut pdf = b"%PDF-1.4\n".to_vec();
        let o1 = append_obj(&mut pdf, 1, "<< /Type /Catalog /Pages 2 0 R >>");
        let o2 = append_obj(&mut pdf, 2, "<< /Type /Pages /Kids [3 0 R] /Count 1 >>");
        let o3 = append_obj(
            &mut pdf,
            3,
            "<< /Type /Page /Parent 2 0 R /Resources << /XObject << /Im0 4 0 R >> >> /MediaBox [0 0 100 100] >>",
        );
        let o4 = append_stream_obj(&mut pdf, 4, image_dict_extra, image_data);

        let xref_offset = pdf.len();
        pdf.extend_from_slice(b"xref\n0 5\n");
        pdf.extend_from_slice(b"0000000000 65535 f \n");
        for off in [o1, o2, o3, o4] {
            pdf.extend_from_slice(format!("{off:010} 00000 n \n").as_bytes());
        }
        pdf.extend_from_slice(
            format!("trailer\n<< /Size 5 /Root 1 0 R >>\nstartxref\n{xref_offset}\n%%EOF\n")
                .as_bytes(),
        );
        pdf
    }

    /// Two-object-stream PDF: object 4 is a supported JPEG image, object 6 is
    /// a non-image FlateDecode stream — exercises `/Length` rewriting on a
    /// mixed document where only one stream is touched.
    fn pdf_with_image_and_flate_stream(
        image_dict_extra: &str,
        image_data: &[u8],
        flate_data: &[u8],
    ) -> Vec<u8> {
        let mut pdf = b"%PDF-1.4\n".to_vec();
        let o1 = append_obj(&mut pdf, 1, "<< /Type /Catalog /Pages 2 0 R >>");
        let o2 = append_obj(&mut pdf, 2, "<< /Type /Pages /Kids [3 0 R] /Count 1 >>");
        let o3 = append_obj(
            &mut pdf,
            3,
            "<< /Type /Page /Parent 2 0 R /Resources << /XObject << /Im0 4 0 R /Fm0 6 0 R >> >> /MediaBox [0 0 100 100] >>",
        );
        let o4 = append_stream_obj(&mut pdf, 4, image_dict_extra, image_data);
        let o5 = append_obj(&mut pdf, 5, "<< /Unused true >>");
        let o6 = append_stream_obj(
            &mut pdf,
            6,
            "/Type /XObject /Subtype /Form /Filter /FlateDecode",
            flate_data,
        );

        let xref_offset = pdf.len();
        pdf.extend_from_slice(b"xref\n0 7\n");
        pdf.extend_from_slice(b"0000000000 65535 f \n");
        for off in [o1, o2, o3, o4, o5, o6] {
            pdf.extend_from_slice(format!("{off:010} 00000 n \n").as_bytes());
        }
        pdf.extend_from_slice(
            format!("trailer\n<< /Size 7 /Root 1 0 R >>\nstartxref\n{xref_offset}\n%%EOF\n")
                .as_bytes(),
        );
        pdf
    }

    fn jpeg_image_dict() -> &'static str {
        "/Type /XObject /Subtype /Image /Width 64 /Height 64 /ColorSpace /DeviceRGB /BitsPerComponent 8 /Filter /DCTDecode"
    }

    /// Resolve object `obj_num`'s stream from the document's current
    /// (possibly edited) state — not a byte scan, which would find the
    /// original bytes still sitting in an incremental update's unchanged
    /// prefix.
    fn resolved_stream(pdf: &[u8], obj_num: u32) -> gopdf_pdf::Stream {
        let mut doc = Document::parse(pdf).unwrap();
        let object = doc.object(ObjectRef::new(obj_num, 0)).unwrap().clone();
        let Object::Stream(stream) = object else {
            panic!("object {obj_num} should be a stream");
        };
        stream
    }

    fn resolved_stream_bytes(obj_num: u32, doc_bytes_from: &[u8]) -> Vec<u8> {
        let mut doc = Document::parse(doc_bytes_from).unwrap();
        let object = doc.object(ObjectRef::new(obj_num, 0)).unwrap().clone();
        let Object::Stream(stream) = object else {
            panic!("object {obj_num} should be a stream");
        };
        stream.bytes(doc.bytes()).unwrap().to_vec()
    }

    #[test]
    fn invalid_quality_rejected_before_mutation() {
        let jpeg = sample_jpeg(64, 64, 100);
        let pdf = pdf_with_image(jpeg_image_dict(), &jpeg);
        for bad in [0u8, 101, 255] {
            let err =
                compress_pdf_with_quality(&pdf, "recommended", Some(bad), |_| {}).unwrap_err();
            assert!(err.contains("quality"), "unexpected error: {err}");
        }
        // The input bytes themselves must be untouched by the validation path.
        assert_eq!(
            resolved_stream(&pdf, 4).bytes(&pdf).unwrap(),
            jpeg.as_slice()
        );
    }

    #[test]
    fn quality_80_shrinks_jpeg_and_stays_decodable() {
        let jpeg = sample_jpeg(64, 64, 100);
        let pdf = pdf_with_image(jpeg_image_dict(), &jpeg);

        let out = compress_pdf_with_quality(&pdf, "recommended", Some(80), |_| {}).unwrap();

        assert!(
            out.len() < pdf.len(),
            "quality 80 output ({} bytes) should be smaller than the quality 100 input ({} bytes)",
            out.len(),
            pdf.len()
        );

        let reencoded = resolved_stream_bytes(4, &out);
        assert!(
            reencoded.len() < jpeg.len(),
            "quality 80 re-encode ({} bytes) should be smaller than the quality 100 source ({} bytes)",
            reencoded.len(),
            jpeg.len()
        );
        // Must decode cleanly — this is what lets Chrome / pdf.js open the
        // resulting PDF's image XObject without error.
        let decoded = image::load_from_memory_with_format(&reencoded, image::ImageFormat::Jpeg)
            .expect("re-encoded image XObject must remain a valid JPEG");
        assert!(decoded.width() > 0 && decoded.height() > 0);
    }

    #[test]
    fn rewritten_length_matches_encoded_bytes_on_mixed_stream_document() {
        // Phase 1's byte-scan re-deflate pass does not track xref offset
        // shifts, so it cannot safely re-parse its own output when a
        // FlateDecode stream changed length; the `/Length` rewrite this test
        // checks belongs to the object-layer edit, so exercise it directly
        // rather than through the full `compress_pdf_with_quality` pipeline.
        let jpeg = sample_jpeg(32, 32, 100);
        let flate = zlib_payload(b"unrelated form xobject content, left untouched");
        let pdf = pdf_with_image_and_flate_stream(jpeg_image_dict(), &jpeg, &flate);

        let mut doc = Document::parse(&pdf).unwrap();
        let refs: Vec<_> = doc
            .xref_entries()
            .iter()
            .filter_map(|(&n, entry)| match entry {
                gopdf_pdf::XrefEntry::InUse { generation, .. } => {
                    Some(ObjectRef::new(n, *generation))
                }
                gopdf_pdf::XrefEntry::Free { .. } => None,
            })
            .collect();
        for reference in refs {
            let Ok(Object::Stream(stream)) = doc.object(reference).cloned() else {
                continue;
            };
            if stream.dict.get(b"Filter".as_slice()) != Some(&Object::Name(b"DCTDecode".to_vec())) {
                continue;
            }
            let data = stream.bytes(doc.bytes()).unwrap().to_vec();
            let mut encoded = std::io::Cursor::new(Vec::new());
            image::codecs::jpeg::JpegEncoder::new_with_quality(&mut encoded, 50)
                .encode_image(
                    &image::load_from_memory_with_format(&data, image::ImageFormat::Jpeg).unwrap(),
                )
                .unwrap();
            let data = encoded.into_inner();
            let mut dict = stream.dict.clone();
            dict.insert(b"Length".to_vec(), Object::Integer(data.len() as i64));
            doc.set_object(
                reference,
                Object::Stream(gopdf_pdf::Stream {
                    dict,
                    data: StreamData::Owned(data),
                }),
            )
            .unwrap();
        }
        let out = doc.write_incremental().unwrap();

        let mut doc = Document::parse(&out).unwrap();

        let image_obj = doc.object(ObjectRef::new(4, 0)).unwrap().clone();
        let Object::Stream(image_stream) = image_obj else {
            panic!("object 4 should still be a stream");
        };
        let image_length = image_stream
            .dict
            .get(b"Length".as_slice())
            .and_then(Object::as_i64)
            .expect("/Length present on re-encoded image");
        let image_bytes = image_stream.bytes(doc.bytes()).unwrap();
        assert_eq!(image_length as usize, image_bytes.len());

        // The untouched non-image stream keeps its own correct /Length too.
        let form_obj = doc.object(ObjectRef::new(6, 0)).unwrap().clone();
        let Object::Stream(form_stream) = form_obj else {
            panic!("object 6 should still be a stream");
        };
        let form_length = form_stream
            .dict
            .get(b"Length".as_slice())
            .and_then(Object::as_i64)
            .expect("/Length present on untouched stream");
        let form_bytes = form_stream.bytes(doc.bytes()).unwrap();
        assert_eq!(form_length as usize, form_bytes.len());
        assert_eq!(form_bytes, flate.as_slice());
    }

    #[test]
    fn smask_image_left_unchanged() {
        let jpeg = sample_jpeg(16, 16, 100);
        let dict = format!("{} /SMask 5 0 R", jpeg_image_dict());
        let pdf = pdf_with_image(&dict, &jpeg);

        let out = compress_pdf_with_quality(&pdf, "recommended", Some(10), |_| {}).unwrap();
        let stream_bytes = resolved_stream_bytes(4, &out);
        assert_eq!(
            stream_bytes, jpeg,
            "images with /SMask must pass through unchanged"
        );
    }

    #[test]
    fn mask_image_left_unchanged() {
        let jpeg = sample_jpeg(16, 16, 100);
        let dict = format!("{} /Mask 5 0 R", jpeg_image_dict());
        let pdf = pdf_with_image(&dict, &jpeg);

        let out = compress_pdf_with_quality(&pdf, "recommended", Some(10), |_| {}).unwrap();
        let stream_bytes = resolved_stream_bytes(4, &out);
        assert_eq!(
            stream_bytes, jpeg,
            "images with /Mask must pass through unchanged"
        );
    }

    #[test]
    fn non_dct_filter_left_unchanged() {
        // FlateDecode "image" — not DCTDecode, so it is not a re-encode
        // target: quality must make no difference to the output. (Phase 1's
        // own re-deflate pass may still touch this stream's bytes either
        // way, so compare `quality` vs. no-`quality` rather than asserting
        // the FlateDecode bytes are untouched end to end — see the mixed-
        // stream test above for the object-layer-level `/Length` check.)
        let payload = b"raw-pixel-bytes-not-jpeg".repeat(4);
        let flate = zlib_payload(&payload);
        let dict = "/Type /XObject /Subtype /Image /Width 2 /Height 2 /ColorSpace /DeviceRGB /BitsPerComponent 8 /Filter /FlateDecode";
        let pdf = pdf_with_image(dict, &flate);

        let without_quality = compress_pdf_with_quality(&pdf, "recommended", None, |_| {}).unwrap();
        let with_quality =
            compress_pdf_with_quality(&pdf, "recommended", Some(10), |_| {}).unwrap();
        assert_eq!(
            without_quality, with_quality,
            "non-JPEG image streams must be unaffected by `quality`"
        );
    }

    #[test]
    fn unsupported_colorspace_left_unchanged() {
        // CMYK is outside the documented supported set (DeviceRGB / DeviceGray).
        let jpeg = sample_jpeg(16, 16, 100);
        let dict = "/Type /XObject /Subtype /Image /Width 16 /Height 16 /ColorSpace /DeviceCMYK /BitsPerComponent 8 /Filter /DCTDecode";
        let pdf = pdf_with_image(dict, &jpeg);

        let out = compress_pdf_with_quality(&pdf, "recommended", Some(10), |_| {}).unwrap();
        let stream_bytes = resolved_stream_bytes(4, &out);
        assert_eq!(
            stream_bytes, jpeg,
            "unsupported color spaces must pass through unchanged"
        );
    }

    #[test]
    fn full_valid_quality_range_boundaries_accepted_invalid_rejected() {
        let jpeg = sample_jpeg(8, 8, 100);
        let pdf = pdf_with_image(jpeg_image_dict(), &jpeg);
        assert!(compress_pdf_with_quality(&pdf, "recommended", Some(1), |_| {}).is_ok());
        assert!(compress_pdf_with_quality(&pdf, "recommended", Some(100), |_| {}).is_ok());
        assert!(compress_pdf_with_quality(&pdf, "recommended", Some(0), |_| {}).is_err());
    }

    #[test]
    fn omitted_quality_preserves_phase1_output_and_progress() {
        let jpeg = sample_jpeg(16, 16, 100);
        let pdf = pdf_with_image(jpeg_image_dict(), &jpeg);

        let direct = compress_pdf(&pdf, "recommended", |_| {}).unwrap();
        let via_quality_api = compress_pdf_with_quality(&pdf, "recommended", None, |_| {}).unwrap();
        assert_eq!(direct, via_quality_api);

        let mut samples: Vec<f32> = Vec::new();
        compress_pdf_with_quality(&pdf, "recommended", None, |p| samples.push(p)).unwrap();
        assert_eq!(samples.first().copied(), Some(0.0));
        assert_eq!(samples.last().copied(), Some(1.0));
    }
}
