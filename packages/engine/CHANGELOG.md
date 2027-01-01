# @gopdfjs/engine

## 0.1.1

### Patch Changes

- dba3636: Add `repository` metadata so npm trusted publishing can attach provenance.
- 78119e7: Fix `extractImages` on Node for PDFs containing embedded JPEG and PNG images by converting `RGB_24BPP`, `RGBA_32BPP`, and `GRAYSCALE_1BPP` pdf.js buffers via `ctx.createImageData` (and handling `ImageBitmap` sources) instead of calling global `new ImageData`.

## 0.1.0

First public npm release (2026-07-11).

- `createEngine(adapter)`, env-agnostic; bundles the internal `@gopdfjs/*` packages. All features via `engine.*()`.
