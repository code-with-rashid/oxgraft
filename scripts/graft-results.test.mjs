// Tests for the graft results page built by graft-results.mjs. Run: node --test scripts/graft-results.test.mjs
import assert from "node:assert/strict";
import { readdirSync } from "node:fs";
import { test } from "node:test";
import { evaluationRows, evidenceSection, loadRecords, parseRecord, renderResults, STATUS_ORDER } from "./graft-results.mjs";

const record = (fm, evaluation = "") =>
  `---\n${Object.entries(fm).map(([k, v]) => `${k}: ${v}`).join("\n")}\n---\n\n## Observation\n\nx\n\n## Evaluation\n\n${evaluation}\n## Decision\n\nnone\n`;

const EMPTY_TABLE = `| Profile | Tasks | Pass rate | Tokens | Wall time | Notes |
|---|---|---|---|---|---|
| baseline | | | | | |
| default (before) | | | | | |
| with this graft | | | | | |
`;

const FILLED_TABLE = `| Profile | Tasks | Pass rate | Tokens | Wall time | Notes |
|---|---|---|---|---|---|
| baseline | 12 | 7/12 | 81k | 4m10s | |
| default (before) | 12 | 9/12 | 90k | 4m40s | |
| with this graft | 12 | 11/12 | 95k | 4m55s | fewer retries |

| Task | baseline | with this graft |
|---|---|---|
| t1 | fail | pass |
`;

test("an empty Evaluation table has no evidence rows", () => {
  assert.deepEqual(evaluationRows(evidenceSection(record({ id: "GRAFT-0001" }, EMPTY_TABLE))), []);
  assert.deepEqual(evaluationRows(evidenceSection(record({ id: "GRAFT-0001" }, "Pending.\n"))), []);
});

test("filled rows of the first Profile table are read, per-task tables ignored", () => {
  const rows = evaluationRows(evidenceSection(record({ id: "GRAFT-0002" }, FILLED_TABLE)));
  assert.equal(rows.length, 3);
  assert.deepEqual(rows[2], { profile: "with this graft", tasks: "12", pass_rate: "11/12", tokens: "95k", wall_time: "4m55s", notes: "fewer retries" });
});

test("an Evidence heading is read like Evaluation", () => {
  const text = `---\nid: GRAFT-0003\n---\n\n## Evidence\n\n${FILLED_TABLE}`;
  assert.equal(evaluationRows(evidenceSection(text)).length, 3);
});

test("frontmatter quotes and comments are stripped", () => {
  const r = parseRecord(record({ id: "GRAFT-0004", status: "trial        # comment", strategy: '"apply_patch"', donor: "codex" }), "GRAFT-0004-x.md");
  assert.equal(r.status, "trial");
  assert.equal(r.strategy, "apply_patch");
  assert.equal(r.slug, "graft-0004-x");
});

// M7 review fix (iteration 239): a `#` inside quotes, or inside a word, is not a comment.
test("a # inside a quoted or unquoted value is kept", () => {
  const r = parseRecord(
    record({ id: "GRAFT-0005", title: '"C# support"   # a comment', donor: "'it''s #1'", strategy: "c#_tools # note" }),
    "GRAFT-0005-x.md",
  );
  assert.equal(r.title, "C# support");
  assert.equal(r.donor, "it's #1");
  assert.equal(r.strategy, "c#_tools");
  const esc = parseRecord(record({ id: "GRAFT-0006", title: String.raw`"say \"hi\" # not a comment"` }), "GRAFT-0006-x.md");
  assert.equal(esc.title, 'say "hi" # not a comment');
});

test("the page groups by status in order and counts by status and donor", () => {
  const records = [
    parseRecord(record({ id: "GRAFT-0001", title: "A", status: "trial", donor: "aider", opened: "2026-11-24" }), "GRAFT-0001-a.md"),
    parseRecord(
      record({ id: "GRAFT-0002", title: "B | pipe", status: "adopted", donor: "codex", strategy: "s", opened: "2026-11-25" }, FILLED_TABLE),
      "GRAFT-0002-b.md",
    ),
    parseRecord(record({ id: "GRAFT-0003", title: "C", status: "trial", donor: "aider", opened: "2026-11-26" }), "GRAFT-0003-c.md"),
  ];
  const page = renderResults(records);
  assert.ok(page.indexOf("## Adopted") < page.indexOf("## Trial"));
  assert.ok(!page.includes("## Rejected"));
  assert.match(page, /\| \[trial\]\(#trial\) \| 2 \|/);
  assert.match(page, /\| rejected \| 0 \|/);
  assert.match(page, /\| \[aider\]\(\/learning\/harnesses\/aider\/\) \| 2 \|/);
  assert.match(page, /\[GRAFT-0002\]\(\/learning\/grafts\/graft-0002-b\/\) B \\\| pipe \| codex \| `s` \| 2026-11-25 \| baseline: 12 tasks, pass 7\/12, 81k tokens, 4m10s<br>/);
  assert.match(page, /with this graft: 12 tasks, pass 11\/12, 95k tokens, 4m55s \|/);
  assert.match(page, /GRAFT-0001.*\| aider \| — \| 2026-11-24 \| pending \|/);
  assert.match(page, /\*\*3 grafts\*\*, 1 with evaluation numbers/);
});

test("every record in the repo renders with a known status", () => {
  const records = loadRecords("learning/grafts");
  assert.equal(records.length, readdirSync("learning/grafts").filter((f) => /^GRAFT-\d{4}-.+\.md$/.test(f)).length);
  for (const r of records) assert.ok(STATUS_ORDER.includes(r.status), `${r.file}: ${r.status}`);
  const page = renderResults(records);
  for (const r of records) assert.ok(page.includes(`[${r.id}](/learning/grafts/${r.slug}/)`), r.id);
});
