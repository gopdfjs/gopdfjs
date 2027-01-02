//! `Document::write_compact` — single-revision rewrite for RFC 0008 phase 2, which needs a
//! shrunk object to shrink the whole file (unlike `write_incremental`, which always keeps the
//! original bytes as an exact prefix).

use gopdf_pdf::{Document, Object, ObjectRef};

fn append_obj(buf: &mut Vec<u8>, obj_num: u32, gen: u16, body: &str) -> usize {
    let offset = buf.len();
    buf.extend_from_slice(format!("{obj_num} {gen} obj\n{body}\nendobj\n").as_bytes());
    offset
}

/// Four-object fixture: catalog, pages, page, and a large content stream — `set_object`
/// shrinking object 4 should shrink the compact output by roughly the same amount.
fn build_fixture_with_free_slot() -> (Vec<u8>, usize) {
    let mut pdf = b"%PDF-1.4\n".to_vec();
    let o1 = append_obj(&mut pdf, 1, 0, "<< /Type /Catalog /Pages 2 0 R >>");
    let o2 = append_obj(&mut pdf, 2, 0, "<< /Type /Pages /Kids [3 0 R] /Count 1 >>");
    let o3 = append_obj(
        &mut pdf,
        3,
        0,
        "<< /Type /Page /Parent 2 0 R /Contents 4 0 R /MediaBox [0 0 100 100] >>",
    );
    let content = "0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0";
    let o4_offset = pdf.len();
    pdf.extend_from_slice(
        format!(
            "4 0 obj\n<< /Length {} >>\nstream\n{content}\nendstream\nendobj\n",
            content.len()
        )
        .as_bytes(),
    );

    let xref_offset = pdf.len();
    pdf.extend_from_slice(b"xref\n0 5\n");
    pdf.extend_from_slice(b"0000000000 65535 f \n");
    for off in [o1, o2, o3, o4_offset] {
        pdf.extend_from_slice(format!("{off:010} 00000 n \n").as_bytes());
    }
    pdf.extend_from_slice(
        format!("trailer\n<< /Size 5 /Root 1 0 R >>\nstartxref\n{xref_offset}\n%%EOF\n").as_bytes(),
    );
    (pdf, o4_offset)
}

#[test]
fn shrinking_an_object_shrinks_the_whole_compact_output() {
    let (pdf, _) = build_fixture_with_free_slot();
    let mut doc = Document::parse(&pdf).unwrap();
    doc.set_object(ObjectRef::new(4, 0), Object::Integer(1))
        .unwrap();

    let incremental = doc.write_incremental().unwrap();
    assert!(
        incremental.len() > pdf.len(),
        "incremental write only appends, so it cannot shrink below the original"
    );

    let compact = doc.write_compact().unwrap();
    assert!(
        compact.len() < pdf.len(),
        "compact write ({} bytes) should be smaller than the original ({} bytes) after shrinking object 4",
        compact.len(),
        pdf.len()
    );
}

#[test]
fn compact_output_has_no_prev_chain_and_reparses_with_one_revision() {
    let (pdf, _) = build_fixture_with_free_slot();
    let mut doc = Document::parse(&pdf).unwrap();
    doc.set_object(ObjectRef::new(4, 0), Object::Integer(1))
        .unwrap();

    let compact = doc.write_compact().unwrap();
    let reparsed = Document::parse(&compact).unwrap();
    assert_eq!(reparsed.revisions().len(), 1);
    assert_eq!(reparsed.revisions()[0].trailer.prev, None);
}

#[test]
fn compact_output_preserves_every_live_object_value() {
    let (pdf, _) = build_fixture_with_free_slot();
    let mut doc = Document::parse(&pdf).unwrap();
    doc.set_object(ObjectRef::new(4, 0), Object::Integer(99))
        .unwrap();

    let compact = doc.write_compact().unwrap();
    let mut reparsed = Document::parse(&compact).unwrap();

    assert_eq!(
        reparsed.object(ObjectRef::new(4, 0)).unwrap(),
        &Object::Integer(99)
    );
    assert_eq!(reparsed.root(), Some(ObjectRef::new(1, 0)));
    // Untouched objects keep their original values.
    assert!(matches!(
        reparsed.object(ObjectRef::new(2, 0)).unwrap(),
        Object::Dictionary(_)
    ));
}

#[test]
fn compact_write_without_edits_still_produces_one_clean_revision() {
    let (pdf, _) = build_fixture_with_free_slot();
    let mut doc = Document::parse(&pdf).unwrap();
    assert!(!doc.has_edits());

    let compact = doc.write_compact().unwrap();
    let mut reparsed = Document::parse(&compact).unwrap();
    assert_eq!(reparsed.revisions().len(), 1);
    assert_eq!(
        reparsed.object(ObjectRef::new(1, 0)).unwrap(),
        &Object::Dictionary(
            [
                (b"Type".to_vec(), Object::Name(b"Catalog".to_vec())),
                (b"Pages".to_vec(), Object::Reference(ObjectRef::new(2, 0)))
            ]
            .into_iter()
            .collect()
        )
    );
}
