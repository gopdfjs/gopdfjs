---
"@gopdfjs/engine": patch
---

Add RFC 0008 phase 2 lossy image re-encoding to `compressPdf()`: an optional `quality` (1–100) re-encodes supported JPEG image XObjects and downsamples them through the `gopdf-pdf` object layer, writing a single compact revision so a shrunk image shrinks the whole output. Omitting `quality` keeps phase 1 (lossless FlateDecode) behavior unchanged.
