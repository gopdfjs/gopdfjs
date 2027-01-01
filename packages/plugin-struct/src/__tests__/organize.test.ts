import { describe, it, expect } from "vitest";
import { PDFDocument } from "pdf-lib";
import { organizePdf } from "../organize";
import { createMockPdf } from "./testUtils";

describe("organizePdf", () => {
  it("reorders pages to match the given index list", async () => {
    const source = await PDFDocument.create();
    source.addPage([100, 110]);
    source.addPage([200, 210]);
    source.addPage([300, 310]);
    const pdf = await source.save();
    const out = await organizePdf(pdf, [2, 0, 1]);
    const doc = await PDFDocument.load(out);
    expect(doc.getPageCount()).toBe(3);
    expect(doc.getPages().map((page) => page.getSize())).toEqual([
      { width: 300, height: 310 },
      { width: 100, height: 110 },
      { width: 200, height: 210 },
    ]);
  });

  it("keeps a single page when order has one index", async () => {
    const pdf = await createMockPdf(2);
    const out = await organizePdf(pdf, [1]);
    const doc = await PDFDocument.load(out);
    expect(doc.getPageCount()).toBe(1);
  });
});
