//! RFC 0008 Phase 2 — lossy JPEG image XObject re-encode via the `gopdf-pdf` object layer.
//!
//! Supported case: stream objects with `/Subtype /Image` and `/Filter /DCTDecode`
//! (a single direct `/Name`, not an array/chain). Their raw payload is already a
//! JPEG file, so no filter decoding is needed before handing it to the `image`
//! crate. Everything else — other filters, filter arrays, soft masks, indexed or
//! non-RGB color spaces the `image` crate can't decode as a plain raster — is left
//! byte-for-byte unchanged; this module only ever replaces objects it fully
//! understood end to end.

use image::GenericImageView;

use gopdf_pdf::{Dictionary, Document, Object, PdfError};

use crate::quality::Quality;

/// Re-encode every supported image XObject in `doc` at `quality`, in place.
///
/// Returns the number of images actually replaced. Objects this module does not
/// understand (see module docs) are left untouched — not an error, matching
/// Phase 1's "pass-through on anything unrecognized" contract.
pub fn reencode_images(doc: &mut Document, quality: Quality) -> Result<usize, PdfError> {
    let obj_nums: Vec<u32> = doc.xref_entries().keys().copied().collect();
    let mut replaced = 0usize;

    for obj_num in obj_nums {
        let Some(entry) = doc.xref_entry(obj_num) else {
            continue;
        };
        let gopdf_pdf::XrefEntry::InUse { generation, .. } = entry else {
            continue;
        };
        let reference = gopdf_pdf::ObjectRef::new(obj_num, generation);

        // Resolve errors here mean "object this milestone's parser can't read at
        // all" (e.g. a feature outside RFC 0059's scope) — not this module's
        // problem to surface; skip and leave the source bytes as they are.
        //
        // Cloned out of the `&mut doc` borrow immediately: `stream_bytes` below
        // needs its own `&doc` borrow, and `set_object` further down needs `&mut doc`.
        let Ok(object) = doc.object(reference) else {
            continue;
        };
        let Object::Stream(stream) = object.clone() else {
            continue;
        };
        if !is_supported_jpeg_image(&stream.dict) {
            continue;
        }

        let Some(raw) = doc.stream_bytes(&stream) else {
            continue;
        };

        match reencode_jpeg(raw, quality) {
            Some((new_bytes, new_dict)) => {
                doc.set_object(
                    reference,
                    Object::Stream(gopdf_pdf::Stream {
                        dict: new_dict,
                        data: gopdf_pdf::StreamData::Owned(new_bytes),
                    }),
                )?;
                replaced += 1;
            }
            None => continue, // Not a decodable JPEG despite the /Filter tag — leave unchanged.
        }
    }

    Ok(replaced)
}

/// `/Subtype /Image`, `/Filter /DCTDecode` (direct name, not an array), no `/SMask`.
///
/// Excluding soft-masked images is deliberate: re-encoding only the base image
/// while leaving its `/SMask` reference untouched risks a dimension or alpha
/// mismatch the RFC's success criteria do not cover, so this milestone treats
/// masked images as unsupported and passes them through byte-for-byte.
fn is_supported_jpeg_image(dict: &Dictionary) -> bool {
    let is_image = matches!(
        dict.get(b"Subtype".as_slice()),
        Some(Object::Name(name)) if name.as_slice() == b"Image"
    );
    let is_dct = matches!(
        dict.get(b"Filter".as_slice()),
        Some(Object::Name(name)) if name.as_slice() == b"DCTDecode"
    );
    let has_smask = dict.contains_key(b"SMask".as_slice());

    is_image && is_dct && !has_smask
}

/// Decode `raw` as JPEG, downsample if its longer side exceeds `quality`'s
/// pixel-dimension ceiling, re-encode at `quality`, and return the new bytes
/// with a dictionary carrying the new `/Width`, `/Height`, and `/ColorSpace`
/// (re-encoding always emits RGB `/DeviceRGB`, since the `image` crate's JPEG
/// encoder does not preserve exotic PDF color spaces such as indexed or
/// DeviceN). Returns `None` if `raw` fails to decode as an image at all — the
/// caller passes the object through unchanged in that case.
fn reencode_jpeg(raw: &[u8], quality: Quality) -> Option<(Vec<u8>, Dictionary)> {
    let img = image::load_from_memory_with_format(raw, image::ImageFormat::Jpeg).ok()?;
    let (width, height) = img.dimensions();

    // RFC 0008 §3.2: "if dimensions exceed quality-derived [ceiling]: downsample."
    let ceiling = quality.max_dimension_px();
    let longer_side = width.max(height);
    let scale = if longer_side > ceiling {
        ceiling as f64 / longer_side as f64
    } else {
        1.0
    };
    let (target_w, target_h) = (
        ((width as f64) * scale).round().max(1.0) as u32,
        ((height as f64) * scale).round().max(1.0) as u32,
    );

    let resized = if (target_w, target_h) != (width, height) {
        img.resize(target_w, target_h, image::imageops::FilterType::Lanczos3)
    } else {
        img
    };

    let rgb = resized.to_rgb8();
    let mut encoded = Vec::new();
    let mut encoder =
        image::codecs::jpeg::JpegEncoder::new_with_quality(&mut encoded, quality.encode_quality());
    encoder.encode_image(&rgb).ok()?;

    let mut dict = Dictionary::new();
    dict.insert(b"Type".to_vec(), Object::Name(b"XObject".to_vec()));
    dict.insert(b"Subtype".to_vec(), Object::Name(b"Image".to_vec()));
    dict.insert(b"Filter".to_vec(), Object::Name(b"DCTDecode".to_vec()));
    dict.insert(b"Width".to_vec(), Object::Integer(rgb.width() as i64));
    dict.insert(b"Height".to_vec(), Object::Integer(rgb.height() as i64));
    dict.insert(b"BitsPerComponent".to_vec(), Object::Integer(8));
    dict.insert(b"ColorSpace".to_vec(), Object::Name(b"DeviceRGB".to_vec()));

    Some((encoded, dict))
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::{ImageBuffer, Rgb};

    fn jpeg_fixture(width: u32, height: u32) -> Vec<u8> {
        let img: ImageBuffer<Rgb<u8>, Vec<u8>> = ImageBuffer::from_fn(width, height, |x, y| {
            Rgb([(x % 256) as u8, (y % 256) as u8, 128])
        });
        let mut out = Vec::new();
        let mut encoder = image::codecs::jpeg::JpegEncoder::new_with_quality(&mut out, 95);
        encoder.encode_image(&img).unwrap();
        out
    }

    /// Byte-accurate single-object wrapper PDF, mirroring `gopdf-pdf`'s own test
    /// helper (`milestone2.rs::build_single_obj_pdf`) — offsets are computed from
    /// actual buffer length, never guessed.
    fn append_obj_bytes(buf: &mut Vec<u8>, obj_num: u32, gen: u16, body: &[u8]) -> usize {
        let offset = buf.len();
        buf.extend_from_slice(format!("{obj_num} {gen} obj\n").as_bytes());
        buf.extend_from_slice(body);
        buf.extend_from_slice(b"\nendobj\n");
        offset
    }

    fn build_single_obj_pdf(body: &[u8]) -> Document {
        let mut pdf = b"%PDF-1.4\n".to_vec();
        let o1 = append_obj_bytes(&mut pdf, 1, 0, body);
        let xref_offset = pdf.len();
        pdf.extend_from_slice(b"xref\n0 2\n");
        pdf.extend_from_slice(b"0000000000 65535 f \n");
        pdf.extend_from_slice(format!("{o1:010} 00000 n \n").as_bytes());
        pdf.extend_from_slice(
            format!("trailer\n<< /Size 2 /Root 1 0 R >>\nstartxref\n{xref_offset}\n%%EOF")
                .as_bytes(),
        );
        Document::parse(&pdf).expect("valid wrapper PDF")
    }

    fn image_xobject_body(jpeg: &[u8], extra_dict: &str) -> Vec<u8> {
        let mut body = format!(
            "<< /Type /XObject /Subtype /Image /Width 1 /Height 1 /BitsPerComponent 8 /ColorSpace /DeviceRGB /Filter /DCTDecode {extra_dict} /Length {} >>\nstream\n",
            jpeg.len()
        )
        .into_bytes();
        body.extend_from_slice(jpeg);
        body.extend_from_slice(b"\nendstream");
        body
    }

    #[test]
    fn replaces_supported_dct_image_and_shrinks_quality_80() {
        let jpeg = jpeg_fixture(64, 64);
        let mut doc = build_single_obj_pdf(&image_xobject_body(&jpeg, ""));

        let replaced = reencode_images(&mut doc, Quality::new(80).unwrap()).unwrap();
        assert_eq!(replaced, 1);

        let out = doc.write_incremental().unwrap();
        let mut reparsed = Document::parse(&out).unwrap();
        let reference = gopdf_pdf::ObjectRef::new(1, 0);
        let Object::Stream(stream) = reparsed.object(reference).unwrap().clone() else {
            panic!("expected stream object");
        };
        let new_bytes = reparsed.stream_bytes(&stream).unwrap();
        assert!(
            image::load_from_memory_with_format(new_bytes, image::ImageFormat::Jpeg).is_ok(),
            "rewritten stream must still decode as JPEG"
        );

        // RFC 0008 §4: "Rewritten /Length values match encoded stream byte counts."
        let length_in_dict = stream
            .dict
            .get(b"Length".as_slice())
            .and_then(Object::as_i64)
            .expect("/Length must be a direct integer after rewrite");
        assert_eq!(length_in_dict as usize, new_bytes.len());
    }

    #[test]
    fn mixed_image_and_non_image_streams_only_image_length_changes() {
        let jpeg = jpeg_fixture(64, 64);
        let mut pdf = b"%PDF-1.4\n".to_vec();
        let o1 = append_obj_bytes(&mut pdf, 1, 0, &image_xobject_body(&jpeg, ""));
        let non_image_body = b"<< /Length 11 >>\nstream\nhello world\nendstream";
        let o2 = append_obj_bytes(&mut pdf, 2, 0, non_image_body);
        let xref_offset = pdf.len();
        pdf.extend_from_slice(b"xref\n0 3\n");
        pdf.extend_from_slice(b"0000000000 65535 f \n");
        pdf.extend_from_slice(format!("{o1:010} 00000 n \n").as_bytes());
        pdf.extend_from_slice(format!("{o2:010} 00000 n \n").as_bytes());
        pdf.extend_from_slice(
            format!("trailer\n<< /Size 3 /Root 1 0 R >>\nstartxref\n{xref_offset}\n%%EOF")
                .as_bytes(),
        );
        let mut doc = Document::parse(&pdf).unwrap();

        let replaced = reencode_images(&mut doc, Quality::new(80).unwrap()).unwrap();
        assert_eq!(replaced, 1, "only the image object should be rewritten");

        let out = doc.write_incremental().unwrap();
        let mut reparsed = Document::parse(&out).unwrap();
        let Object::Stream(non_image) = reparsed
            .object(gopdf_pdf::ObjectRef::new(2, 0))
            .unwrap()
            .clone()
        else {
            panic!("expected stream object");
        };
        assert_eq!(
            reparsed.stream_bytes(&non_image).unwrap(),
            b"hello world",
            "non-image stream must be untouched"
        );
    }

    #[test]
    fn leaves_unsupported_flate_image_byte_for_byte_unchanged() {
        let payload = b"not actually flate compressed but that's fine for this test";
        let mut body = b"<< /Type /XObject /Subtype /Image /Width 1 /Height 1 /BitsPerComponent 8 /ColorSpace /DeviceGray /Filter /FlateDecode /Length ".to_vec();
        body.extend_from_slice(payload.len().to_string().as_bytes());
        body.extend_from_slice(b" >>\nstream\n");
        body.extend_from_slice(payload);
        body.extend_from_slice(b"\nendstream");

        let mut doc = build_single_obj_pdf(&body);
        let replaced = reencode_images(&mut doc, Quality::new(80).unwrap()).unwrap();
        assert_eq!(replaced, 0);
        assert!(!doc.has_edits());
    }

    #[test]
    fn is_supported_jpeg_image_rejects_non_dct_filter() {
        let mut dict = Dictionary::new();
        dict.insert(b"Subtype".to_vec(), Object::Name(b"Image".to_vec()));
        dict.insert(b"Filter".to_vec(), Object::Name(b"FlateDecode".to_vec()));
        assert!(!is_supported_jpeg_image(&dict));
    }

    #[test]
    fn is_supported_jpeg_image_rejects_filter_array() {
        let mut dict = Dictionary::new();
        dict.insert(b"Subtype".to_vec(), Object::Name(b"Image".to_vec()));
        dict.insert(
            b"Filter".to_vec(),
            Object::Array(vec![Object::Name(b"DCTDecode".to_vec())]),
        );
        assert!(!is_supported_jpeg_image(&dict));
    }

    #[test]
    fn is_supported_jpeg_image_rejects_smask() {
        let mut dict = Dictionary::new();
        dict.insert(b"Subtype".to_vec(), Object::Name(b"Image".to_vec()));
        dict.insert(b"Filter".to_vec(), Object::Name(b"DCTDecode".to_vec()));
        dict.insert(b"SMask".to_vec(), Object::Integer(5));
        assert!(!is_supported_jpeg_image(&dict));
    }

    #[test]
    fn is_supported_jpeg_image_rejects_non_image_subtype() {
        let mut dict = Dictionary::new();
        dict.insert(b"Subtype".to_vec(), Object::Name(b"Form".to_vec()));
        dict.insert(b"Filter".to_vec(), Object::Name(b"DCTDecode".to_vec()));
        assert!(!is_supported_jpeg_image(&dict));
    }

    #[test]
    fn reencode_jpeg_downsamples_above_dimension_ceiling() {
        let jpeg = jpeg_fixture(1600, 1600); // exceeds quality-10's 1200px ceiling
        let quality = Quality::new(10).unwrap();
        let (encoded, dict) = reencode_jpeg(&jpeg, quality).expect("decodes");
        let decoded = image::load_from_memory(&encoded).expect("re-encoded bytes decode");

        assert_eq!(decoded.width(), 1200);
        assert_eq!(decoded.height(), 1200);
        assert_eq!(
            dict.get(b"Width".as_slice()).unwrap().as_i64().unwrap() as u32,
            decoded.width()
        );
    }

    #[test]
    fn reencode_jpeg_leaves_dimensions_unchanged_below_ceiling() {
        let jpeg = jpeg_fixture(64, 64);
        let (encoded, _dict) = reencode_jpeg(&jpeg, Quality::new(80).unwrap()).expect("decodes");
        let decoded = image::load_from_memory(&encoded).expect("re-encoded bytes decode");
        assert_eq!((decoded.width(), decoded.height()), (64, 64));
    }

    #[test]
    fn reencode_jpeg_returns_none_for_non_jpeg_bytes() {
        assert!(reencode_jpeg(b"not a jpeg", Quality::default()).is_none());
    }
}
