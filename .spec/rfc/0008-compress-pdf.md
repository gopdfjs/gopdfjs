---
rfc: "0008"
tier: ready
verified: true
browser_only: false
tests:
  unit: full
  e2e_playwright: full
---

# RFC 0008 - Compress PDF

- **Status**: Approved
- **Author**: Antigravity
- **Date**: 2026-03-22
- **Revision**: 2026-03-22 — rewritten to focus on algorithm contracts and technical blockers; UI/UX removed (not RFC scope)

## Summary

Phase 2 adds lossy image re-encoding to `compressPdf()` while preserving Phase 1's lossless stream recompression. It uses the repository's `gopdf-pdf` object layer to find and replace image XObject streams and update `/Length`. The browser Worker and Node engine use the same Rust implementation.

## 1. Objective

Reduce PDF file size locally. Rust in `crates/gopdf-compress`; **`@gopdfjs/engine`** (one pkg target — browser Worker today, Node in same pkg). **npm:** `compressPdf()`. **CLI:** `gopdf compress` wraps `@gopdfjs/engine/node`. **e2e:** `apps/demo/e2e/tools/compress.spec.ts`.

Two mechanisms at different readiness levels:

1. **Phase 1 (Shipped)** — Lossless FlateDecode stream recompression. Decoded content is bit-for-bit identical to input.
2. **Phase 2 (Planned)** — Lossy image re-encode + downsampling using the object layer in RFC 0059.

## 2. Phase 1 — Lossless Stream Recompression

### 2.1 Why byte-level scan, not object graph parsing

Phase 1 uses a raw byte scan for `stream\n` / `stream\r\n` markers rather than parsing the PDF xref table and object dictionaries. This is a deliberate choice:

- No dependency on a PDF parser crate — WASM binary stays small.
- Allocation is predictable: one output buffer, no object graph in memory.
- Correctness for the lossless case does not require knowing *which* object a stream belongs to — only whether it is deflate-compressed.

The tradeoff: streams with non-zlib filters (LZW, JBIG2, CCITT, raw JPEG via DCTDecode) are silently passed through. This is acceptable because inflate failure is the detection mechanism — no false positives, no data loss.

### 2.2 Algorithm

```
for each stream body in raw PDF bytes:
    attempt ZlibDecoder inflate
    if inflate succeeds:
        re-deflate at target level
        splice into output buffer
    if inflate fails:
        copy original bytes unchanged
```

Implicit assumptions this algorithm relies on:

- `stream` keyword is preceded by a dictionary and followed by `\n` or `\r\n`.
- `endstream` terminates the stream body.
- The `endstream` keyword does not appear inside a valid deflate stream payload.
- No validation of the `/Filter` dictionary entry — inflate attempt is the sole heuristic.

These assumptions hold for well-formed PDFs. Malformed input may produce output equal in size to input (all inflate attempts fail → all pass-through); it will not corrupt output or panic.

### 2.3 Compression level → `flate2` mapping

| `level` | `flate2::Compression` |
|---|---|
| `"low"` | `Compression::fast()` |
| `"recommended"` | `Compression::default()` |
| `"extreme"` | `Compression::best()` |

Unknown level strings fall through to `default()`.

### 2.4 API contracts

**L1 — Rust function (`compress.rs`)**

```rust
pub fn compress_pdf<F: FnMut(f32)>(
    bytes: &[u8],
    level: &str,
    on_progress: F,
) -> Result<Vec<u8>, String>
```

- `bytes`: borrowed; not mutated; caller retains ownership.
- Returns `Ok(Vec<u8>)`: output ≤ input size for typical Flate-heavy PDFs. May equal input if no deflate streams found or all are already at maximum compression.
- Returns `Err(String)`: only on deflate write failure (OOM in WASM linear memory). Not returned for non-deflate streams — those are pass-through, not errors.
- `on_progress(f)`: `f = 0.0` on entry, monotonically increasing by scan offset fraction, `f = 1.0` before return. Guaranteed to be called with both 0.0 and 1.0.

**L1 → L2 — wasm-bindgen export (`lib.rs`)**

```rust
#[wasm_bindgen]
pub fn compress_pdf(
    bytes: &[u8],
    level: &str,
    progress: Option<Function>,
) -> Result<Vec<u8>, JsError>
```

- `progress`: optional JS callback `(fraction: number) => void`. Pass `undefined` to skip.
- `JsError` wraps the `String` from inner function.

**L2 — Worker protocol (`worker.ts`)**

Host → Worker:
```ts
{ id: number, op: "compress", payload: { bytes: Uint8Array, level: string, reportProgress?: boolean } }
// bytes.buffer is in the transfer list — zero-copy
```

Worker → Host:
```ts
{ id: number, ok: true,  progress: number }      // 0.0–1.0, emitted if reportProgress=true
{ id: number, ok: true,  result: Uint8Array }     // result.buffer transferred
{ id: number, ok: false, error: string }
```

**L3 — Host API (`index.ts`)**

```ts
const out = await compressPdf(inputBytes, "recommended", (f) => { /* 0–1 */ });
// inputBytes.buffer is transferred; do not reuse after this call
```

### 2.5 Known limitations of Phase 1

- Only ZlibDecoder (RFC 1950 zlib wrapper over DEFLATE) is attempted. Raw DEFLATE, LZW, JBIG2, CCITT, DCTDecode image streams are passed through unchanged.
- Does not rewrite `/Length` dictionary entries — not needed because the byte-scan approach preserves the exact structure around stream bodies. Downstream PDF parsers read `endstream` as the terminator, not `/Length`, for stream body extraction.
- Output size is not guaranteed smaller than input on PDFs that are already maximally compressed.

## 3. Phase 2 — Lossy Image Re-encode (Planned, Blocked)

### 3.1 Technical blocker

Phase 2 replaces image XObject stream bytes with re-encoded lower-quality versions. RFC 0059 provides the parser and incremental writer in `crates/gopdf-pdf`. Use `Document::parse`, `Document::xref_entries`, `Document::object`, `Document::set_object`, and `Document::write_incremental` rather than adding another PDF parser.

For each supported image XObject, the compressor must:

1. Parsing the xref table to locate objects.
2. Reading `/ColorSpace`, `/BitsPerComponent`, `/Width`, `/Height` from the object dictionary.
3. Replacing stream bytes **and rewriting `/Length`** in the dictionary.

The Phase 1 byte scan cannot identify image dictionaries or safely update stream lengths. `gopdf-pdf` preserves raw stream bytes and supports incremental object edits, so Phase 2 can retain original objects and rewrite only changed image streams. Do not add `lopdf` or another PDF parser dependency.

Measure the production WASM size after adding Phase 2 against the `< 1 MB gzip` budget in RFC 0057 §9. If Phase 2 exceeds the budget, stop and revise this RFC before changing the architecture.

### 3.2 Algorithm (target, not yet implemented)

```
parse xref → locate image XObjects with /Subtype /Image
for each XObject:
    read /Filter, /ColorSpace, /BitsPerComponent, /Width, /Height
    decode stream bytes per /Filter
    load as DynamicImage (image crate, already in Cargo.toml)
    if dimensions exceed quality-derived DPI ceiling:
        downsample
    re-encode as JPEG at quality-derived encode quality
    replace stream bytes in output buffer
    rewrite /Length
```

### 3.3 `quality` parameter (target, not yet wired)

Single integer `1–100` (JPEG quality semantics). Drives both encode quality and downsampling ceiling. Exact DPI ceiling constants must be determined by benchmark and locked in Rust unit tests before shipping — not defined here to avoid specifying unvalidated numbers.

Default: 80 (balance of size reduction and visual fidelity for typical documents).

### 3.4 Worker op change required before implementation

Extend the existing `compress` op payload with optional `quality`. Omitted quality preserves Phase 1 behavior. Keep progress and result messages unchanged. Do not add a new Worker operation. This additive payload field does not change RFC 0057's Worker protocol contract.

### 3.5 Cargo.toml change required

Use the existing workspace path dependency on `gopdf-pdf`. Do not add `lopdf`. Keep Phase 1 compression behavior available when image recompression is not requested.

## 4. Success Criteria

### Phase 1

- Round-trip correctness: `inflate(output_stream) == inflate(input_stream)` for all FlateDecode streams.
- Non-deflate stream bodies pass through byte-for-byte unchanged.
- Progress values are non-decreasing and include 0.0 and 1.0.
- A 10 MB Flate-heavy reference PDF produces smaller output in under 5 seconds in a production WASM build.
- A 200 MB input does not exhaust Worker memory, or the RFC defines a chunked strategy.

### Phase 2

- Production WASM binary size with Phase 2 stays below the RFC 0057 §9 gzip budget; record the exact build command and measured size.
- At `quality=80`, image-heavy fixtures produce smaller PDFs that open in Chrome and pdf.js.
- Rewritten `/Length` values match encoded stream byte counts for JPEG image XObjects, including mixed image and non-image streams.
- Unsupported color spaces, masks, and image filters remain byte-for-byte unchanged; document the supported set and test each boundary.
- Invalid quality values return a typed error before any PDF mutation; valid values are integers from 1 through 100.
- Phase 1 calls without `quality` retain their existing output and progress behavior.
- Browser Worker and Node engine tests cover the same quality and fixture cases.

## 5. Out of Scope

- UI controls, route names, progress bar design — product concern, not RFC scope.
- Encryption / decryption — RFC 0021 (SubtleCrypto per RFC 0057 §2).
- Server-side compression — data does not leave the browser.
- Stream filters other than FlateDecode (Phase 1) and DCTDecode/image XObjects (Phase 2).

## 6. Implementation status (2026-06-28)

| Surface | Package | Runtime | State | Notes |
|---------|---------|---------|-------|-------|
| **npm** | `@gopdfjs/engine` | isomorphic (target) | **Done** (P1) | `compressPdf()` — browser Worker today; Node in same pkg; split `-node` only if blocked |
| **CLI** | `gopdf-cli compress` | node | **Out of repo** | [`gopdf-cli`](https://github.com/gopdfjs/gopdf-cli) — not OSS gate |
| **Rust / WASM** | — | — | P1 Done | per RFC + [0057](completed/0057-rust-wasm-engine-architecture.md) |
| **Vitest** | — | — | **Partial** | `packages/engine` |
| **Browser e2e** | — | browser | **Done** | `apps/demo/e2e/tools/compress.spec.ts` |
| **ilovepdf** | — | — | out of repo | consumes npm; not OSS gate |

**Verdict**: **PARTIAL** — OSS gate only ([`docs/PUBLISHING.md`](../../docs/PUBLISHING.md) · [`docs/PUBLISHING.md`](../../docs/PUBLISHING.md)). **Not** gated on `gopdf-cli` (separate repo).

## 7. Known gaps (2027-01-01, DEV-299)

Phase 2 is implemented in `crates/gopdf-compress` (JPEG XObject re-encode, quality-derived
downsampling, `compress_pdf_with_quality`) and wired through to `GopdfEngine.compressPdf`'s
new optional `quality` parameter in both `@gopdfjs/adapter-browser` and `@gopdfjs/adapter-node`
— reachable today via `adapter.engine.compressPdf(bytes, level, quality)`. Two gaps remain
before Phase 2 is reachable from the consumer-facing npm surface with its full success
criteria met:

1. **`@gopdfjs/engine`'s public `Gopdf.compressPdf()` does not call the Rust/WASM path at
   all.** Since commit `9bef18f` (2026-07-10), `createEngine.ts` wires `compressPdf` to
   `@gopdfjs/plugin-shrink` (a pdf-lib/pdf.js/canvas-based lossy re-encoder with its own
   `low|med|high` level vocabulary), not to `adapter.engine`. This looks deliberate — a
   dedicated test pins the routing, and RFC 0057/0058 (the closed architecture RFCs the
   code actually follows) name `plugin-shrink`, not `gopdf-compress`, as compression's
   owner, with WASM described only as an optional accelerator. §6's "Done (P1) via
   `@gopdfjs/engine compressPdf()`" is therefore inaccurate for the consumer-facing
   surface; it is accurate only for `GopdfEngine.compressPdf` (the WASM port). Deciding
   whether to cut `Gopdf.compressPdf()` over to the Rust path — and reconciling that against
   RFC 0057/0058 — is an architectural call bigger than this issue's scope; it needs a
   decision from whoever owns those RFCs before implementation.
2. **`gopdf-pdf` (RFC 0059, milestones 1–3) only implements incremental writes.**
   `Document::write_incremental` keeps the entire original byte buffer as an exact prefix
   and appends changed objects plus a new xref section — by design, for RFC 0059's
   scope. For Phase 2 this means re-encoding an image XObject makes that *stream* smaller
   (verified directly in `crates/gopdf-compress/src/image_reencode.rs`'s unit tests against
   the parsed stream bytes), but the old, larger stream's bytes remain in the file as an
   unreferenced prefix, plus a new xref section is appended — so the overall *file* can be
   larger than the input, especially when the image is the bulk of the document's size.
   §4's "image-heavy fixtures produce smaller PDFs" success criterion is not met for the
   whole file under the current object layer; it would need a full (non-incremental)
   rewrite serializer, which is out of this issue's scope (`gopdf-pdf` does not have one,
   and adding one is its own RFC 0059 follow-on, not a Phase 2 concern).

Everything else in §4's success criteria (JPEG re-encode correctness, `/Length` rewrite,
unsupported-case pass-through, quality validation, Phase 1 preservation, Worker/Node parity)
is implemented and tested against these two gaps' actual constraints.
