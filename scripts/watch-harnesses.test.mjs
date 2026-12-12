// Tests for the tag ordering used by watch-harnesses.mjs. Run: node --test scripts/watch-harnesses.test.mjs
import assert from "node:assert/strict";
import { test } from "node:test";
import { candidates, compareTags, newest } from "./watch-harnesses.mjs";

test("numeric order, not string order", () => {
  assert.equal(newest(["v0.9.0", "v0.10.0", "v0.2.0"], /^v/), "v0.10.0");
});

test("a release beats its own pre-releases", () => {
  assert.ok(compareTags("v1.0.0", "v1.0.0-preview.2") > 0);
  assert.equal(newest(["dsh-v0.2.3-alpha.4", "dsh-v0.2.3-alpha.10", "dsh-v0.2.2"], /^dsh-/), "dsh-v0.2.3-alpha.10");
});

test("tag_pattern filters other products in the same repo", () => {
  const tags = ["sdk-typescript-v0.1.47", "v0.29.6", "v0.29.6-nightly.20261207.38f7c8bf", "vscode-v1.0.1"];
  assert.equal(newest(tags, /^v\d+\.\d+\.\d+$/), "v0.29.6");
  assert.equal(newest(["rusty-v8-v152.2.0", "rust-v0.174.0", "rust-v0.99.0"], /^rust-v\d+\.\d+\.\d+$/), "rust-v0.174.0");
});

test("discovery skips watched, ignored, archived, forks and stale repos", () => {
  const now = Date.parse("2026-12-08");
  const repo = (full_name, stars, extra = {}) => ({ full_name, stargazers_count: stars, pushed_at: "2026-12-01", archived: false, fork: false, ...extra });
  const items = [
    repo("openai/codex", 9),
    repo("Some/List", 8),
    repo("a/new", 5),
    repo("a/new", 5),
    repo("b/bigger", 7),
    repo("c/archived", 6, { archived: true }),
    repo("d/fork", 6, { fork: true }),
    repo("e/stale", 6, { pushed_at: "2026-01-01" }),
  ];
  const out = candidates(items, ["OpenAI/Codex"], ["some/list"], { now });
  assert.deepEqual(out.map((r) => r.full_name), ["b/bigger", "a/new"]);
});

test("archived and manual harnesses are never stale", async () => {
  const { neverStale } = await import("./watch-harnesses.mjs");
  assert.equal(neverStale({ status: "archived" }), true);
  assert.equal(neverStale({ status: "manual" }), true);
  assert.equal(neverStale({}), false);
});
