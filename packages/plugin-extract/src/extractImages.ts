import type { GopdfRuntime } from "@gopdfjs/runtime";

const IMAGE_KIND_GRAYSCALE_1BPP = 1;
const IMAGE_KIND_RGB_24BPP = 2;
const IMAGE_KIND_RGBA_32BPP = 3;

type PdfJsImageData = {
  width: number;
  height: number;
  kind?: number;
  data?: Uint8ClampedArray | Uint8Array;
  bitmap?: ImageBitmap;
};

type PdfJsObjPool = {
  get: (id: string, cb: (data: PdfJsImageData | null) => void) => void;
};

type PdfJsImagePage = {
  getOperatorList: () => Promise<{ fnArray: number[]; argsArray: unknown[][] }>;
  objs: PdfJsObjPool;
  commonObjs?: PdfJsObjPool;
};

function hasDrawableImage(img: PdfJsImageData | null | undefined): img is PdfJsImageData {
  return Boolean(img && (img.data || img.bitmap) && img.width > 0 && img.height > 0);
}

export async function extractImages(
  bytes: Uint8Array,
  runtime: GopdfRuntime,
): Promise<{ blob: Blob; name: string; page: number }[]> {
  const pdf = await runtime.loadDocument(bytes);
  const OPS = await runtime.getPdfOps();
  const results: { blob: Blob; name: string; page: number }[] = [];

  for (let i = 1; i <= pdf.numPages; i++) {
    const page = (await pdf.getPage(i)) as unknown as PdfJsImagePage;
    const operatorList = await page.getOperatorList();

    for (let j = 0; j < operatorList.fnArray.length; j++) {
      const fn = operatorList.fnArray[j];
      const args = operatorList.argsArray[j];

      if (fn === OPS.paintImageXObject) {
        const objId = args[0] as string;
        const pool = objId.startsWith("g_") && page.commonObjs ? page.commonObjs : page.objs;
        const img = await new Promise<PdfJsImageData | null>((resolve) => {
          pool.get(objId, resolve);
        });

        if (hasDrawableImage(img)) {
          const blob = await imageDataToBlob(runtime, img);
          results.push({ blob, name: `${objId}.png`, page: i });
        }
      } else if (fn === OPS.paintInlineImageXObject) {
        const img = args[0] as PdfJsImageData | null | undefined;
        if (hasDrawableImage(img)) {
          const blob = await imageDataToBlob(runtime, img);
          results.push({ blob, name: `inline_${i}_${j}.png`, page: i });
        }
      }
    }
  }

  return results;
}

function writeRgbaPixels(dest: Uint8ClampedArray, img: PdfJsImageData): void {
  const { width, height, kind, data } = img;
  if (!data) {
    throw new Error("Image data buffer is missing");
  }

  const pixelCount = width * height;
  const rowBytes = (width + 7) >> 3;
  const grayscale1BppLength = rowBytes * height;

  if (kind === IMAGE_KIND_RGBA_32BPP || (kind === undefined && data.length === pixelCount * 4)) {
    const expected = pixelCount * 4;
    if (data.length !== expected) {
      throw new Error(
        `Invalid RGBA_32BPP image buffer length: expected ${expected}, got ${data.length}`,
      );
    }
    dest.set(data);
    return;
  }

  if (kind === IMAGE_KIND_RGB_24BPP || (kind === undefined && data.length === pixelCount * 3)) {
    const expected = pixelCount * 3;
    if (data.length !== expected) {
      throw new Error(
        `Invalid RGB_24BPP image buffer length: expected ${expected}, got ${data.length}`,
      );
    }
    for (let src = 0, dst = 0; src < expected; src += 3, dst += 4) {
      dest[dst] = data[src];
      dest[dst + 1] = data[src + 1];
      dest[dst + 2] = data[src + 2];
      dest[dst + 3] = 255;
    }
    return;
  }

  if (
    kind === IMAGE_KIND_GRAYSCALE_1BPP ||
    (kind === undefined && data.length === grayscale1BppLength && data.length !== pixelCount)
  ) {
    if (data.length !== grayscale1BppLength) {
      throw new Error(
        `Invalid GRAYSCALE_1BPP image buffer length: expected ${grayscale1BppLength}, got ${data.length}`,
      );
    }
    let dst = 0;
    for (let y = 0; y < height; y++) {
      const rowOffset = y * rowBytes;
      for (let x = 0; x < width; x++) {
        const bit = (data[rowOffset + (x >> 3)] >> (7 - (x & 7))) & 1;
        const value = bit ? 255 : 0;
        dest[dst++] = value;
        dest[dst++] = value;
        dest[dst++] = value;
        dest[dst++] = 255;
      }
    }
    return;
  }

  if (kind === undefined && data.length === pixelCount) {
    for (let src = 0, dst = 0; src < pixelCount; src++, dst += 4) {
      const value = data[src];
      dest[dst] = value;
      dest[dst + 1] = value;
      dest[dst + 2] = value;
      dest[dst + 3] = 255;
    }
    return;
  }

  throw new Error(
    `Unsupported pdf.js image format (kind=${String(kind)}, width=${width}, height=${height}, length=${data.length})`,
  );
}

async function imageDataToBlob(runtime: GopdfRuntime, img: PdfJsImageData): Promise<Blob> {
  const surface = await runtime.createCanvas(img.width, img.height);
  try {
    const ctx = surface.getContext2d();
    if (img.bitmap) {
      ctx.drawImage(img.bitmap, 0, 0, img.width, img.height);
    } else {
      const imageData = ctx.createImageData(img.width, img.height);
      writeRgbaPixels(imageData.data, img);
      ctx.putImageData(imageData, 0, 0);
    }
    const bytes = await surface.toImageBytes("png");
    return new Blob([bytes], { type: "image/png" });
  } finally {
    await surface.dispose();
  }
}
