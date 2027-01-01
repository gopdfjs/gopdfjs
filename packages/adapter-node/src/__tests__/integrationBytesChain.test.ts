import fs from "node:fs";
import { describe, expect, it } from "vitest";
import { PDF_FIXTURES } from "@gopdfjs/fixtures";
import { assertPdfBytesReadable } from "@gopdfjs/adapter/bytes";
import { createEngine } from "@gopdfjs/engine";
import { createNodeAdapter } from "../index";

const CHAIN_TIMEOUT_MS = 120_000;

describe("integration — same host buffer chain (adapter-node + WASM)", () => {
  it("analyzePdf → grayscale → compress → linearize", async () => {
    const host = new Uint8Array(fs.readFileSync(PDF_FIXTURES.BMAUPIN_BASIC));
    const engine = createEngine(await createNodeAdapter());

    const analysis = await engine.analyzePdf(host);
    expect(analysis.pages).toBeGreaterThan(0);
    assertPdfBytesReadable(host);

    const gray = await engine.grayscalePdf(host, { mode: "grayscale" });
    expect(gray.bytes.byteLength).toBeGreaterThan(0);
    assertPdfBytesReadable(host);

    const compressed = await engine.compressPdf(host, "low", () => undefined);
    expect(compressed.byteLength).toBeGreaterThan(0);
    assertPdfBytesReadable(host);

    const linear = await engine.linearizePdf(host);
    expect(linear.byteLength).toBeGreaterThan(0);
    assertPdfBytesReadable(host);

    const analysisAgain = await engine.analyzePdf(host);
    expect(analysisAgain.pages).toBe(analysis.pages);
    assertPdfBytesReadable(host);
  }, CHAIN_TIMEOUT_MS);

  it("routes PDF.js, canvas, and OCR operations through the public engine", async () => {
    const host = new Uint8Array(fs.readFileSync(PDF_FIXTURES.BMAUPIN_BASIC));
    const engine = createEngine(await createNodeAdapter());

    const text = await engine.pdfToText(host);
    expect(text.length).toBeGreaterThan(0);

    const images = await engine.pdfToJpeg(host);
    expect(images.length).toBeGreaterThan(0);
    expect(images[0]?.bytes.byteLength).toBeGreaterThan(0);

    const recognized = await engine.ocr(host, "eng");
    expect(typeof recognized).toBe("string");
  }, CHAIN_TIMEOUT_MS);
});
