---
id: continue
repo: continuedev/continue
license: Apache-2.0
policy: adapt
last_reviewed: "v2.1.0-vscode"
status: reviewed
---

# Continue

[continuedev/continue](https://github.com/continuedev/continue) · Apache-2.0 · policy `adapt`

Reviewed at `v2.0.0-vscode` from upstream docs (and source where marked **Verified**, policy permitting).
Claims without "Verified" are what the docs say.

> README: no longer maintained, read-only; 2.0.0 was the final release.

`v2.1.0-vscode` (tagged 2026-06-18, 25 s after `v2.0.0-vscode`) is a version bump only: commit
[b238c1f](https://github.com/continuedev/continue/commit/b238c1f11f26805f4387e10bab878b009f98e7a4) changes `extensions/vscode/package.json` and its
lock file and nothing else. The default branch has only docs-site commits since (last 2026-07-20).

Sources: [https://github.com/continuedev/continue/blob/v2.0.0-vscode](https://github.com/continuedev/continue/blob/v2.0.0-vscode) (README, docs, and source where marked Verified).

## Strengths worth grafting

- Permission rules with argument globs, e.g. Write(**/*.ts), Bash(npm install*) (docs: cli/tool-permissions.mdx)
- In headless mode, `ask` tools are removed from the agent instead of failing or being auto-allowed
- `exclude` hides a tool from the model entirely, distinct from deny

## Limitations to avoid

- Edits applied via a second `apply` model: extra cost and non-determinism
- Project archived

## Change log of our reviews

| Date | Upstream range | Reviewer | Summary |
|---|---|---|---|
| 2026-11-25 | first review at v2.0.0-vscode | research agent for the Oxgraft build session | archived upstream; arg-glob permissions, headless removes ask tools |
| 2026-12-10 | v2.0.0-vscode → v2.1.0-vscode (`git diff --stat`) | watch round agent (iterations 880–884) | version bump only (2 files, package version); nothing to learn; archived upstream |
