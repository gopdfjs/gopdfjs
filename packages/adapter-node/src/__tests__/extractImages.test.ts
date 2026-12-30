import { createCanvas, loadImage } from "@napi-rs/canvas";
import { describe, expect, it } from "vitest";
import { assertPdfBytesReadable } from "@gopdfjs/adapter/bytes";
import { createEngine } from "@gopdfjs/engine";
import { createNodeAdapter } from "../index";

const PNG_SIGNATURE = new Uint8Array([0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a]);

async function createSolidImage(
  width: number,
  height: number,
  color: string,
  mimeType: "image/jpeg" | "image/png",
): Promise<Uint8Array> {
  const canvas = createCanvas(width, height);
  const ctx = canvas.getContext("2d");
  ctx.fillStyle = color;
  ctx.fillRect(0, 0, width, height);
  const buf =
    mimeType === "image/jpeg"
      ? await canvas.toBuffer("image/jpeg", 95)
      : await canvas.toBuffer("image/png");
  return new Uint8Array(buf);
}

async function readCenterPixel(pngBytes: Uint8Array, expectedW: number, expectedH: number) {
  const decoded = await loadImage(Buffer.from(pngBytes));
  expect(decoded.width).toBe(expectedW);
  expect(decoded.height).toBe(expectedH);
  const canvas = createCanvas(decoded.width, decoded.height);
  const ctx = canvas.getContext("2d");
  ctx.drawImage(decoded, 0, 0);
  const pixel = ctx.getImageData(Math.floor(expectedW / 2), Math.floor(expectedH / 2), 1, 1).data;
  return Array.from(pixel);
}

describe("public Node engine API — extractImages", () => {
  it.each([
    {
      label: "JPEG",
      width: 16,
      height: 12,
      color: "rgb(200, 50, 100)",
      mimeType: "image/jpeg" as const,
      expectedRgba: [200, 50, 100, 255],
      tolerance: 10,
    },
    {
      label: "opaque RGB PNG",
      width: 20,
      height: 14,
      color: "rgb(40, 160, 220)",
      mimeType: "image/png" as const,
      expectedRgba: [40, 160, 220, 255],
      tolerance: 2,
    },
    {
      label: "transparent RGBA PNG",
      width: 12,
      height: 10,
      color: "rgba(10, 120, 240, 0.5)",
      mimeType: "image/png" as const,
      expectedRgba: [10, 120, 240, 128],
      tolerance: 4,
    },
  ])(
    "extracts decodable $label with expected dimensions and pixels",
    async ({ width, height, color, mimeType, expectedRgba, tolerance }) => {
      const engine = createEngine(await createNodeAdapter());
      const imageBytes = await createSolidImage(width, height, color, mimeType);
      const pdfBytes = await engine.jpgToPdf([{ bytes: imageBytes, mimeType }]);

      const results = await engine.extractImages(pdfBytes);
      assertPdfBytesReadable(pdfBytes);

      expect(results).toHaveLength(1);
      expect(results[0].page).toBe(1);
      expect(results[0].blob.type).toBe("image/png");
      expect(results[0].blob.size).toBeGreaterThan(0);

      const outBytes = new Uint8Array(await results[0].blob.arrayBuffer());
      expect(outBytes.subarray(0, 8)).toEqual(PNG_SIGNATURE);

      const pixel = await readCenterPixel(outBytes, width, height);
      for (let channel = 0; channel < 4; channel++) {
        expect(Math.abs(pixel[channel] - expectedRgba[channel])).toBeLessThanOrEqual(tolerance);
      }
    },
    60_000,
  );
});
