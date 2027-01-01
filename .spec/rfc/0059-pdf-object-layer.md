# RFC 0059 - PDF Object Layer

- **Status:** Approved
- **Author**: GoPDF maintainers
- **Date**: 2027-01-01
- **Split from**: [RFC 0058](completed/0058-engine-plugin-charter.md) §5

## Summary

Add a small, self-built Rust PDF object layer for GoPDF's L1 algorithms. The layer indexes objects from classic cross-reference tables, resolves objects lazily, and writes modified objects incrementally while preserving untouched source bytes. It is a library foundation, not a general-purpose PDF reader. `lopdf` is prohibited.

## Motivation

RFC 0008 phase 2, RFC 0028, RFC 0042, and RFC 0061 need reliable object-level access. Raw byte scans cannot safely locate or rewrite referenced PDF objects. A compact parser keeps the implementation under the RFC 0057 release-size budget and avoids importing a general PDF object model into WASM.

## Scope

- New `crates/gopdf-pdf` Rust crate, usable on native and `wasm32-unknown-unknown` targets.
- Parse PDF header, classic xref tables, trailer dictionaries, indirect references, scalar/name/array/dictionary/string/null/boolean/number objects, and stream boundaries needed to preserve stream bytes.
- Treat xref entries as the object index. Support free and in-use entries, generation checks, and `/Prev` chains; newest entries shadow older revisions.
- Resolve indirect objects on demand and cache successful parses. Do not eagerly parse unreachable objects.
- Represent source bytes immutably and record changed or newly allocated objects separately.
- Incremental serialization appends changed objects, a new xref section, and a trailer with `/Prev` pointing to the prior xref. Preserve all unmodified source bytes verbatim.
- Reject unsupported encrypted files, xref streams, object streams, malformed offsets, and unsupported filters with typed errors; do not silently repair or rewrite them.
- Add the crate to the workspace and document its boundaries in `crates/README.md`.

## Non-goals

- Full PDF conformance, rendering, color management, repair, or page-content interpretation.
- Rewriting or compacting the whole file, linearization, encryption/decryption, or signature-preserving edits.
- Supporting xref streams or compressed object streams in this RFC. These can be proposed separately if downstream needs justify their size cost.
- Changing the public JavaScript `Gopdf` API or exposing plugin imports.
- `gopdf-cli`, MCP, or product UI.

## Public API

This crate is an internal Rust workspace API. No new `engine.*()` operation is introduced by this RFC. Future tool RFCs own the public engine methods and must use the existing `createEngine(adapter)` facade.

Initial Rust surface (names may follow idiomatic crate conventions during implementation):

```rust
Document::parse(bytes: &[u8]) -> Result<Document, PdfError>
Document::object(ObjectRef) -> Result<&Object, PdfError>
Document::set_object(ObjectRef, Object) -> Result<(), PdfError>
Document::write_incremental() -> Result<Vec<u8>, PdfError>
```

`ObjectRef` contains object and generation numbers. `Object` is an owned enum for supported PDF values; stream payloads retain byte ranges into the immutable source until changed. Errors distinguish malformed input, unsupported feature, missing/free reference, generation mismatch, and serialization failure.

## Design

`Document` owns an immutable input buffer, a newest-wins xref map keyed by object number, a lazy parse cache, and a deterministic map of edits. Parsing locates `startxref`, follows classic table revisions through `/Prev`, and validates every offset and subsection range before indexing. Object resolution checks the requested generation and parses only the selected object extent. Stream delimiters and `/Length` are validated without decoding filters.

Incremental output copies the original bytes, emits changed/new indirect objects, writes xref subsections for changed entries, and emits a trailer carrying the root and other supported trailer keys plus `/Prev`. The serializer must produce offsets from the actual output buffer and refuse values it cannot serialize faithfully. The first version does not modify existing stream payloads; downstream can replace an object with a new stream value.

No third-party PDF parser dependency is permitted. Existing workspace dependencies may be used only if already required elsewhere; this RFC adds no dependencies.

## Size and performance budget

- No new external crate dependencies.
- Native and wasm builds must compile from the same crate source.
- The crate must avoid whole-document object materialization; retained parsed-object memory should scale with objects actually resolved or edited.
- Report release WASM size delta against the current baseline when wired into WASM. This RFC does not wire exports, so the crate itself must not increase the shipped WASM artifact.

## Milestones

1. Classic xref/trailer parser, typed errors, and lazy indirect-object resolution.
2. Supported object value parser and stream byte preservation.
3. Incremental writer with changed-object xref output and round-trip tests.
4. Workspace integration, Rust/WASM compile check, and documentation.

## Acceptance criteria

- Unit fixtures cover valid classic xref files, multiple `/Prev` revisions, free entries, generation mismatch, lazy resolution, and malformed offsets.
- Object parser tests cover each supported value and stream payloads containing delimiter-like bytes.
- Incremental-write tests prove original bytes are an exact prefix, modified values resolve after reparsing, untouched object bytes remain unchanged, and `/Prev` links to the prior xref.
- Explicit negative tests cover encrypted files, xref streams, object streams, invalid `/Length`, and unsupported values; each returns the documented typed error.
- `cargo test --workspace` and `pnpm test:rust` pass; native and wasm target compilation succeeds.
- `pnpm check:public-exports` and `pnpm check:layer-deps` pass.
- No `lopdf` dependency and no direct plugin package export/documentation are introduced.

## Dependencies and risks

No new dependency. Downstream RFCs remain blocked until this RFC is implemented. Supporting classic xref tables only is deliberate; files using xref/object streams return an explicit unsupported-feature error. Incremental output does not preserve digital-signature validity after edits.

## Related

- [RFC 0058](completed/0058-engine-plugin-charter.md) — engine/plugin boundary
- [RFC 0057](completed/0057-rust-wasm-engine-architecture.md) — WASM architecture and size budget
- [RFC 0008](0008-compress-pdf.md), [RFC 0028](0028-grayscale-pdf.md), [RFC 0042](0042-web-optimize.md), [RFC 0061](0061-understand-pdf.md) — downstream consumers
- [TASK_TRACKING.md](../TASK_TRACKING.md) — implementation tracking
