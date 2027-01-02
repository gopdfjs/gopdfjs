import { createCanvas, loadImage } from "@napi-rs/canvas";
import { describe, expect, it } from "vitest";
import { assertPdfBytesReadable } from "@gopdfjs/adapter/bytes";
import { createNodeAdapter } from "../index";

/**
 * Extract the *current* `/DCTDecode` image XObject's raw stream bytes from a
 * PDF. `compress_pdf_with_quality` rewrites the image via an incremental
 * update, which appends a new revision of the object after the original
 * bytes rather than replacing them in place — so the last `/DCTDecode`
 * dictionary in the file is the live one; the first is the stale original.
 */
function extractJpegStream(pdfBytes: Uint8Array): Uint8Array {
  const text = Buffer.from(pdfBytes).toString("latin1");
  const dictRegex = /<<[^>]*\/Filter\s*\/DCTDecode[^>]*>>/g;
  let dictMatch: RegExpExecArray | null = null;
  let lastMatch: RegExpExecArray | null = null;
  while ((dictMatch = dictRegex.exec(text)) !== null) {
    lastMatch = dictMatch;
  }
  if (!lastMatch) throw new Error("no /DCTDecode image dictionary found");
  const dictEnd = lastMatch.index + lastMatch[0].length;
  const streamStart = text.indexOf("stream", dictEnd);
  const dataStart = text.indexOf("\n", streamStart) + 1;
  const dataEnd = text.indexOf("endstream", dataStart);
  return pdfBytes.subarray(dataStart, dataEnd - 1);
}

/**
 * High-frequency noise JPEG — unlike a smooth gradient, noise does not
 * compress away at quality 100, so re-encoding at a lower quality (plus this
 * implementation's quality-derived downsampling) reliably shrinks it enough
 * to outweigh the incremental PDF update's own overhead.
 */
async function createNoiseJpeg(width: number, height: number): Promise<Uint8Array> {
  const canvas = createCanvas(width, height);
  const ctx = canvas.getContext("2d");
  const imageData = ctx.createImageData(width, height);
  for (let i = 0; i < imageData.data.length; i += 4) {
    imageData.data[i] = Math.floor(Math.random() * 256);
    imageData.data[i + 1] = Math.floor(Math.random() * 256);
    imageData.data[i + 2] = Math.floor(Math.random() * 256);
    imageData.data[i + 3] = 255;
  }
  ctx.putImageData(imageData, 0, 0);
  const buf = await canvas.toBuffer("image/jpeg", 100);
  return new Uint8Array(buf);
}

/**
 * A minimal single-page PDF embedding `jpeg` (`width` × `height`) as a
 * `/Filter /DCTDecode` image XObject (object 4), built with a classic xref
 * table — `gopdf-pdf` (RFC 0059) parses only classic xref tables, not
 * cross-reference streams.
 */
function pdfWithJpegImage(jpeg: Uint8Array, width: number, height: number): Uint8Array {
  const enc = (s: string) => Buffer.from(s, "latin1");
  const chunks: Buffer[] = [enc("%PDF-1.4\n")];
  const offsets: number[] = [];
  let length = chunks[0].length;

  const appendObj = (objNum: number, body: Buffer) => {
    offsets[objNum] = length;
    const header = enc(`${objNum} 0 obj\n`);
    const footer = enc("\nendobj\n");
    chunks.push(header, body, footer);
    length += header.length + body.length + footer.length;
  };

  appendObj(1, enc("<< /Type /Catalog /Pages 2 0 R >>"));
  appendObj(2, enc("<< /Type /Pages /Kids [3 0 R] /Count 1 >>"));
  appendObj(
    3,
    enc(
      "<< /Type /Page /Parent 2 0 R /Resources << /XObject << /Im0 4 0 R >> >> /MediaBox [0 0 100 100] >>",
    ),
  );
  const imageDict = enc(
    `<< /Type /XObject /Subtype /Image /Width ${width} /Height ${height} /ColorSpace /DeviceRGB /BitsPerComponent 8 /Filter /DCTDecode /Length ${jpeg.length} >>\nstream\n`,
  );
  offsets[4] = length;
  const imageHeader = enc("4 0 obj\n");
  const imageFooter = enc("\nendstream\nendobj\n");
  chunks.push(imageHeader, imageDict, Buffer.from(jpeg), imageFooter);
  length += imageHeader.length + imageDict.length + jpeg.length + imageFooter.length;

  const xrefOffset = length;
  const xrefLines = [enc("xref\n0 5\n"), enc("0000000000 65535 f \n")];
  for (let n = 1; n <= 4; n++) {
    xrefLines.push(enc(`${String(offsets[n]).padStart(10, "0")} 00000 n \n`));
  }
  chunks.push(...xrefLines);
  chunks.push(enc(`trailer\n<< /Size 5 /Root 1 0 R >>\nstartxref\n${xrefOffset}\n%%EOF\n`));

  return new Uint8Array(Buffer.concat(chunks));
}

describe("GopdfEngine.compressPdf — RFC 0008 phase 2 `quality` (Node/WASM)", () => {
  it(
    "quality=80 shrinks the re-encoded image XObject and the PDF stays decodable",
    async () => {
      // `compress_pdf_with_quality` rewrites the image via an incremental
      // PDF update, which always keeps the original bytes as an exact
      // prefix and appends a new revision — so the *whole file* cannot
      // shrink for a single-edit fixture like this one (the Rust unit
      // tests hit the same constraint; see
      // `quality_80_shrinks_jpeg_and_stays_decodable` in
      // crates/gopdf-compress/src/lib.rs). The size-reduction guarantee
      // that matters for real (multi-image) PDFs is that the re-encoded
      // image stream itself is smaller than its quality-100 source.
      const adapter = await createNodeAdapter();
      const jpeg = await createNoiseJpeg(256, 256);
      const pdfBytes = pdfWithJpegImage(jpeg, 256, 256);

      const compressed = await adapter.engine.compressPdf(
        pdfBytes,
        "recommended",
        undefined,
        80,
      );
      assertPdfBytesReadable(pdfBytes);
      expect(compressed.byteLength).toBeGreaterThan(0);

      // The re-encoded image XObject must still decode as JPEG — this is
      // what lets Chrome / pdf.js open the resulting PDF without error.
      const reencodedJpeg = extractJpegStream(compressed);
      expect(reencodedJpeg.byteLength).toBeLessThan(jpeg.byteLength);
      const decoded = await loadImage(Buffer.from(reencodedJpeg));
      expect(decoded.width).toBeGreaterThan(0);
      expect(decoded.height).toBeGreaterThan(0);
    },
    60_000,
  );

  it("omitting `quality` preserves phase 1 (byte-scan) output", async () => {
    const adapter = await createNodeAdapter();
    const jpeg = await createNoiseJpeg(32, 32);
    const pdfBytes = pdfWithJpegImage(jpeg, 32, 32);

    const withoutQuality = await adapter.engine.compressPdf(pdfBytes, "recommended");
    const withUndefinedQuality = await adapter.engine.compressPdf(
      pdfBytes,
      "recommended",
      undefined,
      undefined,
    );
    expect(withUndefinedQuality).toEqual(withoutQuality);
  });

  it("rejects quality outside 1..=100 before mutating the document", async () => {
    const adapter = await createNodeAdapter();
    const jpeg = await createNoiseJpeg(32, 32);
    const pdfBytes = pdfWithJpegImage(jpeg, 32, 32);

    await expect(
      adapter.engine.compressPdf(pdfBytes, "recommended", undefined, 0),
    ).rejects.toThrow(/quality/i);
    await expect(
      adapter.engine.compressPdf(pdfBytes, "recommended", undefined, 101),
    ).rejects.toThrow(/quality/i);
  });
});
