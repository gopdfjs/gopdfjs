use std::collections::BTreeMap;

use gopdf_pdf::{Document, Object, ObjectRef, PdfError, Stream, StreamData, UnsupportedFeature};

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
    buf.extend_from_slice(
        format!("trailer{eol}<< {trailer_body} >>{eol}startxref{eol}{xref_offset}{eol}%%EOF{eol}")
            .as_bytes(),
    );
    xref_offset
}

fn build_single_obj_pdf(body: &[u8]) -> Document {
    let mut pdf = b"%PDF-1.4\n".to_vec();
    let o1 = append_obj_bytes(&mut pdf, 1, 0, body, "\n");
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
            ],
        }],
        "/Size 2 /Root 1 0 R",
        "\n",
    );
    Document::parse(&pdf).expect("valid wrapper PDF")
}

fn build_multi_obj_pdf(bodies: &[&[u8]]) -> Document {
    let mut pdf = b"%PDF-1.4\n".to_vec();
    let mut entries = vec![EntrySpec::Free {
        next_free: 0,
        gen: 65535,
    }];
    for (idx, body) in bodies.iter().enumerate() {
        let obj_num = (idx + 1) as u32;
        let off = append_obj_bytes(&mut pdf, obj_num, 0, body, "\n");
        entries.push(EntrySpec::InUse {
            offset: off,
            gen: 0,
        });
    }
    let size = bodies.len() + 1;
    append_xref_and_eof(
        &mut pdf,
        &[SubsectionSpec { first: 0, entries }],
        &format!("/Size {size} /Root 1 0 R"),
        "\n",
    );
    Document::parse(&pdf).expect("valid multi-object PDF")
}

fn assert_invalid_object(mut doc: Document, reference: ObjectRef, msg_substring: &str) {
    let err = doc
        .object(reference)
        .expect_err("expected invalid object error");
    match err {
        PdfError::InvalidObject {
            reference: got_ref,
            detail,
            ..
        } => {
            assert_eq!(got_ref, reference);
            assert!(
                detail.contains(msg_substring),
                "expected detail containing '{msg_substring}', got: '{detail}'"
            );
        }
        other => panic!("expected InvalidObject({msg_substring}), got {other:?}"),
    }
    assert_eq!(doc.cached_value(reference), None);
}

#[test]
fn parse_scalars_null_bool_numbers() {
    let bodies: &[&[u8]] = &[
        b"null",
        b"true",
        b"false",
        b"0",
        b"+12",
        b"-42",
        b"9223372036854775807",
        b"-9223372036854775808",
        b".5",
        b"4.",
        b"-.002",
        b"+123.6",
    ];
    let mut doc = build_multi_obj_pdf(bodies);

    assert!(doc.object(ObjectRef::new(1, 0)).unwrap().is_null());
    assert_eq!(
        doc.object(ObjectRef::new(2, 0)).unwrap().as_bool(),
        Some(true)
    );
    assert_eq!(
        doc.object(ObjectRef::new(3, 0)).unwrap().as_bool(),
        Some(false)
    );
    assert_eq!(doc.object(ObjectRef::new(4, 0)).unwrap().as_i64(), Some(0));
    assert_eq!(doc.object(ObjectRef::new(5, 0)).unwrap().as_i64(), Some(12));
    assert_eq!(
        doc.object(ObjectRef::new(6, 0)).unwrap().as_i64(),
        Some(-42)
    );
    assert_eq!(
        doc.object(ObjectRef::new(7, 0)).unwrap().as_i64(),
        Some(i64::MAX)
    );
    assert_eq!(
        doc.object(ObjectRef::new(8, 0)).unwrap().as_i64(),
        Some(i64::MIN)
    );
    assert_eq!(
        doc.object(ObjectRef::new(9, 0)).unwrap().as_f64(),
        Some(0.5)
    );
    assert_eq!(
        doc.object(ObjectRef::new(10, 0)).unwrap().as_f64(),
        Some(4.0)
    );
    assert_eq!(
        doc.object(ObjectRef::new(11, 0)).unwrap().as_f64(),
        Some(-0.002)
    );
    assert_eq!(
        doc.object(ObjectRef::new(12, 0)).unwrap().as_f64(),
        Some(123.6)
    );
    // Strict accessors return None for wrong variants.
    assert_eq!(doc.object(ObjectRef::new(4, 0)).unwrap().as_f64(), None);
    assert_eq!(doc.object(ObjectRef::new(9, 0)).unwrap().as_i64(), None);
    assert_eq!(
        doc.object(ObjectRef::new(1, 0)).unwrap().dict_get(b"A"),
        None
    );
}

#[test]
fn parse_names_with_empty_and_hex_escapes() {
    let mut doc = build_multi_obj_pdf(&[
        b"/",
        b"/Type",
        b"/A#20B",
        b"/#2F#23",
        b"/a#2fb",
        b"/#41#42#43",
    ]);

    assert_eq!(
        doc.object(ObjectRef::new(1, 0)).unwrap().as_name(),
        Some(&b""[..])
    );
    assert_eq!(
        doc.object(ObjectRef::new(2, 0)).unwrap().as_name(),
        Some(&b"Type"[..])
    );
    assert_eq!(
        doc.object(ObjectRef::new(3, 0)).unwrap().as_name(),
        Some(&b"A B"[..])
    );
    assert_eq!(
        doc.object(ObjectRef::new(4, 0)).unwrap().as_name(),
        Some(&b"/#"[..])
    );
    assert_eq!(
        doc.object(ObjectRef::new(5, 0)).unwrap().as_name(),
        Some(&b"a/b"[..])
    );
    assert_eq!(
        doc.object(ObjectRef::new(6, 0)).unwrap().as_name(),
        Some(&b"ABC"[..])
    );
}

#[test]
fn parse_literal_strings_escapes_octal_continuations_and_eol() {
    let mut doc = build_multi_obj_pdf(&[
        b"()",
        b"(hello (nested (deep)) world)",
        b"(\\n\\r\\t\\b\\f\\(\\)\\\\)",
        b"(\\7\\77\\101\\400\\5019)",
        b"(line1\\\nline2\\\r\nline3\\\rline4)",
        b"(a\r\nb\rc\nd)",
        b"(percent % not a comment)",
        b"(unknown\\zescape)",
    ]);

    assert_eq!(
        doc.object(ObjectRef::new(1, 0)).unwrap().as_str_bytes(),
        Some(&b""[..])
    );
    assert_eq!(
        doc.object(ObjectRef::new(2, 0)).unwrap().as_str_bytes(),
        Some(&b"hello (nested (deep)) world"[..])
    );
    assert_eq!(
        doc.object(ObjectRef::new(3, 0)).unwrap().as_str_bytes(),
        Some(&b"\n\r\t\x08\x0C()\\"[..])
    );
    // \7=0x07, \77=0x3F, \101='A', \400=0x00 (mod 256), \501='A' (mod 256), literal '9'.
    assert_eq!(
        doc.object(ObjectRef::new(4, 0)).unwrap().as_str_bytes(),
        Some(&[0o7, 0o77, 0o101, 0x00, b'A', b'9'][..])
    );
    assert_eq!(
        doc.object(ObjectRef::new(5, 0)).unwrap().as_str_bytes(),
        Some(&b"line1line2line3line4"[..])
    );
    assert_eq!(
        doc.object(ObjectRef::new(6, 0)).unwrap().as_str_bytes(),
        Some(&b"a\nb\nc\nd"[..])
    );
    assert_eq!(
        doc.object(ObjectRef::new(7, 0)).unwrap().as_str_bytes(),
        Some(&b"percent % not a comment"[..])
    );
    assert_eq!(
        doc.object(ObjectRef::new(8, 0)).unwrap().as_str_bytes(),
        Some(&b"unknownzescape"[..])
    );
}

#[test]
fn parse_hex_strings_whitespace_case_and_odd_padding() {
    let mut doc = build_multi_obj_pdf(&[
        b"<>",
        b"<48 65\n6c\t6C\x0c6F\r>",
        b"<A>",
        b"<ABC>",
        b"<00ffDEad>",
    ]);

    assert_eq!(
        doc.object(ObjectRef::new(1, 0)).unwrap().as_str_bytes(),
        Some(&b""[..])
    );
    assert_eq!(
        doc.object(ObjectRef::new(2, 0)).unwrap().as_str_bytes(),
        Some(&b"Hello"[..])
    );
    assert_eq!(
        doc.object(ObjectRef::new(3, 0)).unwrap().as_str_bytes(),
        Some(&[0xA0][..])
    );
    assert_eq!(
        doc.object(ObjectRef::new(4, 0)).unwrap().as_str_bytes(),
        Some(&[0xAB, 0xC0][..])
    );
    assert_eq!(
        doc.object(ObjectRef::new(5, 0)).unwrap().as_str_bytes(),
        Some(&[0x00, 0xFF, 0xDE, 0xAD][..])
    );
}

#[test]
fn parse_indirect_references_and_disambiguation() {
    let mut doc = build_multi_obj_pdf(&[b"42 3 R", b"[1 0 2 0 R]", b"[1 0 R/Name]", b"[+1 0 R]"]);

    assert_eq!(
        doc.object(ObjectRef::new(1, 0)).unwrap().as_reference(),
        Some(ObjectRef::new(42, 3))
    );
    assert_eq!(
        doc.object(ObjectRef::new(2, 0)).unwrap().as_array(),
        Some(
            &[
                Object::Integer(1),
                Object::Integer(0),
                Object::Reference(ObjectRef::new(2, 0)),
            ][..]
        )
    );
    assert_eq!(
        doc.object(ObjectRef::new(3, 0)).unwrap().as_array(),
        Some(
            &[
                Object::Reference(ObjectRef::new(1, 0)),
                Object::Name(b"Name".to_vec()),
            ][..]
        )
    );
    // `+1 0 R` is not a valid indirect reference token sequence; `+1` parses as Integer(1).
    let arr4 = doc.object(ObjectRef::new(4, 0));
    assert!(matches!(arr4, Err(PdfError::InvalidObject { .. })));
}

#[test]
fn parse_nested_arrays_and_dictionaries_with_comments_and_duplicate_keys() {
    let body = br#"<<
  % comment inside dict
  /EmptyArr []
  /EmptyDict <<>>
  /Dup 1
  /Dup 2
  /NullVal null
  /A#20Key (val)
  /Nested [ true false null 3.5 <DEad> << /Inner [ 1 2 3 4 5 R ] >> ]
>>"#;
    let mut doc = build_single_obj_pdf(body);
    let obj = doc.object(ObjectRef::new(1, 0)).unwrap();
    let dict = obj.as_dict().expect("expected dictionary");

    assert_eq!(
        dict.get(b"EmptyArr".as_slice()),
        Some(&Object::Array(vec![]))
    );
    assert_eq!(
        dict.get(b"EmptyDict".as_slice()),
        Some(&Object::Dictionary(BTreeMap::new()))
    );
    // Duplicate key uses last-wins.
    assert_eq!(obj.dict_get(b"Dup"), Some(&Object::Integer(2)));
    // Null value is preserved explicitly in the dictionary.
    assert_eq!(obj.dict_get(b"NullVal"), Some(&Object::Null));
    // Decoded #20 key is stored as "A Key".
    assert_eq!(
        obj.dict_get(b"A Key"),
        Some(&Object::String(b"val".to_vec()))
    );
    let nested = obj.dict_get(b"Nested").unwrap().as_array().unwrap();
    assert_eq!(nested.len(), 6);
    assert_eq!(nested[0], Object::Bool(true));
    assert_eq!(nested[1], Object::Bool(false));
    assert_eq!(nested[2], Object::Null);
    assert_eq!(nested[3], Object::Real(3.5));
    assert_eq!(nested[4], Object::String(vec![0xDE, 0xAD]));
    let inner = nested[5].dict_get(b"Inner").unwrap().as_array().unwrap();
    assert_eq!(
        inner,
        &[
            Object::Integer(1),
            Object::Integer(2),
            Object::Integer(3),
            Object::Reference(ObjectRef::new(4, 5)),
        ]
    );
}

#[test]
fn parse_nesting_depth_within_limit_succeeds_and_above_limit_fails() {
    // 63 nested arrays -> depth indices 0..=62 (inside MAX_NESTING_DEPTH=64).
    let ok_body = format!("{}{}", "[".repeat(63), "]".repeat(63));
    let mut ok_doc = build_single_obj_pdf(ok_body.as_bytes());
    assert!(ok_doc.object(ObjectRef::new(1, 0)).is_ok());

    // 65 nested arrays -> exceeds MAX_NESTING_DEPTH=64.
    let deep_body = format!("{}{}", "[".repeat(65), "]".repeat(65));
    let deep_doc = build_single_obj_pdf(deep_body.as_bytes());
    assert_invalid_object(deep_doc, ObjectRef::new(1, 0), "nesting depth");
}

#[test]
fn stream_direct_length_eols_zero_length_and_leading_newline() {
    let mut pdf = b"%PDF-1.4\n".to_vec();
    let payload_lf = b"hello";
    let o1 = append_obj_bytes(
        &mut pdf,
        1,
        0,
        b"<< /Length 5 >>stream\nhello\nendstream",
        "\n",
    );
    let o2 = append_obj_bytes(
        &mut pdf,
        2,
        0,
        b"<< /Length 6 >>\nstream\r\n\nabcde\r\nendstream",
        "\n",
    );
    let o3 = append_obj_bytes(&mut pdf, 3, 0, b"<< /Length 0 >>\nstream\nendstream", "\n");
    let o4 = append_obj_bytes(
        &mut pdf,
        4,
        0,
        b"<< /Length 3 >>\nstream\nxyz\rendstream",
        "\n",
    );
    let o5 = append_obj_bytes(
        &mut pdf,
        5,
        0,
        b"<< /Length 3 >>\nstream\nxyzendstream",
        "\n",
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
                EntrySpec::InUse { offset: o3, gen: 0 },
                EntrySpec::InUse { offset: o4, gen: 0 },
                EntrySpec::InUse { offset: o5, gen: 0 },
            ],
        }],
        "/Size 6 /Root 1 0 R",
        "\n",
    );

    let mut doc = Document::parse(&pdf).unwrap();
    let s1 = doc
        .object(ObjectRef::new(1, 0))
        .unwrap()
        .as_stream()
        .unwrap()
        .clone();
    assert_eq!(doc.stream_bytes(&s1), Some(&payload_lf[..]));
    assert_eq!(s1.len(), 5);
    assert!(!s1.is_empty());
    let range1 = s1.data_range().expect("SourceRange");
    assert_eq!(&doc.bytes()[range1], b"hello");

    // After `stream\r\n`, the leading `\n` is part of the payload.
    assert_eq!(
        doc.resolve_stream_bytes(ObjectRef::new(2, 0)).unwrap(),
        Some(&b"\nabcde"[..])
    );

    let s3 = doc
        .object(ObjectRef::new(3, 0))
        .unwrap()
        .as_stream()
        .unwrap()
        .clone();
    assert!(s3.is_empty());
    assert_eq!(doc.stream_bytes(&s3), Some(&b""[..]));

    assert_eq!(
        doc.resolve_stream_bytes(ObjectRef::new(4, 0)).unwrap(),
        Some(&b"xyz"[..])
    );
    assert_eq!(
        doc.resolve_stream_bytes(ObjectRef::new(5, 0)).unwrap(),
        Some(&b"xyz"[..])
    );

    // Owned stream helper check.
    let owned = Stream {
        dict: BTreeMap::new(),
        data: StreamData::Owned(b"raw".to_vec()),
    };
    assert_eq!(owned.data_range(), None);
    assert_eq!(owned.len(), 3);
    assert!(!owned.is_empty());
    assert_eq!(owned.bytes(&[]), Some(&b"raw"[..]));
}

#[test]
fn stream_binary_delimiters_and_filters_preserved_raw() {
    let payload: &[u8] = b"\x00\xFF\nendstream\nendobj\n<< /Fake 1 >>\n(unterminated";
    let mut body = format!(
        "<< /Length {} /Filter /FlateDecode >>\nstream\n",
        payload.len()
    )
    .into_bytes();
    body.extend_from_slice(payload);
    body.extend_from_slice(b"\nendstream");

    let mut body_arr = format!(
        "<< /Length {} /Filter [ /ASCIIHexDecode /FlateDecode ] >>\nstream\r\n",
        payload.len()
    )
    .into_bytes();
    body_arr.extend_from_slice(payload);
    body_arr.extend_from_slice(b"\r\nendstream");

    let mut doc = build_multi_obj_pdf(&[&body, &body_arr]);

    let obj1 = doc.object(ObjectRef::new(1, 0)).unwrap();
    assert_eq!(
        obj1.dict_get(b"Filter"),
        Some(&Object::Name(b"FlateDecode".to_vec()))
    );
    let stream1 = obj1.as_stream().unwrap().clone();
    assert_eq!(doc.stream_bytes(&stream1), Some(payload));
    assert_eq!(&doc.bytes()[stream1.data_range().unwrap()], payload);

    let obj2 = doc.object(ObjectRef::new(2, 0)).unwrap();
    assert_eq!(
        obj2.dict_get(b"Filter").unwrap().as_array().unwrap().len(),
        2
    );
    let stream2 = obj2.as_stream().unwrap().clone();
    assert_eq!(doc.stream_bytes(&stream2), Some(payload));
}

#[test]
fn stream_indirect_length_with_embedded_endstream_resolves_lazily() {
    let payload = b"before\nendstream\nafter\nendobj\nend";
    let mut stream_body = b"<< /Length 2 0 R >>\nstream\n".to_vec();
    stream_body.extend_from_slice(payload);
    stream_body.extend_from_slice(b"\nendstream");
    let len_body = payload.len().to_string();

    let mut doc = build_multi_obj_pdf(&[&stream_body, len_body.as_bytes()]);
    assert_eq!(doc.cached_object_count(), 0);
    assert_eq!(doc.parse_invocations(), 0);

    let got = doc
        .resolve_stream_bytes(ObjectRef::new(1, 0))
        .expect("indirect length stream should parse")
        .expect("should be a stream");
    assert_eq!(got, payload);
    // Both stream object and its indirect /Length integer object are now cached.
    assert_eq!(doc.cached_object_count(), 2);
    assert_eq!(doc.parse_invocations(), 2);
    assert_eq!(
        doc.cached_value(ObjectRef::new(2, 0)),
        Some(&Object::Integer(payload.len() as i64))
    );
}

#[test]
fn cache_sharing_non_stream_bytes_and_milestone1_behaviors() {
    let mut pdf = b"%PDF-1.4\n".to_vec();
    let o1 = append_obj(&mut pdf, 1, 0, "<< /Type /Catalog /V 1 >>", "\n");
    let o2 = append_obj(
        &mut pdf,
        2,
        0,
        "<< /Type /ObjStm /N 1 /First 4 /Length 4 >>\nstream\n3 0 \nendstream",
        "\n",
    );
    let rev1_xref = append_xref_and_eof(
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
        "\n",
    );

    // Revision 2 shadows object 1 with /V 2 and frees object 3.
    let o1_v2 = append_obj(&mut pdf, 1, 0, "<< /Type /Catalog /V 2 >>", "\n");
    append_xref_and_eof(
        &mut pdf,
        &[
            SubsectionSpec {
                first: 1,
                entries: vec![EntrySpec::InUse {
                    offset: o1_v2,
                    gen: 0,
                }],
            },
            SubsectionSpec {
                first: 3,
                entries: vec![EntrySpec::Free {
                    next_free: 0,
                    gen: 1,
                }],
            },
        ],
        &format!("/Size 4 /Root 1 0 R /Prev {rev1_xref}"),
        "\n",
    );

    let mut doc = Document::parse(&pdf).unwrap();
    assert_eq!(doc.cached_value(ObjectRef::new(1, 0)), None);

    // object() parses once and caches for resolve_object() too.
    assert_eq!(
        doc.object(ObjectRef::new(1, 0)).unwrap().dict_get(b"V"),
        Some(&Object::Integer(2))
    );
    assert_eq!(doc.parse_invocations(), 1);
    assert!(doc.cached_object(ObjectRef::new(1, 0)).is_some());
    assert_eq!(
        doc.resolve_object(ObjectRef::new(1, 0)).unwrap().reference,
        ObjectRef::new(1, 0)
    );
    assert_eq!(doc.parse_invocations(), 1);
    assert_eq!(
        doc.resolve_stream_bytes(ObjectRef::new(1, 0)).unwrap(),
        None
    );

    // Free, missing, generation mismatch, and ObjStm errors via object().
    assert!(matches!(
        doc.object(ObjectRef::new(3, 1)),
        Err(PdfError::FreeObject { .. })
    ));
    assert!(matches!(
        doc.object(ObjectRef::new(99, 0)),
        Err(PdfError::ObjectNotFound(_))
    ));
    assert!(matches!(
        doc.object(ObjectRef::new(1, 1)),
        Err(PdfError::GenerationMismatch {
            obj_num: 1,
            requested: 1,
            actual: 0,
        })
    ));
    assert_eq!(
        doc.object(ObjectRef::new(2, 0)).unwrap_err(),
        PdfError::Unsupported(UnsupportedFeature::ObjectStream)
    );
}

#[test]
fn encoded_xref_stream_type_is_rejected() {
    let mut pdf = b"%PDF-1.5\n".to_vec();
    let stm_off = append_obj(
        &mut pdf,
        10,
        0,
        "<< /Type /#58Ref /Size 11 /W [1 2 1] /Length 4 >>\nstream\n\x00\x00\x00\x00\nendstream",
        "\n",
    );
    pdf.extend_from_slice(format!("startxref\n{stm_off}\n%%EOF\n").as_bytes());
    assert_eq!(
        Document::parse(&pdf).unwrap_err(),
        PdfError::Unsupported(UnsupportedFeature::XrefStream)
    );
}

#[test]
fn malformed_values_rejected() {
    let cases: &[(&[u8], &str)] = &[
        // Malformed numbers
        (b"99999999999999999999999999", "overflows i64"),
        (
            format!("1{}.0", "0".repeat(320)).leak().as_bytes(),
            "overflows f64",
        ),
        (b"1e5", "unexpected token"),
        (b".", "unexpected token"),
        (b"+.", "unexpected token"),
        (b"-.", "unexpected token"),
        (b"+", "unexpected token"),
        (b"-", "unexpected token"),
        (b"1.2.3", "unexpected token"),
        // Malformed names
        (b"/#00", "null byte escape #00"),
        (b"/#2", "incomplete hex escape"),
        (b"/#ZZ", "invalid hex escape digit"),
        (b"/#", "incomplete hex escape"),
        // Malformed literal strings
        (b"(unterminated", "unterminated literal string"),
        (b"(unbalanced (paren)", "unterminated literal string"),
        (b"(trailing\\", "unterminated literal string"),
        // Malformed hex strings (wrapper appends `\nendobj`)
        (b"<AABB", "invalid byte"),
        (b"<ZZ>", "invalid byte"),
        (b"<48 %comment\n 65>", "invalid byte"),
        // Malformed arrays and dicts (wrapper appends `\nendobj`)
        (b"[1 2", "unexpected token"),
        (b"<< /A 1", "expected '/' name prefix"),
        (b"<< /A >>", "unexpected delimiter"),
        (b"<< /A", "unexpected token"),
        (b"<< 123 456 >>", "expected '/' name prefix"),
        (b"<< /A 1 >", "expected '>>'"),
        // Malformed indirect object bodies
        (b"1 2", "missing 'endobj'"),
        (b"", "unexpected token"),
        (b"bogus", "unexpected token"),
    ];

    for (body, expected_substr) in cases {
        let doc = build_single_obj_pdf(body);
        assert_invalid_object(doc, ObjectRef::new(1, 0), expected_substr);
    }
}

#[test]
fn malformed_direct_streams_rejected() {
    let cases: &[(&[u8], &str)] = &[
        // Missing /Length
        (b"<< >>\nstream\nabc\nendstream", "missing /Length"),
        // Negative direct /Length
        (b"<< /Length -1 >>\nstream\nabc\nendstream", "non-negative"),
        (b"<< /Length -42 >>\nstream\nabc\nendstream", "non-negative"),
        // Non-integer /Length
        (
            b"<< /Length 4.5 >>\nstream\nabcd\nendstream",
            "invalid stream /Length",
        ),
        (
            b"<< /Length (4) >>\nstream\nabcd\nendstream",
            "invalid stream /Length",
        ),
        (
            b"<< /Length /Four >>\nstream\nabcd\nendstream",
            "invalid stream /Length",
        ),
        (
            b"<< /Length null >>\nstream\nabcd\nendstream",
            "invalid stream /Length",
        ),
        (
            b"<< /Length true >>\nstream\nabcd\nendstream",
            "invalid stream /Length",
        ),
        (
            b"<< /Length [4] >>\nstream\nabcd\nendstream",
            "invalid stream /Length",
        ),
        // /Length too short (non-EOL bytes, extra spaces, double EOL before endstream)
        (
            b"<< /Length 2 >>\nstream\nabcd\nendstream",
            "missing 'endstream'",
        ),
        (
            b"<< /Length 3 >>\nstream\nabc   endstream",
            "missing 'endstream'",
        ),
        (
            b"<< /Length 3 >>\nstream\nabc\n\nendstream",
            "missing 'endstream'",
        ),
        // /Length too long (overshoots endstream and exceeds EOF)
        (
            b"<< /Length 20 >>\nstream\nabc\nendstream",
            "missing 'endstream'",
        ),
        (
            b"<< /Length 999999 >>\nstream\nabc\nendstream",
            "exceeds file length",
        ),
        // Bad EOL after `stream`
        (
            b"<< /Length 3 >>\nstream\rabc\nendstream",
            "expected LF or CRLF",
        ),
        (
            b"<< /Length 3 >>\nstream \nabc\nendstream",
            "expected LF or CRLF",
        ),
        // Missing / fused endstream
        (b"<< /Length 3 >>\nstream\nabc\n", "missing 'endstream'"),
        (
            b"<< /Length 3 >>\nstream\nabc\nendstreamX",
            "missing 'endstream'",
        ),
    ];

    for (body, expected_substr) in cases {
        let doc = build_single_obj_pdf(body);
        assert_invalid_object(doc, ObjectRef::new(1, 0), expected_substr);
    }
}

#[test]
fn malformed_indirect_length_streams_rejected() {
    // Negative indirect /Length
    let doc = build_multi_obj_pdf(&[b"<< /Length 2 0 R >>\nstream\nabc\nendstream", b"-3"]);
    assert_invalid_object(doc, ObjectRef::new(1, 0), "non-negative");

    // Non-integer indirect /Length
    let doc = build_multi_obj_pdf(&[b"<< /Length 2 0 R >>\nstream\nabc\nendstream", b"3.0"]);
    assert_invalid_object(doc, ObjectRef::new(1, 0), "must resolve to an integer");

    // Chained indirect /Length (2 0 R -> 3 0 R -> 3)
    let doc = build_multi_obj_pdf(&[
        b"<< /Length 2 0 R >>\nstream\nabc\nendstream",
        b"3 0 R",
        b"3",
    ]);
    assert_invalid_object(doc, ObjectRef::new(1, 0), "must resolve to an integer");

    // Self-cycle (1 0 R has /Length 1 0 R)
    let doc = build_multi_obj_pdf(&[b"<< /Length 1 0 R >>\nstream\nabc\nendstream"]);
    assert_invalid_object(doc, ObjectRef::new(1, 0), "cyclic indirect /Length");

    // Missing indirect /Length
    let mut doc = build_single_obj_pdf(b"<< /Length 99 0 R >>\nstream\nabc\nendstream");
    assert!(matches!(
        doc.object(ObjectRef::new(1, 0)),
        Err(PdfError::ObjectNotFound(r)) if r == ObjectRef::new(99, 0)
    ));
    assert_eq!(doc.cached_value(ObjectRef::new(1, 0)), None);

    // Free indirect /Length
    let mut pdf = b"%PDF-1.4\n".to_vec();
    let o1 = append_obj(
        &mut pdf,
        1,
        0,
        "<< /Length 2 0 R >>\nstream\nabc\nendstream",
        "\n",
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
                EntrySpec::Free {
                    next_free: 0,
                    gen: 0,
                },
            ],
        }],
        "/Size 3 /Root 1 0 R",
        "\n",
    );
    let mut doc = Document::parse(&pdf).unwrap();
    assert!(matches!(
        doc.object(ObjectRef::new(1, 0)),
        Err(PdfError::FreeObject { .. })
    ));

    // Generation mismatch on indirect /Length
    let mut pdf = b"%PDF-1.4\n".to_vec();
    let o1 = append_obj(
        &mut pdf,
        1,
        0,
        "<< /Length 2 1 R >>\nstream\nabc\nendstream",
        "\n",
    );
    let o2 = append_obj(&mut pdf, 2, 0, "3", "\n");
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
        "\n",
    );
    let mut doc = Document::parse(&pdf).unwrap();
    assert!(matches!(
        doc.object(ObjectRef::new(1, 0)),
        Err(PdfError::GenerationMismatch {
            obj_num: 2,
            requested: 1,
            actual: 0,
        })
    ));
}
