---
"@gopdfjs/engine": patch
---

Fix `extractImages` on Node for PDFs containing embedded JPEG and PNG images by converting `RGB_24BPP`, `RGBA_32BPP`, and `GRAYSCALE_1BPP` pdf.js buffers via `ctx.createImageData` (and handling `ImageBitmap` sources) instead of calling global `new ImageData`.
