import { describe, expect, it, vi } from "vitest";

// happy-dom's `fetch()` cannot load the co-located `.wasm` file (no dev
// server), so `loadGopdfWasm()`'s real `init()` path is unreachable here —
// covered instead by `apps/demo/e2e/tools/compress.spec.ts`'s quality=80
// case in a real browser. This test mocks the WASM boundary to cover what
// Vitest *can* verify: `createBrowserEngine().compressPdf` forwards its
// `(bytes, level, onProgress, quality)` arguments to
// `compress_pdf_with_quality`'s `(bytes, level, quality, progress)` in the
// right positions — the same kind of argument-order mistake RFC 0008's
// duplicate `quality` declaration in `GopdfEngine` let through.
const compressPdfWithQuality = vi.fn((bytes: Uint8Array) => bytes);
vi.mock("../loadWasm", () => ({
  loadGopdfWasm: vi.fn(async () => ({
    compress_pdf_with_quality: compressPdfWithQuality,
    encode_images: vi.fn(),
    grayscale_pdf: vi.fn(),
    linearize_pdf: vi.fn(),
  })),
}));

import { createBrowserEngine } from "../engine";

describe("createBrowserEngine().compressPdf — RFC 0008 phase 2 quality routing", () => {
  it("forwards quality and a wrapped progress callback to the WASM export", async () => {
    const engine = await createBrowserEngine();
    const bytes = new Uint8Array([1, 2, 3]);
    const onProgress = vi.fn();

    await engine.compressPdf(bytes, "recommended", onProgress, 80);

    expect(compressPdfWithQuality).toHaveBeenCalledTimes(1);
    const [calledBytes, calledLevel, calledQuality, calledProgress] =
      compressPdfWithQuality.mock.calls[0]!;
    expect(calledBytes).toBe(bytes);
    expect(calledLevel).toBe("recommended");
    expect(calledQuality).toBe(80);
    expect(typeof calledProgress).toBe("function");

    (calledProgress as (p: number) => void)(0.5);
    expect(onProgress).toHaveBeenCalledWith(0.5);
  });

  it("omitting quality forwards undefined, not the progress callback's position", async () => {
    const engine = await createBrowserEngine();
    const bytes = new Uint8Array([4, 5, 6]);

    await engine.compressPdf(bytes, "low");

    const [, , calledQuality, calledProgress] = compressPdfWithQuality.mock.calls.at(-1)!;
    expect(calledQuality).toBeUndefined();
    expect(calledProgress).toBeUndefined();
  });
});
