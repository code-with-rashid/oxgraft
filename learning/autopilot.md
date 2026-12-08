# Autopilot

The work queue for unattended agent sessions (scheduled wake-ups, loops).
A session that wakes up with "autopilot" in its prompt reads this file, takes
the first unchecked item it can finish, does it end to end, ticks it here,
logs one line under **Log**, and pushes. Humans may reorder or add items.

## Rules (on top of AGENTS.md)

- Branch: push to the session's development branch; one open PR collects the
  work. Never merge, never push to `main`, never force-push.
- Never mark a graft `adopted` and never edit `profiles/default.toml`: those
  need a maintainer and evidence. New behaviour ships as a strategy/profile,
  status `trial`.
- License policy in `learning/watch.toml` is binding. Upstream access from a
  sandboxed session: `git clone --filter=blob:none` and raw files work; the
  GitHub API for other repos does not. Use `node scripts/watch-harnesses.mjs --git` (add `--discover` with `NODE_USE_ENV_PROXY=1`).
- `pnpm check` (at least `pnpm check:rust && pnpm check:repo`) must pass before
  every push. If CI fails on the PR, fixing it is the first item.
- Small commits, Conventional Commits, one iteration per feature in
  `learning/iterations.md`. Update `STATUS.md` at the end of each session.
- If an item turns out to need a human (API key, design decision, ADR
  approval), write the question under **Needs a maintainer** and move on.

## Queue

### Watch and learn
- [x] Watcher: tag patterns, archived harnesses never stale, `--git` mode
- [ ] Catch-up review of the 13 harnesses behind in issue #3 (watch-harnesses skill)
- [ ] Graft proposals from that review (propose-graft skill)
- [x] Discovery: `--discover` in the watcher (new/fast-growing open source
      coding harnesses not in watch.toml), shown in the weekly issue
- [ ] Discovery pass: research new harnesses; add worthwhile ones to watch.toml
      with a first review

### Improve the harness
- [ ] Implement the highest-value proposed grafts as trial strategies (implement-graft skill)
- [ ] Known problem: the `context` seam is selected but never consulted by the loop
- [ ] Backlog: parallel read-only tool calls
- [ ] Backlog: sandbox network egress via an allowlisting proxy (needs graft + maybe ADR)
- [ ] Independent review of iterations 156+ (fresh reviewer, no anchoring); fix findings

### Evidence (M4)
- [ ] Offline evaluation runner: task suite + `oxgraft run --json` driver that
      records pass/fail, turns, tokens per profile; runs with any provider,
      smoke-tested with `mock:`
- [ ] Results page on the docs site generated from graft records

## Needs a maintainer

- Real-model smoke tests (needs API keys).
- Promoting any graft to `adopted` / changing `profiles/default.toml`.

## Log

- 2026-12-08: watcher fixed (qwen-code matched an SDK tag; archived harnesses
  counted as stale; no way to run without the GitHub API).
