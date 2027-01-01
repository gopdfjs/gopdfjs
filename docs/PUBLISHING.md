# Publishing `@gopdfjs/*`

RFC 0058 §2.2 / §3.5 — **this repo ships npm libraries only.**  
CLI + MCP → **[`gopdf-cli`](https://github.com/gopdfjs/gopdf-cli)** (separate repo — **not** an OSS gate).

## Golden rule

**All product features via `engine.*()` on `Gopdf`.** Apps **never** import `@gopdfjs/plugin-*`, `@gopdfjs/runtime`, `@gopdfjs/wasm`, etc.

```ts
import { createEngine } from "@gopdfjs/engine";
import { createBrowserAdapter } from "@gopdfjs/adapter-browser";

const engine = createEngine(await createBrowserAdapter());
await engine.compressPdf(bytes, "recommended");
```

## v1 public npm — install these three only

| Package | Apps import |
|---------|-------------|
| `@gopdfjs/engine` | `createEngine(adapter)` + `Gopdf` types |
| `@gopdfjs/adapter-browser` | `createBrowserAdapter()` |
| `@gopdfjs/adapter-node` | `createNodeAdapter()` |

**Not v1 public:** `@gopdfjs/adapter` (custom adapter story not ready).

## Monorepo-internal — `private: true`, not consumer npm

RFC 0058 §2.1 — implementation stays in repo; **禁止产品 import**:

| Path | Role |
|------|------|
| `@gopdfjs/plugin-*` | Feature impl — engine wires only |
| `@gopdfjs/runtime` | Plugin capability API |
| `@gopdfjs/plugin` | Domain types |
| `@gopdfjs/model` | Shared shapes |
| `@gopdfjs/adapter` | Port contracts (engine + adapters) |
| `@gopdfjs/wasm` | WASM bindgen `pkg/` |
| `@gopdfjs/fixtures` | Dev/e2e only |

Engine **bundles** internal `@gopdfjs/*` at publish build — consumers do not add `@gopdfjs/plugin-shrink` etc.

## OSS publish gate (this repo)

| Gate | Command / artifact |
|------|---------------------|
| Public export guards | `pnpm check:public-exports` · `check:layer-deps` |
| Vite publish sanity | **`pnpm check:vite-sanity`** — manual / pre-release only (not in `pnpm release -y`) |
| Unit tests | `pnpm test` · `pnpm test:rust` |
| Browser acceptance | `pnpm test:e2e` |
| Build | **Closed.** Vite library mode emits `dist/` for `@gopdfjs/engine`, `@gopdfjs/adapter-browser`, and `@gopdfjs/adapter-node` (`pnpm --filter=@gopdfjs/engine --filter=@gopdfjs/adapter-browser --filter=@gopdfjs/adapter-node build`). Not an open gap. |
| npm metadata | `publishConfig.access: public` on those 3 only |

**Not in this repo:** `gopdf-cli` subcommands · MCP install · ilovepdf UI.

## Local dev — `@systembug/pangu`

Root **`pangu.config.json`** lists workspace demos (`package` must have a `"dev"` script; `value` is the CLI arg):

```bash
pnpm build:wasm   # once
pnpm dev          # interactive menu
pnpm dev demo     # direct — browser acceptance (@gopdfjs/demo-react)
pnpm dev site     # direct — docs landing (@gopdfjs/site)
```

Never `pnpm dev dev` — second arg is the demo **value** from config, not the script name.

Public packages expose **`exports.development` → `./src/*.ts`**. Vite resolves source directly — **no `dist/` build for local dev**.

`publishConfig.exports` drops that `development` condition. `pnpm pack` / npm publish therefore resolve only `./dist/*`. Packed consumers must not import `src/`. Check with `pnpm check:pack-exports`.

## Release — `@systembug/qingniao` + changesets

Tooling (root `package.json`):

```json
"dev": "pangu",
"release": "qingniao",
"changeset": "changeset"
```

**One-time setup** (already done in repo):

```bash
pnpm add -D @systembug/pangu @systembug/qingniao @changesets/cli
pnpm exec qingniao changeset-init
```

Optional **`qingniao.config.json`**: `{ "publish": { "skipExisting": true } }`.

**`.changeset/config.json`** — three public packages in **`fixed`** (lockstep version); all private workspace packages in **`ignore`**.

### Release flow

Routine releases go through GitHub Actions ([RFC 0062](../.spec/rfc/0062-github-actions-release-pipeline.md)). `develop` never runs `npm publish`.

1. Feature work lands on `develop` by pull request. The required check is the `verify` job in `.github/workflows/ci.yml` (`pnpm format:check`, `pnpm validate`, `pnpm test:e2e`). A diff under `packages/` or `crates/` must add a `.changeset/*.md` file.
2. Monday 15:00 UTC, `.github/workflows/promote-develop.yml` opens or updates `develop` → `main` and merge-commits it after `verify` is green. Re-run it with `workflow_dispatch` when you do not want to wait for Monday.
3. Push to `main` runs `.github/workflows/release.yml`. Pending changesets: `pnpm validate`, `pnpm check:vite-sanity`, then `pnpm exec qingniao --yes`. No pending changeset: the job exits 0 and does not publish. `workflow_dispatch` on this workflow is dry-run only.
4. After a publish, the workflow opens `main` → `develop` (`chore: back-merge release commits into develop`). Review that pull request; it is not auto-merged.
5. Verify:

Manual OTP stays the escape hatch when Actions cannot publish. In a terminal: `pnpm login` if needed, then **`pnpm release -y`**, and enter the NPM 2FA OTP at the prompt. Do not put an NPM token in the workflow to replace trusted publishing.

One-time repository setup (not in YAML):

| Setting | Value |
|---------|--------|
| Branch `develop` | Create from `main` after the pipeline files are on `main` |
| Secret `RELEASE_GITHUB_TOKEN` | Fine-grained PAT or GitHub App. Contents and pull requests: read/write. Its pushes must be allowed to trigger workflows. The default `GITHUB_TOKEN` will not start `release.yml` or `deploy-site.yml` after the weekly merge |
| Branch protection `develop` and `main` | Pull request required. Required check: `verify`. No force push |
| npm trusted publisher, each public package | This GitHub repository, workflow `release.yml`, action **`npm publish`** (not only `npm stage publish`) |

`actions/setup-node` in these workflows must not set `registry-url`. That writes a token `.npmrc` and hides OIDC.

```bash
npm view @gopdfjs/engine version
npm view @gopdfjs/adapter-browser version
npm view @gopdfjs/adapter-node version
```

`package.json` version + CHANGELOG must match after `changeset version` (qingniao runs this in the release pipeline).

**Before first publish:** `@gopdfjs/*` return 404 on npm until the first successful release.

## Automated guards

- `pnpm check:layer-deps` — `plugin-*` prod deps must not pull `@gopdfjs/adapter*` / `engine`
- `pnpm check:public-exports` — engine exports only `"."`; adapter barrels must not re-export engine/plugins/WASM
- `pnpm check:vite-sanity` — **manual only** (not in qingniao release); builds 3 public packages; no private `@gopdfjs/*` in published JS/d.ts
- `pnpm check:pack-exports` — packs the 3 public packages and checks Node resolves `dist/` (including `--conditions=development`)

## Bundler guidance (browser consumers)

### How `@gopdfjs/adapter-browser` loads WASM (no manual asset paths)

Install only the public browser packages — never `@gopdfjs/wasm` or `@gopdfjs/plugin-*`:

```bash
pnpm add @gopdfjs/engine @gopdfjs/adapter-browser
```

- `@gopdfjs/adapter-browser` exports only `"."` (`./dist/index.js` + `./dist/index.d.ts` in published tarballs). There is no public `.wasm` subpath export, and `createBrowserAdapter()` takes no WASM path argument.
- Internally, `createBrowserAdapter()` calls the `wasm-pack --target web` initializer (`init()`) with no arguments:
  - **Published npm tarball (`dist/`):** the Vite library build emits `dist/index.js` with `gopdf_wasm_bg.wasm` inlined as `new URL("data:application/wasm;base64,...", import.meta.url)` and also ships `dist/gopdf_wasm_bg.wasm` co-located beside `dist/index.js`. Consumers do **not** copy `.wasm` files into `public/` or guess a `node_modules/.../*.wasm` path.
  - **Monorepo workspace (`exports.development`):** resolving `./src/index.ts` (as in `apps/demo`) resolves `new URL("gopdf_wasm_bg.wasm", import.meta.url)` relative to `packages/wasm/pkg/gopdf_wasm.js` after `pnpm build:wasm`.
- **Main-thread DOM requirement:** `createBrowserAdapter()` requires a browser DOM `document` (run it on the main/window thread, not inside a Web Worker — its canvas port creates `<canvas>` elements via `document` and throws `Browser adapter requires DOM document` when `document` is undefined).
- **Related runtime assets:** `createBrowserAdapter()` defaults `pdfjs-dist`'s `GlobalWorkerOptions.workerSrc` to `unpkg.com` only if unset. Offline or strict-CSP apps can set `GlobalWorkerOptions.workerSrc` to a bundler-emitted asset URL for `pdfjs-dist/build/pdf.worker.min.mjs` before calling `createBrowserAdapter()`.

### Vite

Install the required Vite plugins (matching `apps/demo/vite.config.ts`):

```bash
pnpm add -D vite-plugin-wasm vite-plugin-top-level-await
```

Configure `vite.config.ts`:

```ts
import { defineConfig } from "vite";
import wasm from "vite-plugin-wasm";
import topLevelAwait from "vite-plugin-top-level-await";

export default defineConfig({
  plugins: [wasm(), topLevelAwait()],
  optimizeDeps: {
    exclude: ["@gopdfjs/engine", "@gopdfjs/adapter-browser"],
  },
  worker: {
    format: "es",
    plugins: () => [wasm(), topLevelAwait()],
  },
});
```

- `plugins: [wasm(), topLevelAwait()]` enables WebAssembly and top-level await transforms for app builds.
- `optimizeDeps.exclude: ["@gopdfjs/engine", "@gopdfjs/adapter-browser"]` keeps Vite's dev pre-bundler from relocating the adapter into `node_modules/.vite/deps/` and breaking `import.meta.url`-relative asset resolution. In a monorepo using `exports.development`, also include the workspace root in `server.fs.allow` (see `apps/demo/vite.config.ts`).
- `worker: { format: "es", plugins: () => [wasm(), topLevelAwait()] }` mirrors `apps/demo/vite.config.ts` and applies to Vite-bundled ES module Web Workers in the host app (for example, a locally bundled `pdfjs-dist` worker or app-owned workers that use WASM or top-level await). It does **not** allow running `createBrowserAdapter()` inside a Web Worker — `createBrowserAdapter()` requires a browser DOM `document` on the main/window thread.
- No `assetsInclude` entry or manual copy of `gopdf_wasm_bg.wasm` is needed.

Load the engine on the browser main/window thread through the public consumer API (reuse one initialized engine per session):

```ts
import { createEngine } from "@gopdfjs/engine";
import { createBrowserAdapter } from "@gopdfjs/adapter-browser";

let enginePromise: ReturnType<typeof bootEngine> | null = null;

async function bootEngine() {
  const adapter = await createBrowserAdapter();
  return createEngine(adapter);
}

export async function compressPdfInBrowser(pdfBytes: Uint8Array) {
  enginePromise ??= bootEngine();
  const engine = await enginePromise;
  return engine.compressPdf(pdfBytes, "recommended");
}
```

### Webpack 5

Webpack 5 handles `new URL(..., import.meta.url)` asset dependencies and `data:` URIs natively — no extra webpack WASM plugin or `copy-webpack-plugin` copy of `gopdf_wasm_bg.wasm` is needed.

Configure `webpack.config.js`:

```js
export default {
  output: {
    // Resolves emitted asset URLs relative to the serving path (or set an explicit CDN/subpath prefix).
    publicPath: "auto",
    assetModuleFilename: "assets/[name].[contenthash][ext]",
  },
  experiments: {
    asyncWebAssembly: true,
    topLevelAwait: true,
  },
  module: {
    parser: {
      javascript: {
        // Required so webpack 5 rewrites `new URL(..., import.meta.url)` automatically
        // (both default to `true`, but custom configs or frameworks may override them).
        url: true,
        importMeta: true,
      },
    },
    rules: [
      // Emit `.wasm` referenced via `new URL(..., import.meta.url)` as a fetchable asset URL
      // instead of compiling it as an ES-imported WebAssembly module.
      {
        test: /\.wasm$/,
        type: "asset/resource",
      },
      // Decode the published bundle's inlined `data:application/wasm;base64,...` URL into an
      // emitted `.wasm` asset file with a hashed URL (avoids needing `connect-src data:` in CSP).
      {
        mimetype: "application/wasm",
        type: "asset/resource",
      },
    ],
  },
};
```

- **No guessed WASM paths:** webpack 5 intercepts `new URL(..., import.meta.url)` inside `@gopdfjs/adapter-browser`, emits the `.wasm` asset under `output.path` using `assetModuleFilename`, and rewrites the runtime URL against `output.publicPath`.
- **MIME type:** serve emitted `.wasm` files with `Content-Type: application/wasm` so `WebAssembly.instantiateStreaming` succeeds (`webpack-dev-server` sets this by default; configure your static host or reverse proxy for production).
- **Next.js (webpack):** call `createBrowserAdapter()` only in `"use client"` modules (never `createNodeAdapter()` in client bundles) and apply the `experiments` and `asset/resource` rules in `next.config.*`'s `webpack(config)` hook.
- **Consumer code:** identical to Vite — call `createEngine(await createBrowserAdapter())` from `@gopdfjs/engine` and `@gopdfjs/adapter-browser`.

### Browser bundler troubleshooting

| Symptom | Cause / fix |
|---------|-------------|
| `404` fetching `.wasm` in Vite dev | Keep `@gopdfjs/engine` and `@gopdfjs/adapter-browser` in `optimizeDeps.exclude` (and add workspace root to `server.fs.allow` in monorepo dev) |
| `WebAssembly.instantiateStreaming` MIME warning | Serve `.wasm` assets with `Content-Type: application/wasm` on your dev/static server |
| CSP blocks WASM fetch or compile | Allow `script-src 'wasm-unsafe-eval'`; either emit `.wasm` via webpack `asset/resource` or allow `connect-src data:` when using the inlined bundle directly |
| `pdf.worker.min.mjs` blocked offline or by CSP | Set `GlobalWorkerOptions.workerSrc` from `pdfjs-dist` to a locally bundled worker URL before calling `createBrowserAdapter()` |

See RFC 0057 §4.3 for the monorepo build pipeline details.

## Versioning and changelog entries

The three published packages use lockstep versions until the API freeze:
`@gopdfjs/engine`, `@gopdfjs/adapter-browser`, and `@gopdfjs/adapter-node`.
They are the only entries in the `fixed` group in `.changeset/config.json`,
so a changeset for any one of them versions all three together. Changesets
also writes the release notes into each package's `CHANGELOG.md` when
`changeset version` runs (including the `changeset version` step in qingniao's
release pipeline).

Every pull request with a diff under `packages/` or `crates/` must include a
new `.changeset/*.md` file. This is enforced by `scripts/require-changeset.mjs`
in CI; the changeset README does not count. This requirement applies to
private package implementation and test changes too. Docs, demo, spec, and
site-only changes do not require a changeset unless the PR also changes a
guarded path. For a guarded change, choose the public package whose release
best represents the consumer impact. Internal implementation changes exposed
through the engine should name `@gopdfjs/engine`.

The `fixed` group makes all three package versions bump together when any one
of them is named. It does not copy a changeset summary into omitted packages'
changelogs: with `@changesets/cli/changelog`, the named package receives the
summary and fixed-group siblings receive an `Updated dependencies` entry.
When one change should have the same user-facing release note in all three
changelogs, name all three packages in the frontmatter, as in this example:

Choose the bump by consumer impact: `patch` for compatible fixes and small
improvements, `minor` for compatible additions, and `major` for breaking
changes. Keep the existing `0.x` version line until API freeze; do not use a
major bump merely to signal a breaking change while the packages remain in
`0.x`—use the Changesets `minor` bump for that change. A normal changeset
should look like:

```md
---
"@gopdfjs/engine": patch
"@gopdfjs/adapter-browser": patch
"@gopdfjs/adapter-node": patch
---

Fix compression option handling for PDFs with no metadata.
```

Write the summary as a concise, user-facing sentence describing the change
and its effect. Avoid internal implementation details, issue-only notes, and
duplicating the package/version heading that Changesets generates. Generated
changelogs are release history; do not edit them by hand. The `changeset
version` / qingniao flow updates versions and changelogs together.
