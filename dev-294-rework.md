Rework Handoff — DEV-294

Goal: fix the two findings from Ron's FAIL validation on existing PR #26, keeping the work on the same PR.

Scope: (1) make RFC 0059's ROADMAP/TASK_TRACKING roll-up entries consistent with its Implemented/Done state, including the NOT STARTED count; (2) satisfy `scripts/require-changeset.mjs` for the `crates/README.md` change by adding the smallest accurate changeset entry, without editing the checker, workflows, publishing configuration, or package version fields.

Out of scope: RFC 0008, code changes to gopdf-pdf, unrelated sync-check errors.

Acceptance checks: exact same PR #26; run the changeset checker against base `8cd02e273b7484b3d82369e96eed380031c4acd7` and updated head (must pass); verify no stale 0059 NOT START entries/count remain; run `git diff --check`; update PR and return changed files, exact commands/outcomes, branch/head SHA, limitations, and next owner (Ron for re-validation).

Context: Ron's full FAIL return is on DEV-294 in thread `01a2d345-14fd-7970-aeb7-a5230c121863`. PR: https://github.com/gopdfjs/gopdfjs/pull/26, current head `501065f11b7299cb227619b05c07e58accfedd41`.

Decision: add the minimal changeset because the repository gate requires one for a `crates/README.md` diff; this does not authorize changing package versions or publishing configuration. Preserve a separate PR titled `DEV-294: ...`.

Blockers: none known. If the minimal changeset cannot be represented without changing package versions/configuration, report the exact constraint instead of expanding scope.

Next owner: Dumbledore to assign Ron for validation after rework.
