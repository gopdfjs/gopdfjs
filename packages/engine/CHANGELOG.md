# @gopdfjs/engine

## 0.1.1

### Patch Changes

- dba3636: Add `repository` metadata so npm trusted publishing can attach provenance.
- 78119e7: Fix `extractImages` on Node for PDFs containing embedded JPEG and PNG images by converting `RGB_24BPP`, `RGBA_32BPP`, and `GRAYSCALE_1BPP` pdf.js buffers via `ctx.createImageData` (and handling `ImageBitmap` sources) instead of calling global `new ImageData`.

## 0.2.0

### Minor Changes

- 21fa76a: First public npm release at 0.2.0 (lockstep).

  - `@gopdfjs/engine` — env-agnostic `createEngine(adapter)`; bundles internal `@gopdfjs/*`
  - `@gopdfjs/adapter-browser` — `createBrowserGopdf()`; WASM in tarball
  - `@gopdfjs/adapter-node` — `createNodeGopdf()`; WASM + OCR

  All features via `engine.*()` only.

## 0.2.0

### Minor Changes

- 06eeaa3: First public npm release (0.2.0 lockstep).

  - `@gopdfjs/engine` — `createEngine(adapter)`; env-agnostic
  - `@gopdfjs/adapter-browser` — `createBrowserGopdf()`; WASM vendored
  - `@gopdfjs/adapter-node` — `createNodeGopdf()`; WASM + OCR

  All features via `engine.*()` only.

## 0.2.0

### Minor Changes

- c330860: First public npm release (0.2.0 lockstep).

  - `@gopdfjs/engine` — `createEngine(adapter)`; bundles internal `@gopdfjs/*`; env-agnostic (no browser/Node imports).
  - `@gopdfjs/adapter-browser` — `createBrowserGopdf()`; WASM vendored in tarball.
  - `@gopdfjs/adapter-node` — `createNodeGopdf()`; WASM + OCR ports; integration bytes-chain test lives here.

  All features via `engine.*()` only.
