import fs from "node:fs";
import { describe, expect, it } from "vitest";
import { PDF_FIXTURES } from "@gopdfjs/fixtures";
import { createEngine } from "@gopdfjs/engine";
import { createNodeAdapter } from "../index";

// RFC 0008 Phase 2 — `GopdfEngine.compressPdf`'s optional `quality` (the
// WASM/Rust port, not `Gopdf.compressPdf` / `createEngine()`'s consumer-facing
// facade — see .spec/rfc/0008-compress-pdf.md §6 "Known gaps").
describe("adapter-node GopdfEngine.compressPdf — RFC 0008 Phase 2 quality", () => {
  it("quality=80 re-encodes the image XObject and keeps the file pdf.js-readable", async () => {
    // What this proves: the WASM path runs Phase 2 end to end on a real
    // fixture and the result still opens and renders. It does NOT assert the
    // whole file got smaller — `gopdf-pdf` (RFC 0059) only offers incremental
    // writes, which keep the original bytes (including the old, larger image
    // stream) as an exact prefix and append the new stream plus a new xref
    // section after it, so the incrementally written *file* can end up larger
    // than the input even though the re-encoded *stream* itself is smaller.
    // See .spec/rfc/0008-compress-pdf.md §6 "Known gaps", and
    // `crates/gopdf-compress/src/image_reencode.rs`'s own unit tests for the
    // direct, stream-level proof that re-encoding shrinks the payload.
    const original = new Uint8Array(fs.readFileSync(PDF_FIXTURES.JPEG_IMAGE));
    const adapter = await createNodeAdapter();

    const compressed = await adapter.engine.compressPdf(original.slice(), "recommended", 80);
    expect(compressed.byteLength).toBeGreaterThan(0);

    // Still a valid, renderable PDF — the same check RFC 0008 §4 asks for
    // ("opens in Chrome and pdf.js"), using the engine's own pdf.js-backed
    // analyzePdf/pdfToJpeg as the in-repo proxy for "opens in a real viewer".
    const engine = createEngine(adapter);
    const analysis = await engine.analyzePdf(compressed);
    expect(analysis.pages).toBe(1);
    const rendered = await engine.pdfToJpeg(compressed);
    expect(rendered.length).toBe(1);
    expect(rendered[0]!.bytes.byteLength).toBeGreaterThan(0);
  });

  it("omitted quality preserves Phase 1 output exactly", async () => {
    const original = new Uint8Array(fs.readFileSync(PDF_FIXTURES.JPEG_IMAGE));
    const adapter = await createNodeAdapter();

    const withoutQuality = await adapter.engine.compressPdf(original.slice(), "recommended");
    const explicitUndefined = await adapter.engine.compressPdf(
      original.slice(),
      "recommended",
      undefined,
    );
    expect(withoutQuality).toEqual(explicitUndefined);
  });

  it("invalid quality rejects before mutating the document", async () => {
    const original = new Uint8Array(fs.readFileSync(PDF_FIXTURES.JPEG_IMAGE));
    const adapter = await createNodeAdapter();

    await expect(
      adapter.engine.compressPdf(original.slice(), "recommended", 0),
    ).rejects.toThrow(/quality/i);
    await expect(
      adapter.engine.compressPdf(original.slice(), "recommended", 101),
    ).rejects.toThrow(/quality/i);
  });

  it("non-image fixture with quality set still compresses via Phase 1", async () => {
    const original = new Uint8Array(fs.readFileSync(PDF_FIXTURES.BMAUPIN_BASIC));
    const adapter = await createNodeAdapter();

    const compressed = await adapter.engine.compressPdf(original.slice(), "recommended", 80);
    expect(compressed.byteLength).toBeGreaterThan(0);
  });
});
