use std::collections::BTreeMap;

use gopdf_pdf::{
    Dictionary, Document, Object, ObjectRef, PdfError, Stream, StreamData, UnsupportedFeature,
    XrefEntry,
};

struct SubsectionSpec {
    first: u32,
    entries: Vec<EntrySpec>,
}

enum EntrySpec {
    Free { next_free: u32, gen: u16 },
    InUse { offset: usize, gen: u16 },
}

fn append_obj_bytes(buf: &mut Vec<u8>, obj_num: u32, gen: u16, body: &[u8], eol: &str) -> usize {
    let offset = buf.len();
    buf.extend_from_slice(format!("{obj_num} {gen} obj{eol}").as_bytes());
    buf.extend_from_slice(body);
    buf.extend_from_slice(format!("{eol}endobj{eol}").as_bytes());
    offset
}

fn append_obj(buf: &mut Vec<u8>, obj_num: u32, gen: u16, body: &str, eol: &str) -> usize {
    append_obj_bytes(buf, obj_num, gen, body.as_bytes(), eol)
}

fn append_xref_and_eof(
    buf: &mut Vec<u8>,
    subsections: &[SubsectionSpec],
    trailer_body: &str,
    eol: &str,
    trailing_eol: bool,
) -> usize {
    let xref_offset = buf.len();
    buf.extend_from_slice(format!("xref{eol}").as_bytes());
    for sub in subsections {
        buf.extend_from_slice(format!("{} {}{eol}", sub.first, sub.entries.len()).as_bytes());
        for entry in &sub.entries {
            match *entry {
                EntrySpec::Free { next_free, gen } => {
                    buf.extend_from_slice(format!("{next_free:010} {gen:05} f \n").as_bytes());
                }
                EntrySpec::InUse { offset, gen } => {
                    buf.extend_from_slice(format!("{offset:010} {gen:05} n \n").as_bytes());
                }
            }
        }
    }
    let eof_suffix = if trailing_eol { eol } else { "" };
    buf.extend_from_slice(
        format!(
            "trailer{eol}<< {trailer_body} >>{eol}startxref{eol}{xref_offset}{eol}%%EOF{eof_suffix}"
        )
        .as_bytes(),
    );
    xref_offset
}

fn build_fixture_pdf(
    bodies: &[&[u8]],
    trailer_extra: &str,
    eol: &str,
    trailing_eol: bool,
) -> Vec<u8> {
    let mut pdf = format!("%PDF-1.4{eol}").into_bytes();
    let mut entries = vec![EntrySpec::Free {
        next_free: 0,
        gen: 65535,
    }];
    for (idx, body) in bodies.iter().enumerate() {
        let obj_num = (idx + 1) as u32;
        let off = append_obj_bytes(&mut pdf, obj_num, 0, body, eol);
        entries.push(EntrySpec::InUse {
            offset: off,
            gen: 0,
        });
    }
    let size = bodies.len() + 1;
    let trailer_body = if trailer_extra.is_empty() {
        format!("/Size {size} /Root 1 0 R")
    } else {
        format!("/Size {size} /Root 1 0 R {trailer_extra}")
    };
    append_xref_and_eof(
        &mut pdf,
        &[SubsectionSpec { first: 0, entries }],
        &trailer_body,
        eol,
        trailing_eol,
    );
    pdf
}

fn extract_xref_section(bytes: &[u8], xref_offset: usize) -> &str {
    let rest = &bytes[xref_offset..];
    let trailer_pos = rest
        .windows(b"trailer".len())
        .position(|w| w == b"trailer")
        .expect("trailer keyword after xref");
    std::str::from_utf8(&rest[..trailer_pos]).expect("ASCII xref section")
}

#[test]
fn noop_write_preserves_original_bytes_verbatim() {
    let pdf = build_fixture_pdf(
        &[
            b"<< /Type /Catalog /Pages 2 0 R >>",
            b"<< /Type /Pages /Count 0 >>",
        ],
        "",
        "\n",
        true,
    );
    let doc = Document::parse(&pdf).unwrap();
    assert!(!doc.has_edits());
    assert_eq!(doc.pending_edit_count(), 0);

    let out = doc.write_incremental().unwrap();
    assert_eq!(out, pdf);

    let reparsed = Document::parse(&out).unwrap();
    assert_eq!(reparsed.revisions().len(), 1);
}

#[test]
fn round_trip_all_supported_pdf_value_types() {
    let bodies: Vec<&[u8]> = vec![
        b"<< /Type /Catalog >>",
        b"0",
        b"1",
        b"2",
        b"3",
        b"4",
        b"5",
        b"6",
        b"7",
        b"8",
        b"9",
        b"10",
        b"11",
    ];
    let pdf = build_fixture_pdf(&bodies, "", "\n", true);
    let mut doc = Document::parse(&pdf).unwrap();

    let mut nested_dict = Dictionary::new();
    nested_dict.insert(b"Simple".to_vec(), Object::Integer(7));
    nested_dict.insert(b"Key With #Space/(Parens)".to_vec(), Object::Bool(true));
    nested_dict.insert(b"Empty".to_vec(), Object::Null);
    nested_dict.insert(
        b"Utf8-\xC3\xA9".to_vec(),
        Object::Name(b"Val/1 #2".to_vec()),
    );

    let values = vec![
        (ObjectRef::new(2, 0), Object::Null),
        (ObjectRef::new(3, 0), Object::Bool(true)),
        (ObjectRef::new(4, 0), Object::Bool(false)),
        (ObjectRef::new(5, 0), Object::Integer(i64::MAX)),
        (ObjectRef::new(6, 0), Object::Integer(i64::MIN)),
        (
            ObjectRef::new(7, 0),
            Object::Array(vec![
                Object::Real(0.0),
                Object::Real(-0.0),
                Object::Real(4.0),
                Object::Real(-12.5),
                Object::Real(1e-6),
                Object::Real(1e12),
            ]),
        ),
        (ObjectRef::new(8, 0), Object::Name(b"".to_vec())),
        (
            ObjectRef::new(9, 0),
            Object::Name(b"A B#C/(D)<E>[F]{G}%H\xC3\xA9".to_vec()),
        ),
        (
            ObjectRef::new(10, 0),
            Object::String(b"hello (world)\\\n\r\t\x08\x0C".to_vec()),
        ),
        (
            ObjectRef::new(11, 0),
            Object::String(vec![0x00, 0x01, 0x7F, 0x80, 0xFE, 0xFF]),
        ),
        (ObjectRef::new(12, 0), Object::String(Vec::new())),
        (
            ObjectRef::new(13, 0),
            Object::Array(vec![
                Object::Dictionary(nested_dict.clone()),
                Object::Reference(ObjectRef::new(1, 0)),
            ]),
        ),
    ];

    for (obj_ref, value) in &values {
        doc.set_object(*obj_ref, value.clone()).unwrap();
    }

    assert!(doc.has_edits());
    assert_eq!(doc.pending_edit_count(), values.len());

    let out = doc.write_incremental().unwrap();
    assert_eq!(&out[..pdf.len()], pdf.as_slice());

    let mut reparsed = Document::parse(&out).unwrap();
    assert_eq!(reparsed.revisions().len(), 2);
    assert_eq!(
        reparsed.revisions()[0].trailer.prev,
        Some(doc.revisions()[0].xref_offset)
    );

    for (obj_ref, expected) in &values {
        let actual = reparsed.object(*obj_ref).unwrap();
        match (actual, expected) {
            (Object::Array(got_items), Object::Array(exp_items)) if obj_ref.obj_num == 7 => {
                assert_eq!(got_items.len(), exp_items.len());
                for (g, e) in got_items.iter().zip(exp_items.iter()) {
                    let gv = g.as_f64().expect("must remain Object::Real");
                    let ev = e.as_f64().expect("expected Object::Real");
                    assert_eq!(gv, ev);
                    assert!(gv.is_finite());
                }
                // -0.0 is normalized to +0.0 on serialization.
                assert!(got_items[1].as_f64().unwrap().is_sign_positive());
            }
            _ => assert_eq!(actual, expected, "mismatch for {obj_ref:?}"),
        }
    }
}

#[test]
fn preserves_exact_source_prefix_for_lf_crlf_and_no_trailing_eol() {
    for (eol, trailing_eol) in [("\n", true), ("\r\n", true), ("\n", false)] {
        let pdf = build_fixture_pdf(
            &[b"<< /Type /Catalog /Mark 1 >>", b"42"],
            "",
            eol,
            trailing_eol,
        );
        let mut doc = Document::parse(&pdf).unwrap();
        doc.set_object(ObjectRef::new(2, 0), Object::Integer(99))
            .unwrap();

        let out = doc.write_incremental().unwrap();
        assert_eq!(&out[..pdf.len()], pdf.as_slice());

        if !trailing_eol {
            assert_eq!(out[pdf.len()], b'\n');
        }

        let mut reparsed = Document::parse(&out).unwrap();
        assert_eq!(
            reparsed.object(ObjectRef::new(2, 0)).unwrap(),
            &Object::Integer(99)
        );
        assert_eq!(
            reparsed
                .object(ObjectRef::new(1, 0))
                .unwrap()
                .dict_get(b"Mark"),
            Some(&Object::Integer(1))
        );
    }
}

#[test]
fn untouched_objects_keep_original_offsets_spans_bytes_and_laziness() {
    let bodies: Vec<&[u8]> = vec![
        b"<< /Type /Catalog /Pages 2 0 R >>",
        b"<< /Type /Pages /Count 1 >>",
        b"(untouched-value)",
        b"<< /Modified false >>",
        b"(also-untouched)",
    ];
    let pdf = build_fixture_pdf(&bodies, "", "\n", true);
    let orig = Document::parse(&pdf).unwrap();

    let mut doc = Document::parse(&pdf).unwrap();
    doc.set_object(
        ObjectRef::new(4, 0),
        Object::Dictionary(BTreeMap::from([(b"Modified".to_vec(), Object::Bool(true))])),
    )
    .unwrap();

    let out = doc.write_incremental().unwrap();
    assert_eq!(&out[..pdf.len()], pdf.as_slice());

    let mut reparsed = Document::parse(&out).unwrap();
    assert_eq!(reparsed.cached_object_count(), 0);
    assert_eq!(reparsed.parse_invocations(), 0);

    // Every untouched object still points to its exact original xref offset and bytes.
    for obj_num in [1u32, 2, 3, 5] {
        let orig_entry = orig.xref_entry(obj_num).unwrap();
        let new_entry = reparsed.xref_entry(obj_num).unwrap();
        assert_eq!(new_entry, orig_entry);
    }

    let mut orig_mut = orig;
    for obj_num in [1u32, 2, 3, 5] {
        let r = ObjectRef::new(obj_num, 0);
        let orig_raw = orig_mut.resolve_object(r).unwrap().clone();
        let new_raw = reparsed.resolve_object(r).unwrap().clone();
        assert_eq!(new_raw.span, orig_raw.span);
        assert_eq!(new_raw.body_span, orig_raw.body_span);
        assert_eq!(new_raw.body_bytes(&out), orig_raw.body_bytes(&pdf));
    }

    assert_eq!(
        reparsed
            .object(ObjectRef::new(4, 0))
            .unwrap()
            .dict_get(b"Modified"),
        Some(&Object::Bool(true))
    );
    assert!(matches!(
        reparsed.xref_entry(4),
        Some(XrefEntry::InUse { offset, generation: 0 }) if offset >= pdf.len()
    ));
}

#[test]
fn emits_minimal_contiguous_xref_subsections_with_exact_offsets() {
    let bodies: Vec<&[u8]> = (0..10).map(|_| b"0" as &[u8]).collect();
    let pdf = build_fixture_pdf(&bodies, "", "\n", true);
    let mut doc = Document::parse(&pdf).unwrap();

    // Modify non-contiguous runs: {2}, {6, 7}, {10}.
    doc.set_object(ObjectRef::new(10, 0), Object::Integer(100))
        .unwrap();
    doc.set_object(ObjectRef::new(6, 0), Object::Integer(60))
        .unwrap();
    doc.set_object(ObjectRef::new(2, 0), Object::Integer(20))
        .unwrap();
    doc.set_object(ObjectRef::new(7, 0), Object::Integer(70))
        .unwrap();

    let out = doc.write_incremental().unwrap();
    let reparsed = Document::parse(&out).unwrap();
    let xref_off = reparsed.revisions()[0].xref_offset;
    let xref_text = extract_xref_section(&out, xref_off);
    let lines: Vec<&str> = xref_text.lines().collect();

    assert_eq!(lines[0], "xref");
    assert_eq!(lines[1], "2 1");
    assert_eq!(lines[3], "6 2");
    assert_eq!(lines[6], "10 1");
    assert_eq!(lines.len(), 8);

    for (line, obj_num) in [
        (lines[2], 2u32),
        (lines[4], 6),
        (lines[5], 7),
        (lines[7], 10),
    ] {
        assert_eq!(line.len(), 19, "line without LF must be 19 bytes: {line:?}");
        assert!(line.ends_with(" 00000 n "));
        let parsed_offset: usize = line[..10].parse().unwrap();
        assert!(matches!(
            reparsed.xref_entry(obj_num),
            Some(XrefEntry::InUse { offset, generation: 0 }) if offset == parsed_offset
        ));
        assert!(out[parsed_offset..].starts_with(format!("{obj_num} 0 obj\n").as_bytes()));
    }
}

#[test]
fn allocate_and_set_new_objects_bump_size_and_resolve_before_and_after_write() {
    let pdf = build_fixture_pdf(&[b"<< /Type /Catalog >>", b"(existing)"], "", "\n", true);
    let mut doc = Document::parse(&pdf).unwrap();
    assert_eq!(doc.trailer().size, 3);

    let r3 = doc
        .allocate_object(Object::String(b"auto-3".to_vec()))
        .unwrap();
    assert_eq!(r3, ObjectRef::new(3, 0));

    let r5 = ObjectRef::new(5, 0);
    doc.set_object(r5, Object::Integer(555)).unwrap();

    // Subsequent allocation skips past 5.
    let r6 = doc.allocate_object(Object::Bool(true)).unwrap();
    assert_eq!(r6, ObjectRef::new(6, 0));

    // Pending edits are immediately observable via Document::object before write.
    assert_eq!(doc.object(r3).unwrap(), &Object::String(b"auto-3".to_vec()));
    assert_eq!(doc.object(r5).unwrap(), &Object::Integer(555));
    assert_eq!(doc.object(r6).unwrap(), &Object::Bool(true));
    assert_eq!(doc.edited_object(r5), Some(&Object::Integer(555)));
    assert_eq!(doc.edited_object(ObjectRef::new(5, 1)), None);

    let out = doc.write_incremental().unwrap();
    let mut reparsed = Document::parse(&out).unwrap();
    assert_eq!(reparsed.trailer().size, 7);
    assert_eq!(
        reparsed.object(r3).unwrap(),
        &Object::String(b"auto-3".to_vec())
    );
    assert_eq!(reparsed.object(r5).unwrap(), &Object::Integer(555));
    assert_eq!(reparsed.object(r6).unwrap(), &Object::Bool(true));
    // Object 4 was never allocated and remains absent.
    assert!(matches!(
        reparsed.object(ObjectRef::new(4, 0)),
        Err(PdfError::ObjectNotFound(r)) if r == ObjectRef::new(4, 0)
    ));
}

#[test]
fn stream_replacement_and_source_range_preservation() {
    let original_payload = b"raw-bytes\nendstream\nendobj\nxref\n%%EOF";
    let mut stream_obj = Vec::new();
    stream_obj.extend_from_slice(
        format!("<< /Length {} >>\nstream\n", original_payload.len()).as_bytes(),
    );
    stream_obj.extend_from_slice(original_payload);
    stream_obj.extend_from_slice(b"\nendstream");

    let pdf = build_fixture_pdf(
        &[
            b"<< /Type /Catalog /Data 2 0 R /Indirect 3 0 R >>",
            &stream_obj,
            b"<< /Length 4 0 R >>\nstream\nhello\nendstream",
            b"5",
        ],
        "",
        "\n",
        true,
    );

    let mut doc = Document::parse(&pdf).unwrap();

    // Clone stream 2 (SourceRange) into newly allocated object 5 without modifying bytes.
    let s2_cloned = doc.object(ObjectRef::new(2, 0)).unwrap().clone();
    let r5 = doc.allocate_object(s2_cloned).unwrap();

    // Replace object 2 with an Owned stream containing delimiter-like bytes and stale /Length.
    let new_payload = b"\x00\x01endstream\r\nendobj\nxref\n%%EOF\xFF".to_vec();
    let mut new_dict = Dictionary::new();
    new_dict.insert(b"Length".to_vec(), Object::Integer(9999));
    new_dict.insert(b"Filter".to_vec(), Object::Name(b"FlateDecode".to_vec()));
    doc.set_object(
        ObjectRef::new(2, 0),
        Object::Stream(Stream {
            dict: new_dict,
            data: StreamData::Owned(new_payload.clone()),
        }),
    )
    .unwrap();

    // Replace indirect-/Length stream 3 with empty owned stream.
    let mut empty_dict = doc
        .object(ObjectRef::new(3, 0))
        .unwrap()
        .as_stream()
        .unwrap()
        .dict
        .clone();
    doc.set_object(
        ObjectRef::new(3, 0),
        Object::Stream(Stream {
            dict: empty_dict.clone(),
            data: StreamData::Owned(Vec::new()),
        }),
    )
    .unwrap();

    // Observable via resolve_stream_bytes before write.
    assert_eq!(
        doc.resolve_stream_bytes(ObjectRef::new(2, 0)).unwrap(),
        Some(new_payload.as_slice())
    );
    assert_eq!(
        doc.resolve_stream_bytes(ObjectRef::new(3, 0)).unwrap(),
        Some(&[][..])
    );

    // Ensure non-stream edited object returns None from resolve_stream_bytes.
    empty_dict.clear();
    let r6 = doc.allocate_object(Object::Integer(123)).unwrap();
    assert_eq!(doc.resolve_stream_bytes(r6).unwrap(), None);

    let out = doc.write_incremental().unwrap();
    assert_eq!(&out[..pdf.len()], pdf.as_slice());

    let mut reparsed = Document::parse(&out).unwrap();
    assert_eq!(
        reparsed.resolve_stream_bytes(ObjectRef::new(2, 0)).unwrap(),
        Some(new_payload.as_slice())
    );
    assert_eq!(
        reparsed
            .object(ObjectRef::new(2, 0))
            .unwrap()
            .dict_get(b"Length"),
        Some(&Object::Integer(new_payload.len() as i64))
    );
    assert_eq!(
        reparsed
            .object(ObjectRef::new(2, 0))
            .unwrap()
            .dict_get(b"Filter"),
        Some(&Object::Name(b"FlateDecode".to_vec()))
    );
    assert_eq!(
        reparsed.resolve_stream_bytes(ObjectRef::new(3, 0)).unwrap(),
        Some(&[][..])
    );
    assert_eq!(
        reparsed
            .object(ObjectRef::new(3, 0))
            .unwrap()
            .dict_get(b"Length"),
        Some(&Object::Integer(0))
    );
    assert_eq!(
        reparsed.resolve_stream_bytes(r5).unwrap(),
        Some(original_payload.as_slice())
    );
}

#[test]
fn retains_trailer_keys_and_chains_prev_across_three_revisions() {
    let bodies: Vec<&[u8]> = vec![b"<< /Type /Catalog /V 1 >>", b"<< /Title (Doc) >>", b"(v1)"];
    let pdf = build_fixture_pdf(
        &bodies,
        "/Info 2 0 R /ID [<01020304> <AABBCCDD>]",
        "\n",
        true,
    );
    let orig_doc = Document::parse(&pdf).unwrap();
    let xref0 = orig_doc.revisions()[0].xref_offset;
    assert_eq!(
        orig_doc.id(),
        Some(&[vec![0x01, 0x02, 0x03, 0x04], vec![0xAA, 0xBB, 0xCC, 0xDD]])
    );
    assert_eq!(orig_doc.info(), Some(ObjectRef::new(2, 0)));

    // Revision 2: edit object 3.
    let mut rev1 = orig_doc;
    rev1.set_object(ObjectRef::new(3, 0), Object::String(b"v2".to_vec()))
        .unwrap();
    let bytes_rev2 = rev1.write_incremental().unwrap();
    let mut rev2 = Document::parse(&bytes_rev2).unwrap();
    let xref1 = rev2.revisions()[0].xref_offset;
    assert_eq!(rev2.revisions().len(), 2);
    assert_eq!(rev2.trailer().prev, Some(xref0));
    assert_eq!(rev2.trailer().root, Some(ObjectRef::new(1, 0)));
    assert_eq!(rev2.trailer().info, Some(ObjectRef::new(2, 0)));
    assert_eq!(
        rev2.trailer().id.as_ref(),
        Some(&[vec![0x01, 0x02, 0x03, 0x04], vec![0xAA, 0xBB, 0xCC, 0xDD]])
    );

    // Revision 3: edit object 3 again and allocate object 4.
    rev2.set_object(ObjectRef::new(3, 0), Object::String(b"v3".to_vec()))
        .unwrap();
    let r4 = rev2.allocate_object(Object::Integer(42)).unwrap();
    let bytes_rev3 = rev2.write_incremental().unwrap();

    // Original source bytes remain an exact prefix through all revisions.
    assert_eq!(&bytes_rev3[..pdf.len()], pdf.as_slice());
    assert_eq!(&bytes_rev3[..bytes_rev2.len()], bytes_rev2.as_slice());

    let mut rev3 = Document::parse(&bytes_rev3).unwrap();
    assert_eq!(rev3.revisions().len(), 3);
    assert_eq!(rev3.revisions()[0].trailer.prev, Some(xref1));
    assert_eq!(rev3.revisions()[1].trailer.prev, Some(xref0));
    assert_eq!(rev3.revisions()[2].trailer.prev, None);
    assert_eq!(rev3.root(), Some(ObjectRef::new(1, 0)));
    assert_eq!(rev3.info(), Some(ObjectRef::new(2, 0)));
    assert_eq!(
        rev3.id(),
        Some(&[vec![0x01, 0x02, 0x03, 0x04], vec![0xAA, 0xBB, 0xCC, 0xDD]])
    );
    assert_eq!(
        rev3.object(ObjectRef::new(3, 0)).unwrap(),
        &Object::String(b"v3".to_vec())
    );
    assert_eq!(rev3.object(r4).unwrap(), &Object::Integer(42));
}

#[test]
fn inherits_trailer_keys_from_older_revisions_and_handles_minimal_trailer() {
    // Older revision defines /Root, /Info, /ID; newer revision omits them.
    let mut pdf = b"%PDF-1.4\n".to_vec();
    let o1 = append_obj(&mut pdf, 1, 0, "<< /Type /Catalog >>", "\n");
    let o2 = append_obj(&mut pdf, 2, 0, "<< /Author (Test) >>", "\n");
    let o3 = append_obj(&mut pdf, 3, 0, "(old)", "\n");
    let xref0 = append_xref_and_eof(
        &mut pdf,
        &[SubsectionSpec {
            first: 0,
            entries: vec![
                EntrySpec::Free {
                    next_free: 0,
                    gen: 65535,
                },
                EntrySpec::InUse { offset: o1, gen: 0 },
                EntrySpec::InUse { offset: o2, gen: 0 },
                EntrySpec::InUse { offset: o3, gen: 0 },
            ],
        }],
        "/Size 4 /Root 1 0 R /Info 2 0 R /ID [<0A> <0B>]",
        "\n",
        true,
    );
    let o3_v2 = append_obj(&mut pdf, 3, 0, "(mid)", "\n");
    append_xref_and_eof(
        &mut pdf,
        &[SubsectionSpec {
            first: 3,
            entries: vec![EntrySpec::InUse {
                offset: o3_v2,
                gen: 0,
            }],
        }],
        &format!("/Size 4 /Prev {xref0}"),
        "\n",
        true,
    );

    let mut doc = Document::parse(&pdf).unwrap();
    doc.set_object(ObjectRef::new(3, 0), Object::String(b"new".to_vec()))
        .unwrap();
    let out = doc.write_incremental().unwrap();
    let reparsed = Document::parse(&out).unwrap();
    assert_eq!(reparsed.trailer().root, Some(ObjectRef::new(1, 0)));
    assert_eq!(reparsed.trailer().info, Some(ObjectRef::new(2, 0)));
    assert_eq!(reparsed.trailer().id, Some([vec![0x0A], vec![0x0B]]));

    // Trailer with only /Size (no optional /Root, /Info, /ID).
    let mut minimal = b"%PDF-1.4\n".to_vec();
    let m1 = append_obj(&mut minimal, 1, 0, "1", "\n");
    append_xref_and_eof(
        &mut minimal,
        &[SubsectionSpec {
            first: 0,
            entries: vec![
                EntrySpec::Free {
                    next_free: 0,
                    gen: 65535,
                },
                EntrySpec::InUse { offset: m1, gen: 0 },
            ],
        }],
        "/Size 2",
        "\n",
        true,
    );
    let mut mdoc = Document::parse(&minimal).unwrap();
    mdoc.set_object(ObjectRef::new(1, 0), Object::Integer(2))
        .unwrap();
    let mout = mdoc.write_incremental().unwrap();
    let mut mreparsed = Document::parse(&mout).unwrap();
    assert_eq!(mreparsed.trailer().root, None);
    assert_eq!(mreparsed.trailer().info, None);
    assert_eq!(mreparsed.trailer().id, None);
    assert_eq!(
        mreparsed.object(ObjectRef::new(1, 0)).unwrap(),
        &Object::Integer(2)
    );
}

#[test]
fn preserves_nonzero_generation_number() {
    let mut pdf = b"%PDF-1.4\n".to_vec();
    let o1 = append_obj(&mut pdf, 1, 0, "<< /Type /Catalog >>", "\n");
    let o2 = append_obj(&mut pdf, 2, 3, "(gen3)", "\n");
    append_xref_and_eof(
        &mut pdf,
        &[SubsectionSpec {
            first: 0,
            entries: vec![
                EntrySpec::Free {
                    next_free: 0,
                    gen: 65535,
                },
                EntrySpec::InUse { offset: o1, gen: 0 },
                EntrySpec::InUse { offset: o2, gen: 3 },
            ],
        }],
        "/Size 3 /Root 1 0 R",
        "\n",
        true,
    );

    let mut doc = Document::parse(&pdf).unwrap();
    doc.set_object(
        ObjectRef::new(2, 3),
        Object::String(b"gen3-updated".to_vec()),
    )
    .unwrap();
    let out = doc.write_incremental().unwrap();
    let mut reparsed = Document::parse(&out).unwrap();
    assert!(matches!(
        reparsed.xref_entry(2),
        Some(XrefEntry::InUse { generation: 3, offset }) if offset >= pdf.len()
    ));
    assert_eq!(
        reparsed.object(ObjectRef::new(2, 3)).unwrap(),
        &Object::String(b"gen3-updated".to_vec())
    );
    assert!(matches!(
        reparsed.object(ObjectRef::new(2, 0)),
        Err(PdfError::GenerationMismatch {
            obj_num: 2,
            requested: 0,
            actual: 3,
        })
    ));
}

#[test]
fn output_is_deterministic_regardless_of_edit_order() {
    let pdf = build_fixture_pdf(&[b"<< >>", b"1", b"2", b"3"], "", "\n", true);
    let mut a = Document::parse(&pdf).unwrap();
    a.set_object(ObjectRef::new(2, 0), Object::Integer(20))
        .unwrap();
    a.set_object(ObjectRef::new(3, 0), Object::Integer(30))
        .unwrap();
    a.set_object(ObjectRef::new(4, 0), Object::Integer(40))
        .unwrap();

    let mut b = Document::parse(&pdf).unwrap();
    b.set_object(ObjectRef::new(4, 0), Object::Integer(40))
        .unwrap();
    b.set_object(ObjectRef::new(2, 0), Object::Integer(20))
        .unwrap();
    b.set_object(ObjectRef::new(3, 0), Object::Integer(30))
        .unwrap();

    let out_a1 = a.write_incremental().unwrap();
    let out_a2 = a.write_incremental().unwrap();
    let out_b = b.write_incremental().unwrap();

    assert_eq!(out_a1, out_a2);
    assert_eq!(out_a1, out_b);
}

#[test]
fn set_object_rejects_invalid_references_and_generations() {
    let mut pdf = b"%PDF-1.4\n".to_vec();
    let o1 = append_obj(&mut pdf, 1, 0, "<< /Type /Catalog >>", "\n");
    let o2 = append_obj(&mut pdf, 2, 2, "10", "\n");
    append_xref_and_eof(
        &mut pdf,
        &[SubsectionSpec {
            first: 0,
            entries: vec![
                EntrySpec::Free {
                    next_free: 3,
                    gen: 65535,
                },
                EntrySpec::InUse { offset: o1, gen: 0 },
                EntrySpec::InUse { offset: o2, gen: 2 },
                EntrySpec::Free {
                    next_free: 0,
                    gen: 1,
                },
            ],
        }],
        "/Size 4 /Root 1 0 R",
        "\n",
        true,
    );

    let mut doc = Document::parse(&pdf).unwrap();

    // Object 0 is reserved.
    assert!(matches!(
        doc.set_object(ObjectRef::new(0, 0), Object::Null),
        Err(PdfError::Serialization(_))
    ));

    // u32::MAX overflows trailer /Size.
    assert!(matches!(
        doc.set_object(ObjectRef::new(u32::MAX, 0), Object::Null),
        Err(PdfError::Serialization(_))
    ));

    // Free object entry.
    assert!(matches!(
        doc.set_object(ObjectRef::new(3, 1), Object::Null),
        Err(PdfError::FreeObject {
            requested,
            entry_generation: 1,
        }) if requested == ObjectRef::new(3, 1)
    ));

    // Generation mismatch against existing in-use object.
    assert!(matches!(
        doc.set_object(ObjectRef::new(2, 0), Object::Null),
        Err(PdfError::GenerationMismatch {
            obj_num: 2,
            requested: 0,
            actual: 2,
        })
    ));

    // Non-zero generation on new object number.
    assert!(matches!(
        doc.set_object(ObjectRef::new(10, 1), Object::Null),
        Err(PdfError::GenerationMismatch {
            obj_num: 10,
            requested: 1,
            actual: 0,
        })
    ));

    // Generation mismatch against pending edit.
    doc.set_object(ObjectRef::new(10, 0), Object::Integer(1))
        .unwrap();
    assert!(matches!(
        doc.set_object(ObjectRef::new(10, 2), Object::Integer(2)),
        Err(PdfError::GenerationMismatch {
            obj_num: 10,
            requested: 2,
            actual: 0,
        })
    ));
    assert!(matches!(
        doc.object(ObjectRef::new(10, 2)),
        Err(PdfError::GenerationMismatch {
            obj_num: 10,
            requested: 2,
            actual: 0,
        })
    ));
    assert!(matches!(
        doc.resolve_stream_bytes(ObjectRef::new(10, 2)),
        Err(PdfError::GenerationMismatch {
            obj_num: 10,
            requested: 2,
            actual: 0,
        })
    ));
}

#[test]
fn write_incremental_rejects_unsupported_values_ranges_and_streams() {
    let pdf = build_fixture_pdf(&[b"<< /Type /Catalog >>", b"1"], "", "\n", true);

    // Non-finite real numbers.
    for bad_real in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
        let mut doc = Document::parse(&pdf).unwrap();
        doc.set_object(ObjectRef::new(2, 0), Object::Real(bad_real))
            .unwrap();
        assert!(matches!(
            doc.write_incremental(),
            Err(PdfError::Serialization(_))
        ));
    }

    // Name containing NUL byte.
    let mut doc = Document::parse(&pdf).unwrap();
    doc.set_object(ObjectRef::new(2, 0), Object::Name(b"a\0b".to_vec()))
        .unwrap();
    assert!(matches!(
        doc.write_incremental(),
        Err(PdfError::Serialization(_))
    ));

    // Dictionary key containing NUL byte.
    let mut doc = Document::parse(&pdf).unwrap();
    let mut dict = Dictionary::new();
    dict.insert(b"bad\0key".to_vec(), Object::Null);
    doc.set_object(ObjectRef::new(2, 0), Object::Dictionary(dict))
        .unwrap();
    assert!(matches!(
        doc.write_incremental(),
        Err(PdfError::Serialization(_))
    ));

    // Nested stream inside Array and Dictionary.
    let sample_stream = Object::Stream(Stream {
        dict: Dictionary::new(),
        data: StreamData::Owned(b"x".to_vec()),
    });
    let mut doc = Document::parse(&pdf).unwrap();
    doc.set_object(
        ObjectRef::new(2, 0),
        Object::Array(vec![sample_stream.clone()]),
    )
    .unwrap();
    assert!(matches!(
        doc.write_incremental(),
        Err(PdfError::Serialization(_))
    ));

    let mut doc = Document::parse(&pdf).unwrap();
    let mut dict = Dictionary::new();
    dict.insert(b"S".to_vec(), sample_stream);
    doc.set_object(ObjectRef::new(2, 0), Object::Dictionary(dict))
        .unwrap();
    assert!(matches!(
        doc.write_incremental(),
        Err(PdfError::Serialization(_))
    ));

    // Nesting depth exceeding MAX_NESTING_DEPTH (64).
    let mut deep = Object::Null;
    for _ in 0..=64 {
        deep = Object::Array(vec![deep]);
    }
    let mut doc = Document::parse(&pdf).unwrap();
    doc.set_object(ObjectRef::new(2, 0), deep).unwrap();
    assert!(matches!(
        doc.write_incremental(),
        Err(PdfError::Serialization(msg)) if msg.contains("nesting depth")
    ));

    // Out-of-bounds and inverted StreamData::SourceRange.
    for bad_range in [0..pdf.len() + 1, 10..5] {
        let mut doc = Document::parse(&pdf).unwrap();
        doc.set_object(
            ObjectRef::new(2, 0),
            Object::Stream(Stream {
                dict: Dictionary::new(),
                data: StreamData::SourceRange(bad_range),
            }),
        )
        .unwrap();
        assert!(matches!(
            doc.write_incremental(),
            Err(PdfError::Serialization(_))
        ));
    }

    // Negative and non-integer/non-ref stream /Length.
    for bad_len in [
        Object::Integer(-1),
        Object::Bool(true),
        Object::Name(b"x".to_vec()),
    ] {
        let mut doc = Document::parse(&pdf).unwrap();
        let mut dict = Dictionary::new();
        dict.insert(b"Length".to_vec(), bad_len);
        doc.set_object(
            ObjectRef::new(2, 0),
            Object::Stream(Stream {
                dict,
                data: StreamData::Owned(b"abc".to_vec()),
            }),
        )
        .unwrap();
        assert!(matches!(
            doc.write_incremental(),
            Err(PdfError::Serialization(_))
        ));
    }

    // Unsupported /Type /ObjStm and /Type /XRef streams.
    for (type_name, expected) in [
        (b"ObjStm".as_slice(), UnsupportedFeature::ObjectStream),
        (b"XRef".as_slice(), UnsupportedFeature::XrefStream),
    ] {
        let mut doc = Document::parse(&pdf).unwrap();
        let mut dict = Dictionary::new();
        dict.insert(b"Type".to_vec(), Object::Name(type_name.to_vec()));
        doc.set_object(
            ObjectRef::new(2, 0),
            Object::Stream(Stream {
                dict,
                data: StreamData::Owned(Vec::new()),
            }),
        )
        .unwrap();
        assert_eq!(
            doc.write_incremental(),
            Err(PdfError::Unsupported(expected))
        );
    }
}

#[test]
fn malformed_trailer_id_is_rejected() {
    for bad_id in [
        "/ID 123",
        "/ID [<01>]",
        "/ID [<01> <02> <03>]",
        "/ID [<01> 2]",
        "/ID [<01> <02>] extra",
    ] {
        let pdf = build_fixture_pdf(&[b"<< /Type /Catalog >>"], bad_id, "\n", true);
        assert!(
            matches!(Document::parse(&pdf), Err(PdfError::InvalidTrailer(_))),
            "expected InvalidTrailer for {bad_id}"
        );
    }
}
