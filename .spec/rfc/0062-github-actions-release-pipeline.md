# RFC 0062: GitHub Actions CI and tag-triggered npm release

**Status:** Approved

**Author**: GoPDF maintainers
**Date**: 2026-10-11 (amended 2026-12-31)

## Summary

PR 进 `main` 跑测试门；推 `v*` tag 才把三个公开包发到 npm。只有 `main` 一条长期分支。

## Problem

原设计（`develop` 集成、每周 promote、`main` 发布、回灌 PR）面向多人协作。本仓只有一位开发者：`develop` 从未建立，`RELEASE_GITHUB_TOKEN` 未配置，`release.yml` 在每次 `main` push 上失败。

## Goals

- PR 到 `main` 必须通过现有 `ci.yml`。
- 推 `v*` tag 发布 `@gopdfjs/engine`、`@gopdfjs/adapter-browser`、`@gopdfjs/adapter-node`。
- 认证用 npm trusted publishing（OIDC）。仓库不存任何发布 secret。

## Non-goals

- 不发布 `gopdf-cli`。
- CI 不改版本号、不推 commit、不建 tag。
- 不改 changesets 的 `fixed` / `ignore` 名单。

## Design

### 发布步骤（维护者本机）

`pnpm changeset version` → commit → `git tag vX.Y.Z` → `git push origin main vX.Y.Z`。

### release.yml

1. 触发：`push` tag `v*`。权限只有 `contents: read` 与 `id-token: write`。
2. tag 必须等于 `v` + engine 版本，且没有未消费的 changeset，否则失败。
3. `pnpm build`、`pnpm validate`、`pnpm check:vite-sanity`。
4. npm CLI 升到 11，`pnpm -r publish --access public --no-git-checks`。pnpm 跳过 private 包和 npm 上已有的版本；`check:public-exports` 保证只有三个包是公开的。

三个包的 `package.json` 带 `repository`，provenance 需要它。每个包在 npm 上配置 trusted publisher：`gopdfjs/gopdfjs`，workflow `release.yml`，动作 `npm publish`。

### 删除

`promote-develop.yml`、`scripts/write-qingniao-ci-config.mjs` 及其测试。`ci.yml` 去掉 `develop` 触发。

## Acceptance

1. `.github/workflows/` 里没有对 `develop` 或 `RELEASE_GITHUB_TOKEN` 的引用。
2. 推到 `main` 不触发发布。
3. tag 与版本不一致时 `release.yml` 失败且不发布。
4. 正确的 tag 发布后，npm 上三个包版本一致。
