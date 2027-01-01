use gopdf_pdf::{Document, ObjectRef, PdfError, PdfHeader, UnsupportedFeature, XrefEntry};

#[derive(Clone, Copy)]
enum EntrySpec {
    InUse { offset: usize, gen: u16 },
    Free { next_free: u32, gen: u16 },
}

struct SubsectionSpec {
    first: u32,
    entries: Vec<EntrySpec>,
}

fn format_xref_section(subsections: &[SubsectionSpec], trailer_body: &str, eol: &str) -> String {
    let mut out = format!("xref{eol}");
    for sub in subsections {
        out.push_str(&format!("{} {}{eol}", sub.first, sub.entries.len()));
        for entry in &sub.entries {
            match *entry {
                EntrySpec::InUse { offset, gen } => {
                    if eol == "\r\n" {
                        out.push_str(&format!("{offset:010} {gen:05} n\r\n"));
                    } else {
                        out.push_str(&format!("{offset:010} {gen:05} n \n"));
                    }
                }
                EntrySpec::Free { next_free, gen } => {
                    if eol == "\r\n" {
                        out.push_str(&format!("{next_free:010} {gen:05} f\r\n"));
                    } else {
                        out.push_str(&format!("{next_free:010} {gen:05} f \n"));
                    }
                }
            }
        }
    }
    out.push_str(&format!("trailer{eol}<< {trailer_body} >>{eol}"));
    out
}

fn append_obj(buf: &mut Vec<u8>, obj_num: u32, gen: u16, body: &str, eol: &str) -> usize {
    let offset = buf.len();
    buf.extend_from_slice(format!("{obj_num} {gen} obj{eol}{body}{eol}endobj{eol}").as_bytes());
    offset
}

fn append_xref_and_eof(
    buf: &mut Vec<u8>,
    subsections: &[SubsectionSpec],
    trailer_body: &str,
    eol: &str,
) -> usize {
    let xref_offset = buf.len();
    buf.extend_from_slice(format_xref_section(subsections, trailer_body, eol).as_bytes());
    buf.extend_from_slice(format!("startxref{eol}{xref_offset}{eol}%%EOF{eol}").as_bytes());
    xref_offset
}

fn build_single_revision_pdf(version: &str, eol: &str) -> (Vec<u8>, usize) {
    let mut pdf = format!("%PDF-{version}{eol}").into_bytes();
    let o1 = append_obj(&mut pdf, 1, 0, "<< /Type /Catalog /Pages 2 0 R >>", eol);
    let o2 = append_obj(
        &mut pdf,
        2,
        0,
        "<< /Type /Pages /Count 1 /Kids [ 3 0 R ] >>",
        eol,
    );
    let o3 = append_obj(
        &mut pdf,
        3,
        0,
        "<< /Type /Page /MediaBox [0 0 612 792] /Title (Hello (PDF) \\\\ world) >>",
        eol,
    );
    let stream_data = b"BT /F1 12 Tf endobj\nET";
    let o4 = append_obj(
        &mut pdf,
        4,
        0,
        &format!(
            "<< /Length {} >>{eol}stream{eol}{}{eol}endstream",
            stream_data.len(),
            std::str::from_utf8(stream_data).unwrap()
        ),
        eol,
    );
    let o5 = append_obj(
        &mut pdf,
        5,
        0,
        "[ 1 -2.5 true false null (hi) <0a1B> ]",
        eol,
    );
    let xref_offset = append_xref_and_eof(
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
                EntrySpec::InUse { offset: o4, gen: 0 },
                EntrySpec::InUse { offset: o5, gen: 0 },
            ],
        }],
        "/Size 6 /Root 1 0 R /Info 3 0 R /ID [ <0123456789ABCDEF> (abc\\)def) ]",
        eol,
    );
    (pdf, xref_offset)
}

#[test]
fn single_revision_lf_and_crlf() {
    for (version, eol) in [("1.4", "\n"), ("1.7", "\r\n")] {
        let (pdf, xref_offset) = build_single_revision_pdf(version, eol);
        let mut doc = Document::parse(&pdf).expect("valid classic PDF");

        let expected_minor = if version == "1.4" { 4 } else { 7 };
        assert_eq!(
            doc.header(),
            PdfHeader {
                major: 1,
                minor: expected_minor
            }
        );
        assert_eq!(doc.revisions().len(), 1);
        assert_eq!(doc.revisions()[0].xref_offset, xref_offset);
        assert_eq!(doc.trailer().size, 6);
        assert_eq!(doc.root(), Some(ObjectRef::new(1, 0)));
        assert_eq!(doc.trailer().info, Some(ObjectRef::new(3, 0)));
        assert_eq!(doc.cached_object_count(), 0);
        assert_eq!(doc.parse_invocations(), 0);

        let cat_bytes = doc.object_bytes(ObjectRef::new(1, 0)).unwrap();
        assert_eq!(cat_bytes, b"<< /Type /Catalog /Pages 2 0 R >>");

        let stream_raw = doc.resolve_object(ObjectRef::new(4, 0)).unwrap().clone();
        let stream_body = stream_raw.body_bytes(doc.bytes());
        assert!(stream_body.starts_with(b"<< /Length "));
        assert!(stream_body.ends_with(b"endstream"));
        assert!(doc.bytes()[stream_raw.span.clone()].ends_with(b"endobj"));

        let arr = doc.object_bytes(ObjectRef::new(5, 0)).unwrap();
        assert_eq!(arr, b"[ 1 -2.5 true false null (hi) <0a1B> ]");
        assert_eq!(doc.cached_object_count(), 3);
        assert_eq!(doc.parse_invocations(), 3);
    }
}

#[test]
fn multi_revision_prev_chain_shadowing_and_free() {
    let eol = "\n";
    let mut pdf = b"%PDF-1.5\n".to_vec();

    // Revision 1: objects 1, 2, 3
    let r1_o1 = append_obj(&mut pdf, 1, 0, "<< /Type /Catalog /Pages 2 0 R >>", eol);
    let r1_o2 = append_obj(&mut pdf, 2, 0, "<< /V 1 >>", eol);
    let r1_o3 = append_obj(&mut pdf, 3, 0, "(old-3)", eol);
    let xref1 = append_xref_and_eof(
        &mut pdf,
        &[SubsectionSpec {
            first: 0,
            entries: vec![
                EntrySpec::Free {
                    next_free: 0,
                    gen: 65535,
                },
                EntrySpec::InUse {
                    offset: r1_o1,
                    gen: 0,
                },
                EntrySpec::InUse {
                    offset: r1_o2,
                    gen: 0,
                },
                EntrySpec::InUse {
                    offset: r1_o3,
                    gen: 0,
                },
            ],
        }],
        "/Size 4 /Root 1 0 R",
        eol,
    );

    // Revision 2: shadow object 2 (same gen 0) and add object 4
    let r2_o2 = append_obj(&mut pdf, 2, 0, "<< /V 2 >>", eol);
    let r2_o4 = append_obj(&mut pdf, 4, 0, "(added-in-r2)", eol);
    let xref2 = append_xref_and_eof(
        &mut pdf,
        &[
            SubsectionSpec {
                first: 2,
                entries: vec![EntrySpec::InUse {
                    offset: r2_o2,
                    gen: 0,
                }],
            },
            SubsectionSpec {
                first: 4,
                entries: vec![EntrySpec::InUse {
                    offset: r2_o4,
                    gen: 0,
                }],
            },
        ],
        &format!("/Size 5 /Prev {xref1}"),
        eol,
    );

    // Revision 3: shadow object 2 again with incremented gen 1, and free object 3
    let r3_o2 = append_obj(&mut pdf, 2, 1, "<< /V 3 >>", eol);
    let xref3 = append_xref_and_eof(
        &mut pdf,
        &[SubsectionSpec {
            first: 2,
            entries: vec![
                EntrySpec::InUse {
                    offset: r3_o2,
                    gen: 1,
                },
                EntrySpec::Free {
                    next_free: 0,
                    gen: 1,
                },
            ],
        }],
        &format!("/Size 5 /Root 1 0 R /Prev {xref2}"),
        eol,
    );

    let mut doc = Document::parse(&pdf).expect("valid 3-revision PDF");
    assert_eq!(doc.revisions().len(), 3);
    assert_eq!(doc.revisions()[0].xref_offset, xref3);
    assert_eq!(doc.revisions()[0].trailer.prev, Some(xref2));
    assert_eq!(doc.revisions()[1].xref_offset, xref2);
    assert_eq!(doc.revisions()[1].trailer.prev, Some(xref1));
    assert_eq!(doc.revisions()[2].xref_offset, xref1);
    assert_eq!(doc.revisions()[2].trailer.prev, None);

    // Untouched object from rev 1 still resolves.
    assert_eq!(
        doc.object_bytes(ObjectRef::new(1, 0)).unwrap(),
        b"<< /Type /Catalog /Pages 2 0 R >>"
    );
    // New object from rev 2 resolves.
    assert_eq!(
        doc.object_bytes(ObjectRef::new(4, 0)).unwrap(),
        b"(added-in-r2)"
    );
    // Rev 3 gen 1 shadows rev 1 & rev 2 gen 0.
    assert_eq!(
        doc.object_bytes(ObjectRef::new(2, 1)).unwrap(),
        b"<< /V 3 >>"
    );
    assert_eq!(
        doc.resolve_object(ObjectRef::new(2, 0)).unwrap_err(),
        PdfError::GenerationMismatch {
            obj_num: 2,
            requested: 0,
            actual: 1,
        }
    );
    // Rev 3 free entry shadows rev 1 in-use entry; must not resurrect old object 3.
    assert_eq!(
        doc.resolve_object(ObjectRef::new(3, 0)).unwrap_err(),
        PdfError::FreeObject {
            requested: ObjectRef::new(3, 0),
            entry_generation: 1,
        }
    );
    assert!(matches!(
        doc.xref_entry(3),
        Some(XrefEntry::Free {
            next_free: 0,
            generation: 1
        })
    ));
}

#[test]
fn root_falls_back_to_older_revision_when_omitted_in_newest() {
    let eol = "\n";
    let mut pdf = b"%PDF-1.4\n".to_vec();
    let o1 = append_obj(&mut pdf, 1, 0, "<< /Type /Catalog >>", eol);
    let xref1 = append_xref_and_eof(
        &mut pdf,
        &[SubsectionSpec {
            first: 0,
            entries: vec![
                EntrySpec::Free {
                    next_free: 0,
                    gen: 65535,
                },
                EntrySpec::InUse { offset: o1, gen: 0 },
            ],
        }],
        "/Size 2 /Root 1 0 R",
        eol,
    );
    let o2 = append_obj(&mut pdf, 2, 0, "(extra)", eol);
    append_xref_and_eof(
        &mut pdf,
        &[SubsectionSpec {
            first: 2,
            entries: vec![EntrySpec::InUse { offset: o2, gen: 0 }],
        }],
        &format!("/Size 3 /Prev {xref1}"),
        eol,
    );
    let doc = Document::parse(&pdf).unwrap();
    assert_eq!(doc.trailer().root, None);
    assert_eq!(doc.root(), Some(ObjectRef::new(1, 0)));
}

#[test]
fn free_entries_missing_objects_and_generation_mismatch() {
    let (pdf, _) = build_single_revision_pdf("1.4", "\n");
    let mut doc = Document::parse(&pdf).unwrap();

    assert_eq!(
        doc.resolve_object(ObjectRef::new(0, 0)).unwrap_err(),
        PdfError::FreeObject {
            requested: ObjectRef::new(0, 0),
            entry_generation: 65535,
        }
    );
    assert_eq!(
        doc.resolve_object(ObjectRef::new(99, 0)).unwrap_err(),
        PdfError::ObjectNotFound(ObjectRef::new(99, 0))
    );
    assert_eq!(
        doc.resolve_object(ObjectRef::new(1, 2)).unwrap_err(),
        PdfError::GenerationMismatch {
            obj_num: 1,
            requested: 2,
            actual: 0,
        }
    );
}

#[test]
fn object_zero_in_use_and_free_next_out_of_range_rejected() {
    let eol = "\n";
    let mut pdf = b"%PDF-1.4\n".to_vec();
    let o1 = append_obj(&mut pdf, 1, 0, "<< >>", eol);
    append_xref_and_eof(
        &mut pdf,
        &[SubsectionSpec {
            first: 0,
            entries: vec![
                EntrySpec::InUse { offset: o1, gen: 0 },
                EntrySpec::InUse { offset: o1, gen: 0 },
            ],
        }],
        "/Size 2 /Root 1 0 R",
        eol,
    );
    assert!(matches!(
        Document::parse(&pdf),
        Err(PdfError::InvalidXref(_))
    ));

    let mut pdf2 = b"%PDF-1.4\n".to_vec();
    let o1 = append_obj(&mut pdf2, 1, 0, "<< >>", eol);
    append_xref_and_eof(
        &mut pdf2,
        &[SubsectionSpec {
            first: 0,
            entries: vec![
                EntrySpec::Free {
                    next_free: 2,
                    gen: 65535,
                },
                EntrySpec::InUse { offset: o1, gen: 0 },
            ],
        }],
        "/Size 2 /Root 1 0 R",
        eol,
    );
    assert!(matches!(
        Document::parse(&pdf2),
        Err(PdfError::InvalidXref(_))
    ));
}

#[test]
fn malformed_headers_and_startxref() {
    assert!(matches!(
        Document::parse(b""),
        Err(PdfError::InvalidHeader(_))
    ));
    assert!(matches!(
        Document::parse(b"hello world\n"),
        Err(PdfError::InvalidHeader(_))
    ));
    assert!(matches!(
        Document::parse(b"%PDF-x.y\n"),
        Err(PdfError::InvalidHeader(_))
    ));
    assert!(matches!(
        Document::parse(b"%PDF-1.4"),
        Err(PdfError::InvalidHeader(_))
    ));

    assert!(matches!(
        Document::parse(b"%PDF-1.4\nstartxref\n9\n"),
        Err(PdfError::InvalidStartXref(_))
    ));
    assert!(matches!(
        Document::parse(b"%PDF-1.4\n%%EOF\n"),
        Err(PdfError::InvalidStartXref(_))
    ));
    assert!(matches!(
        Document::parse(b"%PDF-1.4\nstartxref\n-5\n%%EOF\n"),
        Err(PdfError::InvalidStartXref(_))
    ));
    assert!(matches!(
        Document::parse(b"%PDF-1.4\nstartxref\nabc\n%%EOF\n"),
        Err(PdfError::InvalidStartXref(_))
    ));
}

#[test]
fn malformed_offsets_rejected() {
    // startxref out of bounds
    let oob_startxref = b"%PDF-1.4\nstartxref\n99999\n%%EOF\n";
    assert!(matches!(
        Document::parse(oob_startxref),
        Err(PdfError::InvalidOffset { obj_num: None, .. })
    ));

    // startxref pointing inside %PDF- header
    let header_startxref = b"%PDF-1.4\nstartxref\n0\n%%EOF\n";
    assert!(matches!(
        Document::parse(header_startxref),
        Err(PdfError::InvalidOffset {
            obj_num: None,
            offset: 0,
            ..
        })
    ));

    // /Prev out of bounds
    let eol = "\n";
    let mut prev_oob = b"%PDF-1.4\n".to_vec();
    let o1 = append_obj(&mut prev_oob, 1, 0, "<< >>", eol);
    append_xref_and_eof(
        &mut prev_oob,
        &[SubsectionSpec {
            first: 0,
            entries: vec![
                EntrySpec::Free {
                    next_free: 0,
                    gen: 65535,
                },
                EntrySpec::InUse { offset: o1, gen: 0 },
            ],
        }],
        "/Size 2 /Root 1 0 R /Prev 99999",
        eol,
    );
    assert!(matches!(
        Document::parse(&prev_oob),
        Err(PdfError::InvalidOffset { obj_num: None, .. })
    ));

    // In-use entry offset inside header
    let mut obj_in_header = b"%PDF-1.4\n".to_vec();
    append_xref_and_eof(
        &mut obj_in_header,
        &[SubsectionSpec {
            first: 0,
            entries: vec![
                EntrySpec::Free {
                    next_free: 0,
                    gen: 65535,
                },
                EntrySpec::InUse { offset: 0, gen: 0 },
            ],
        }],
        "/Size 2 /Root 1 0 R",
        eol,
    );
    assert!(matches!(
        Document::parse(&obj_in_header),
        Err(PdfError::InvalidOffset {
            obj_num: Some(1),
            offset: 0,
            ..
        })
    ));

    // In-use entry offset past EOF
    let mut obj_oob = b"%PDF-1.4\n".to_vec();
    append_xref_and_eof(
        &mut obj_oob,
        &[SubsectionSpec {
            first: 0,
            entries: vec![
                EntrySpec::Free {
                    next_free: 0,
                    gen: 65535,
                },
                EntrySpec::InUse {
                    offset: 99999,
                    gen: 0,
                },
            ],
        }],
        "/Size 2 /Root 1 0 R",
        eol,
    );
    assert!(matches!(
        Document::parse(&obj_oob),
        Err(PdfError::InvalidOffset {
            obj_num: Some(1),
            offset: 99999,
            ..
        })
    ));
}

#[test]
fn cyclic_prev_chains_rejected() {
    let eol = "\n";

    // Self-loop: /Prev points to its own xref offset
    let mut self_loop = b"%PDF-1.4\n".to_vec();
    let o1 = append_obj(&mut self_loop, 1, 0, "<< >>", eol);
    let xref_off = self_loop.len();
    append_xref_and_eof(
        &mut self_loop,
        &[SubsectionSpec {
            first: 0,
            entries: vec![
                EntrySpec::Free {
                    next_free: 0,
                    gen: 65535,
                },
                EntrySpec::InUse { offset: o1, gen: 0 },
            ],
        }],
        &format!("/Size 2 /Root 1 0 R /Prev {xref_off}"),
        eol,
    );
    assert!(matches!(
        Document::parse(&self_loop),
        Err(PdfError::InvalidTrailer(msg)) if msg.contains("cyclic")
    ));

    // 2-node cycle: xref2 -> xref1 -> xref2
    let mut two_cycle = b"%PDF-1.4\n".to_vec();
    let o1 = append_obj(&mut two_cycle, 1, 0, "<< >>", eol);
    let xref1_off = two_cycle.len();
    let placeholder_xref2 = xref1_off + 200; // placeholder patched below
    let sec1 = format_xref_section(
        &[SubsectionSpec {
            first: 0,
            entries: vec![
                EntrySpec::Free {
                    next_free: 0,
                    gen: 65535,
                },
                EntrySpec::InUse { offset: o1, gen: 0 },
            ],
        }],
        &format!("/Size 2 /Root 1 0 R /Prev {placeholder_xref2:06}"),
        eol,
    );
    two_cycle.extend_from_slice(sec1.as_bytes());
    let xref2_off = two_cycle.len();
    let patched = format!("{xref2_off:06}");
    let placeholder = format!("{placeholder_xref2:06}");
    let pos = two_cycle
        .windows(placeholder.len())
        .position(|w| w == placeholder.as_bytes())
        .unwrap();
    two_cycle[pos..pos + patched.len()].copy_from_slice(patched.as_bytes());
    append_xref_and_eof(
        &mut two_cycle,
        &[SubsectionSpec {
            first: 1,
            entries: vec![EntrySpec::InUse { offset: o1, gen: 0 }],
        }],
        &format!("/Size 2 /Prev {xref1_off}"),
        eol,
    );
    assert!(matches!(
        Document::parse(&two_cycle),
        Err(PdfError::InvalidTrailer(msg)) if msg.contains("cyclic")
    ));
}

#[test]
fn malformed_xref_subsections_entries_and_trailers() {
    let eol = "\n";

    // Subsection exceeds /Size
    let mut exceeds_size = b"%PDF-1.4\n".to_vec();
    let o1 = append_obj(&mut exceeds_size, 1, 0, "<< >>", eol);
    append_xref_and_eof(
        &mut exceeds_size,
        &[SubsectionSpec {
            first: 0,
            entries: vec![
                EntrySpec::Free {
                    next_free: 0,
                    gen: 65535,
                },
                EntrySpec::InUse { offset: o1, gen: 0 },
            ],
        }],
        "/Size 1 /Root 1 0 R",
        eol,
    );
    assert!(matches!(
        Document::parse(&exceeds_size),
        Err(PdfError::InvalidXref(_))
    ));

    // Overlapping subsections in same revision
    let mut overlap = b"%PDF-1.4\n".to_vec();
    let o1 = append_obj(&mut overlap, 1, 0, "<< >>", eol);
    append_xref_and_eof(
        &mut overlap,
        &[
            SubsectionSpec {
                first: 0,
                entries: vec![
                    EntrySpec::Free {
                        next_free: 0,
                        gen: 65535,
                    },
                    EntrySpec::InUse { offset: o1, gen: 0 },
                ],
            },
            SubsectionSpec {
                first: 1,
                entries: vec![EntrySpec::InUse { offset: o1, gen: 0 }],
            },
        ],
        "/Size 2 /Root 1 0 R",
        eol,
    );
    assert!(matches!(
        Document::parse(&overlap),
        Err(PdfError::InvalidXref(_))
    ));

    // Bad flag byte
    let mut bad_flag = b"%PDF-1.4\n".to_vec();
    let o1 = append_obj(&mut bad_flag, 1, 0, "<< >>", eol);
    let xref_off = bad_flag.len();
    bad_flag.extend_from_slice(
        format!(
            "xref\n0 2\n0000000000 65535 f \n{o1:010} 00000 x \ntrailer\n<< /Size 2 /Root 1 0 R >>\nstartxref\n{xref_off}\n%%EOF\n"
        )
        .as_bytes(),
    );
    assert!(matches!(
        Document::parse(&bad_flag),
        Err(PdfError::InvalidXref(_))
    ));

    // Generation > 65535
    let mut bad_gen = b"%PDF-1.4\n".to_vec();
    let o1 = append_obj(&mut bad_gen, 1, 0, "<< >>", eol);
    let xref_off = bad_gen.len();
    bad_gen.extend_from_slice(
        format!(
            "xref\n0 2\n0000000000 65535 f \n{o1:010} 70000 n \ntrailer\n<< /Size 2 /Root 1 0 R >>\nstartxref\n{xref_off}\n%%EOF\n"
        )
        .as_bytes(),
    );
    assert!(matches!(
        Document::parse(&bad_gen),
        Err(PdfError::InvalidXref(_))
    ));

    // Truncated xref table
    let truncated =
        b"%PDF-1.4\n1 0 obj\n<<>>\nendobj\nxref\n0 2\n0000000000 65535 f \nstartxref\n29\n%%EOF\n";
    assert!(matches!(
        Document::parse(truncated),
        Err(PdfError::InvalidXref(_))
    ));

    // Missing /Size in trailer
    let mut missing_size = b"%PDF-1.4\n".to_vec();
    let o1 = append_obj(&mut missing_size, 1, 0, "<< >>", eol);
    append_xref_and_eof(
        &mut missing_size,
        &[SubsectionSpec {
            first: 0,
            entries: vec![
                EntrySpec::Free {
                    next_free: 0,
                    gen: 65535,
                },
                EntrySpec::InUse { offset: o1, gen: 0 },
            ],
        }],
        "/Root 1 0 R",
        eol,
    );
    assert!(matches!(
        Document::parse(&missing_size),
        Err(PdfError::InvalidTrailer(_))
    ));

    // Malformed trailer dict
    let mut bad_trailer = b"%PDF-1.4\n".to_vec();
    let o1 = append_obj(&mut bad_trailer, 1, 0, "<< >>", eol);
    let xref_off = bad_trailer.len();
    bad_trailer.extend_from_slice(
        format!(
            "xref\n0 2\n0000000000 65535 f \n{o1:010} 00000 n \ntrailer\n<< /Size 2\nstartxref\n{xref_off}\n%%EOF\n"
        )
        .as_bytes(),
    );
    assert!(matches!(
        Document::parse(&bad_trailer),
        Err(PdfError::InvalidTrailer(_))
    ));

    // Invalid /Root type
    let mut bad_root = b"%PDF-1.4\n".to_vec();
    let o1 = append_obj(&mut bad_root, 1, 0, "<< >>", eol);
    append_xref_and_eof(
        &mut bad_root,
        &[SubsectionSpec {
            first: 0,
            entries: vec![
                EntrySpec::Free {
                    next_free: 0,
                    gen: 65535,
                },
                EntrySpec::InUse { offset: o1, gen: 0 },
            ],
        }],
        "/Size 2 /Root /NotARef",
        eol,
    );
    assert!(matches!(
        Document::parse(&bad_root),
        Err(PdfError::InvalidTrailer(_))
    ));
}

#[test]
fn unsupported_features_return_typed_errors() {
    let eol = "\n";

    // Encrypted trailer (indirect ref)
    let mut enc_ref = b"%PDF-1.4\n".to_vec();
    let o1 = append_obj(&mut enc_ref, 1, 0, "<< >>", eol);
    append_xref_and_eof(
        &mut enc_ref,
        &[SubsectionSpec {
            first: 0,
            entries: vec![
                EntrySpec::Free {
                    next_free: 0,
                    gen: 65535,
                },
                EntrySpec::InUse { offset: o1, gen: 0 },
            ],
        }],
        "/Size 2 /Root 1 0 R /Encrypt 3 0 R",
        eol,
    );
    assert_eq!(
        Document::parse(&enc_ref).unwrap_err(),
        PdfError::Unsupported(UnsupportedFeature::EncryptedPdf)
    );

    // Encrypted trailer (inline dict)
    let mut enc_inline = b"%PDF-1.4\n".to_vec();
    let o1 = append_obj(&mut enc_inline, 1, 0, "<< >>", eol);
    append_xref_and_eof(
        &mut enc_inline,
        &[SubsectionSpec {
            first: 0,
            entries: vec![
                EntrySpec::Free {
                    next_free: 0,
                    gen: 65535,
                },
                EntrySpec::InUse { offset: o1, gen: 0 },
            ],
        }],
        "/Size 2 /Root 1 0 R /Encrypt << /Filter /Standard >>",
        eol,
    );
    assert_eq!(
        Document::parse(&enc_inline).unwrap_err(),
        PdfError::Unsupported(UnsupportedFeature::EncryptedPdf)
    );

    // Hybrid trailer with /XRefStm
    let mut hybrid = b"%PDF-1.5\n".to_vec();
    let o1 = append_obj(&mut hybrid, 1, 0, "<< >>", eol);
    append_xref_and_eof(
        &mut hybrid,
        &[SubsectionSpec {
            first: 0,
            entries: vec![
                EntrySpec::Free {
                    next_free: 0,
                    gen: 65535,
                },
                EntrySpec::InUse { offset: o1, gen: 0 },
            ],
        }],
        "/Size 2 /Root 1 0 R /XRefStm 123",
        eol,
    );
    assert_eq!(
        Document::parse(&hybrid).unwrap_err(),
        PdfError::Unsupported(UnsupportedFeature::XrefStream)
    );

    // XRef stream at startxref
    let mut xref_stm = b"%PDF-1.5\n".to_vec();
    let stm_off = append_obj(
        &mut xref_stm,
        10,
        0,
        "<< /Type /XRef /Size 11 /W [1 2 1] /Length 4 >>\nstream\n\x00\x00\x00\x00\nendstream",
        eol,
    );
    xref_stm.extend_from_slice(format!("startxref\n{stm_off}\n%%EOF\n").as_bytes());
    assert_eq!(
        Document::parse(&xref_stm).unwrap_err(),
        PdfError::Unsupported(UnsupportedFeature::XrefStream)
    );

    // Object stream (/Type /ObjStm) resolved lazily
    let mut obj_stm_pdf = b"%PDF-1.5\n".to_vec();
    let o1 = append_obj(&mut obj_stm_pdf, 1, 0, "<< /Type /Catalog >>", eol);
    let o2 = append_obj(
        &mut obj_stm_pdf,
        2,
        0,
        "<< /Type /ObjStm /N 1 /First 4 /Length 4 >>\nstream\n3 0 \nendstream",
        eol,
    );
    append_xref_and_eof(
        &mut obj_stm_pdf,
        &[SubsectionSpec {
            first: 0,
            entries: vec![
                EntrySpec::Free {
                    next_free: 0,
                    gen: 65535,
                },
                EntrySpec::InUse { offset: o1, gen: 0 },
                EntrySpec::InUse { offset: o2, gen: 0 },
            ],
        }],
        "/Size 3 /Root 1 0 R",
        eol,
    );
    let mut doc = Document::parse(&obj_stm_pdf).expect("ObjStm not parsed eagerly");
    assert_eq!(
        doc.object_bytes(ObjectRef::new(1, 0)).unwrap(),
        b"<< /Type /Catalog >>"
    );
    assert_eq!(
        doc.resolve_object(ObjectRef::new(2, 0)).unwrap_err(),
        PdfError::Unsupported(UnsupportedFeature::ObjectStream)
    );
}

#[test]
fn lazy_resolution_caches_only_successes_and_skips_unreachable_corrupt_objects() {
    let eol = "\n";
    let mut pdf = b"%PDF-1.4\n".to_vec();
    let o1 = append_obj(&mut pdf, 1, 0, "<< /Type /Catalog >>", eol);
    let o2_garbage = pdf.len();
    pdf.extend_from_slice(b"GARBAGE NOT AN OBJECT\n");
    let o3_mismatch = append_obj(&mut pdf, 99, 0, "(wrong header)", eol);
    let o4_missing_endobj = pdf.len();
    pdf.extend_from_slice(b"4 0 obj\n(no endobj here)\n");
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
                EntrySpec::InUse {
                    offset: o2_garbage,
                    gen: 0,
                },
                EntrySpec::InUse {
                    offset: o3_mismatch,
                    gen: 0,
                },
                EntrySpec::InUse {
                    offset: o4_missing_endobj,
                    gen: 0,
                },
            ],
        }],
        "/Size 5 /Root 1 0 R",
        eol,
    );

    let mut doc = Document::parse(&pdf).expect("parse must not eagerly inspect objects");
    assert_eq!(doc.cached_object_count(), 0);
    assert_eq!(doc.parse_invocations(), 0);

    // First resolve parses and caches object 1.
    assert_eq!(
        doc.object_bytes(ObjectRef::new(1, 0)).unwrap(),
        b"<< /Type /Catalog >>"
    );
    assert_eq!(doc.cached_object_count(), 1);
    assert_eq!(doc.parse_invocations(), 1);
    assert!(doc.cached_object(ObjectRef::new(1, 0)).is_some());

    // Second resolve serves from cache without re-parsing.
    assert_eq!(
        doc.object_bytes(ObjectRef::new(1, 0)).unwrap(),
        b"<< /Type /Catalog >>"
    );
    assert_eq!(doc.cached_object_count(), 1);
    assert_eq!(doc.parse_invocations(), 1);

    // Corrupt objects fail only when requested and are never cached.
    assert!(matches!(
        doc.resolve_object(ObjectRef::new(2, 0)),
        Err(PdfError::InvalidObject {
            reference,
            ..
        }) if reference == ObjectRef::new(2, 0)
    ));
    assert!(matches!(
        doc.resolve_object(ObjectRef::new(3, 0)),
        Err(PdfError::InvalidObject {
            reference,
            ..
        }) if reference == ObjectRef::new(3, 0)
    ));
    assert!(matches!(
        doc.resolve_object(ObjectRef::new(4, 0)),
        Err(PdfError::InvalidObject {
            reference,
            ..
        }) if reference == ObjectRef::new(4, 0)
    ));
    assert_eq!(doc.cached_object_count(), 1);
    assert_eq!(doc.parse_invocations(), 4);
}

#[test]
fn delimiter_like_bytes_in_strings_and_streams_do_not_truncate_object() {
    let eol = "\n";
    let mut pdf = b"%PDF-1.4\n".to_vec();
    let o1 = append_obj(&mut pdf, 1, 0, "(hello endobj (nested) \\) world)", eol);
    let payload = b"prefix\nendobj\nendstream\nsuffix";
    let o2 = append_obj(
        &mut pdf,
        2,
        0,
        &format!(
            "<< /Length {} >>\nstream\n{}\nendstream",
            payload.len(),
            std::str::from_utf8(payload).unwrap()
        ),
        eol,
    );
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
                EntrySpec::InUse { offset: o2, gen: 0 },
            ],
        }],
        "/Size 3 /Root 1 0 R",
        eol,
    );

    let mut doc = Document::parse(&pdf).unwrap();
    assert_eq!(
        doc.object_bytes(ObjectRef::new(1, 0)).unwrap(),
        b"(hello endobj (nested) \\) world)"
    );
    let stream_bytes = doc.object_bytes(ObjectRef::new(2, 0)).unwrap();
    assert!(stream_bytes.windows(payload.len()).any(|w| w == payload));
    assert!(stream_bytes.ends_with(b"endstream"));
}
