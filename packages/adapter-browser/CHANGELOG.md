# @gopdfjs/adapter-browser

## 0.1.1

### Patch Changes

- dba3636: Add `repository` metadata so npm trusted publishing can attach provenance.
- Updated dependencies [dba3636]
- Updated dependencies [78119e7]
  - @gopdfjs/engine@0.1.1

## 0.2.0

### Minor Changes

- 21fa76a: First public npm release at 0.2.0 (lockstep).

  - `@gopdfjs/engine` — env-agnostic `createEngine(adapter)`; bundles internal `@gopdfjs/*`
  - `@gopdfjs/adapter-browser` — `createBrowserGopdf()`; WASM in tarball
  - `@gopdfjs/adapter-node` — `createNodeGopdf()`; WASM + OCR

  All features via `engine.*()` only.

### Patch Changes

- Updated dependencies [21fa76a]
  - @gopdfjs/engine@0.2.0

## 0.2.0

### Minor Changes

- 06eeaa3: First public npm release (0.2.0 lockstep).

  - `@gopdfjs/engine` — `createEngine(adapter)`; env-agnostic
  - `@gopdfjs/adapter-browser` — `createBrowserGopdf()`; WASM vendored
  - `@gopdfjs/adapter-node` — `createNodeGopdf()`; WASM + OCR

  All features via `engine.*()` only.

### Patch Changes

- Updated dependencies [06eeaa3]
  - @gopdfjs/engine@0.2.0

## 0.2.0

### Minor Changes

- c330860: First public npm release (0.2.0 lockstep).

  - `@gopdfjs/engine` — `createEngine(adapter)`; bundles internal `@gopdfjs/*`; env-agnostic (no browser/Node imports).
  - `@gopdfjs/adapter-browser` — `createBrowserGopdf()`; WASM vendored in tarball.
  - `@gopdfjs/adapter-node` — `createNodeGopdf()`; WASM + OCR ports; integration bytes-chain test lives here.

  All features via `engine.*()` only.

### Patch Changes

- Updated dependencies [c330860]
  - @gopdfjs/engine@0.2.0
