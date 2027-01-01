import { afterEach, describe, expect, it, vi } from "vitest";
import type { GopdfRuntime } from "@gopdfjs/runtime";
import { extractImages } from "../extractImages";

const OPS = {
  paintImageXObject: 85,
  paintInlineImageXObject: 86,
};

type CapturedCall = {
  width: number;
  height: number;
  putPixels?: Uint8ClampedArray;
  drawnBitmap?: { source: unknown; x: number; y: number; w: number; h: number };
  disposed: boolean;
};

function createMockRuntime(options: {
  fnArray: number[];
  argsArray: unknown[][];
  objs?: Record<string, unknown>;
  commonObjs?: Record<string, unknown>;
  toImageBytes?: () => Promise<Uint8Array>;
}) {
  const calls: CapturedCall[] = [];

  const runtime: GopdfRuntime = {
    loadDocument: async () => ({
      numPages: 1,
      getPage: async () =>
        ({
          getOperatorList: async () => ({
            fnArray: options.fnArray,
            argsArray: options.argsArray,
          }),
          objs: {
            get: (id: string, cb: (data: unknown) => void) => cb(options.objs?.[id] ?? null),
          },
          commonObjs: {
            get: (id: string, cb: (data: unknown) => void) => cb(options.commonObjs?.[id] ?? null),
          },
        }) as unknown as Awaited<ReturnType<Awaited<ReturnType<GopdfRuntime["loadDocument"]>>["getPage"]>>,
    }),
    getPdfOps: async () => OPS,
    createCanvas: async (width: number, height: number) => {
      const record: CapturedCall = { width, height, disposed: false };
      calls.push(record);
      return {
        width,
        height,
        getContext2d: () =>
          ({
            createImageData: (w: number, h: number) => ({
              width: w,
              height: h,
              data: new Uint8ClampedArray(w * h * 4),
            }),
            putImageData: (imgData: { data: Uint8ClampedArray }) => {
              record.putPixels = new Uint8ClampedArray(imgData.data);
            },
            drawImage: (source: unknown, x: number, y: number, w: number, h: number) => {
              record.drawnBitmap = { source, x, y, w, h };
            },
          }) as unknown as CanvasRenderingContext2D,
        toImageBytes: options.toImageBytes ?? (async () => new Uint8Array([137, 80, 78, 71])),
        dispose: async () => {
          record.disposed = true;
        },
      };
    },
  };

  return { runtime, calls };
}

describe("extractImages", () => {
  afterEach(() => {
    vi.unstubAllGlobals();
  });

  it("converts RGB_24BPP Uint8ClampedArray (JPEG) to RGBA without global ImageData", async () => {
    vi.stubGlobal("ImageData", undefined);
    const { runtime, calls } = createMockRuntime({
      fnArray: [OPS.paintImageXObject],
      argsArray: [["img_p0_1"]],
      objs: {
        img_p0_1: {
          width: 2,
          height: 1,
          kind: 2,
          data: new Uint8ClampedArray([200, 50, 100, 10, 20, 30]),
        },
      },
    });

    const results = await extractImages(new Uint8Array([1]), runtime);
    expect(results).toHaveLength(1);
    expect(results[0].name).toBe("img_p0_1.png");
    expect(results[0].page).toBe(1);
    expect(results[0].blob.type).toBe("image/png");
    expect(calls[0].putPixels).toEqual(
      new Uint8ClampedArray([200, 50, 100, 255, 10, 20, 30, 255]),
    );
    expect(calls[0].disposed).toBe(true);
  });

  it("converts RGB_24BPP Uint8Array (opaque PNG) to RGBA without global ImageData", async () => {
    vi.stubGlobal("ImageData", undefined);
    const { runtime, calls } = createMockRuntime({
      fnArray: [OPS.paintImageXObject],
      argsArray: [["img_p0_2"]],
      objs: {
        img_p0_2: {
          width: 2,
          height: 1,
          kind: 2,
          data: new Uint8Array([40, 160, 220, 1, 2, 3]),
        },
      },
    });

    const results = await extractImages(new Uint8Array([1]), runtime);
    expect(results).toHaveLength(1);
    expect(calls[0].putPixels).toEqual(new Uint8ClampedArray([40, 160, 220, 255, 1, 2, 3, 255]));
    expect(calls[0].disposed).toBe(true);
  });

  it("preserves RGBA_32BPP pixels including alpha channel", async () => {
    const rgba = new Uint8ClampedArray([10, 120, 240, 127, 255, 0, 0, 0]);
    const { runtime, calls } = createMockRuntime({
      fnArray: [OPS.paintImageXObject],
      argsArray: [["img_rgba"]],
      objs: {
        img_rgba: {
          width: 2,
          height: 1,
          kind: 3,
          data: rgba,
        },
      },
    });

    const results = await extractImages(new Uint8Array([1]), runtime);
    expect(results).toHaveLength(1);
    expect(calls[0].putPixels).toEqual(rgba);
    expect(calls[0].disposed).toBe(true);
  });

  it("unpacks GRAYSCALE_1BPP MSB-first with non-byte-aligned width (10x2)", async () => {
    // Row 0: 10101010 11xxxxxx -> bytes [0b10101010, 0b11000000]
    // Row 1: 00000000 01xxxxxx -> bytes [0b00000000, 0b01000000]
    const bits = new Uint8Array([0b10101010, 0b11000000, 0b00000000, 0b01000000]);
    const { runtime, calls } = createMockRuntime({
      fnArray: [OPS.paintImageXObject],
      argsArray: [["img_1bpp"]],
      objs: {
        img_1bpp: {
          width: 10,
          height: 2,
          kind: 1,
          data: bits,
        },
      },
    });

    const results = await extractImages(new Uint8Array([1]), runtime);
    expect(results).toHaveLength(1);

    const expectedBits = [
      1, 0, 1, 0, 1, 0, 1, 0, 1, 1,
      0, 0, 0, 0, 0, 0, 0, 0, 0, 1,
    ];
    const expected = new Uint8ClampedArray(expectedBits.length * 4);
    for (let i = 0; i < expectedBits.length; i++) {
      const v = expectedBits[i] ? 255 : 0;
      expected[i * 4] = v;
      expected[i * 4 + 1] = v;
      expected[i * 4 + 2] = v;
      expected[i * 4 + 3] = 255;
    }

    expect(calls[0].putPixels).toEqual(expected);
    expect(calls[0].disposed).toBe(true);
  });

  it("draws ImageBitmap sources via ctx.drawImage without requiring img.data", async () => {
    const fakeBitmap = { width: 4, height: 3 } as unknown as ImageBitmap;
    const { runtime, calls } = createMockRuntime({
      fnArray: [OPS.paintImageXObject],
      argsArray: [["img_bitmap"]],
      objs: {
        img_bitmap: {
          width: 4,
          height: 3,
          bitmap: fakeBitmap,
        },
      },
    });

    const results = await extractImages(new Uint8Array([1]), runtime);
    expect(results).toHaveLength(1);
    expect(calls[0].putPixels).toBeUndefined();
    expect(calls[0].drawnBitmap).toEqual({ source: fakeBitmap, x: 0, y: 0, w: 4, h: 3 });
    expect(calls[0].disposed).toBe(true);
  });

  it("extracts inline images and resolves g_* IDs from commonObjs", async () => {
    const { runtime, calls } = createMockRuntime({
      fnArray: [OPS.paintImageXObject, OPS.paintInlineImageXObject],
      argsArray: [
        ["g_shared_img"],
        [
          {
            width: 1,
            height: 1,
            kind: 2,
            data: new Uint8Array([12, 34, 56]),
          },
        ],
      ],
      commonObjs: {
        g_shared_img: {
          width: 1,
          height: 1,
          kind: 2,
          data: new Uint8Array([78, 90, 12]),
        },
      },
    });

    const results = await extractImages(new Uint8Array([1]), runtime);
    expect(results.map((r) => r.name)).toEqual(["g_shared_img.png", "inline_1_1.png"]);
    expect(calls[0].putPixels).toEqual(new Uint8ClampedArray([78, 90, 12, 255]));
    expect(calls[1].putPixels).toEqual(new Uint8ClampedArray([12, 34, 56, 255]));
  });

  it("disposes canvas surface even when toImageBytes rejects", async () => {
    const { runtime, calls } = createMockRuntime({
      fnArray: [OPS.paintImageXObject],
      argsArray: [["img_fail"]],
      objs: {
        img_fail: {
          width: 1,
          height: 1,
          kind: 3,
          data: new Uint8ClampedArray([0, 0, 0, 255]),
        },
      },
      toImageBytes: async () => {
        throw new Error("encode failed");
      },
    });

    await expect(extractImages(new Uint8Array([1]), runtime)).rejects.toThrow("encode failed");
    expect(calls[0].disposed).toBe(true);
  });
});
