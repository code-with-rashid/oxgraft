#!/usr/bin/env node
// Builds the "Graft results" page from learning/grafts/GRAFT-*.md: every graft
// record grouped by status (adopted first), with donor, strategy, opened date
// and the filled rows of its Evaluation table, plus counts by status and donor.
//
// The docs site build calls renderResults() from web/site/scripts/sync-content.mjs,
// so the page is never checked in and cannot go stale. Run it by hand to
// preview the Markdown: node scripts/graft-results.mjs [grafts-dir]
import { readdirSync, readFileSync } from "node:fs";
import { join } from "node:path";
import { pathToFileURL } from "node:url";

// Display order: decided first, then by how far the graft got.
export const STATUS_ORDER = ["adopted", "available", "evaluated", "trial", "proposed", "rejected"];

const STATUS_NOTE = {
  adopted: "In the default profile, backed by evaluation evidence.",
  available: "Implemented and kept as an opt-in strategy.",
  evaluated: "Measured against the baseline and default profiles; awaiting a decision.",
  trial: "Implemented behind a strategy or profile; comparative evaluation pending.",
  proposed: "Recorded, not yet implemented.",
  rejected: "Declined; kept so the idea is not re-proposed.",
};

export function frontmatter(text) {
  const m = text.replace(/\r\n/g, "\n").match(/^---\n([\s\S]*?)\n---/);
  if (!m) return {};
  const out = {};
  for (const line of m[1].split("\n")) {
    const kv = line.match(/^([a-z_]+):\s*(.*)$/);
    if (kv) out[kv[1]] = scalar(kv[2]);
  }
  return out;
}

// A YAML scalar on one line: a quoted string keeps any `#` inside the quotes;
// otherwise a comment starts at a `#` that begins the value or follows a space.
function scalar(raw) {
  const double = raw.match(/^"((?:[^"\\]|\\.)*)"\s*(?:#.*)?$/);
  if (double) return double[1].replace(/\\(.)/g, "$1");
  const single = raw.match(/^'((?:[^']|'')*)'\s*(?:#.*)?$/);
  if (single) return single[1].replace(/''/g, "'");
  return raw.replace(/(^|\s)#.*$/, "").trim();
}

// The body of the "## Evaluation" (or "## Evidence") section, up to the next "## ".
export function evidenceSection(text) {
  const body = text.replace(/\r\n/g, "\n");
  const m = body.match(/^## (?:Evaluation|Evidence)[^\n]*\n([\s\S]*?)(?=^## |(?![\s\S]))/m);
  return m ? m[1] : "";
}

// Rows of the first `| Profile | ... |` table in the section that have at least
// one value besides the profile label. Returns [{ profile, tasks, pass_rate, tokens, wall_time, notes }].
export function evaluationRows(section) {
  const lines = section.split("\n");
  const start = lines.findIndex((l) => /^\|\s*Profile\s*\|/i.test(l));
  if (start < 0) return [];
  const keys = cells(lines[start]).map((h) => h.toLowerCase().replace(/\s+/g, "_"));
  const rows = [];
  for (const line of lines.slice(start + 1)) {
    if (!line.startsWith("|")) break;
    if (/^\|[\s:|-]+\|?\s*$/.test(line)) continue; // separator
    const values = cells(line);
    if (values.slice(1).every((v) => v === "")) continue;
    rows.push(Object.fromEntries(keys.map((k, i) => [k, values[i] ?? ""])));
  }
  return rows;
}

function cells(line) {
  return line
    .trim()
    .replace(/^\|/, "")
    .replace(/\|$/, "")
    .split(/(?<!\\)\|/)
    .map((c) => c.trim());
}

// Parses one record. `file` is the file name, used for the page link.
export function parseRecord(text, file) {
  const fm = frontmatter(text);
  return {
    file,
    slug: file.toLowerCase().replace(/\.md$/, ""),
    id: fm.id ?? "",
    title: fm.title ?? "",
    kind: fm.kind ?? "",
    status: fm.status ?? "",
    donor: fm.donor ?? "",
    strategy: fm.strategy ?? "",
    opened: fm.opened ?? "",
    decided: fm.decided ?? "",
    evaluation: evaluationRows(evidenceSection(text)),
  };
}

export function loadRecords(dir) {
  return readdirSync(dir)
    .filter((f) => /^GRAFT-\d{4}-.+\.md$/.test(f))
    .sort()
    .map((f) => parseRecord(readFileSync(join(dir, f), "utf8"), f));
}

export function countBy(records, key) {
  const counts = new Map();
  for (const r of records) counts.set(r[key], (counts.get(r[key]) ?? 0) + 1);
  return counts;
}

const esc = (s) => String(s).replace(/\|/g, "\\|");
const code = (s) => (s ? "`" + s + "`" : "—");

function evidenceCell(rows) {
  if (!rows.length) return "pending";
  return rows
    .map((r) => {
      const parts = [
        r.tasks && `${r.tasks} tasks`,
        r.pass_rate && `pass ${r.pass_rate}`,
        r.tokens && `${r.tokens} tokens`,
        r.wall_time && r.wall_time,
      ].filter(Boolean);
      return `${esc(r.profile)}: ${esc(parts.join(", ") || r.notes)}`;
    })
    .join("<br>");
}

// The page as Starlight Markdown. `graftUrl(slug)` gives each record's page URL.
export function renderResults(records, { graftUrl = (slug) => `/learning/grafts/${slug}/` } = {}) {
  const byStatus = countBy(records, "status");
  const statuses = [...STATUS_ORDER, ...[...byStatus.keys()].filter((s) => !STATUS_ORDER.includes(s)).sort()];
  const withEvidence = records.filter((r) => r.evaluation.length).length;
  const out = [];
  out.push("---");
  out.push('title: "Graft results"');
  out.push(`description: ${JSON.stringify(`Every graft record by status: ${records.length} grafts, ${withEvidence} with evaluation numbers.`)}`);
  out.push("---");
  out.push("");
  out.push(
    "Generated at site build from the graft records in `learning/grafts/` by `scripts/graft-results.mjs`; " +
      "edit the records, not this page. Evaluation numbers are the filled rows of each record's Evaluation table " +
      "(see [evaluation](/reference/evaluation/)).",
  );
  out.push("");
  out.push(`**${records.length} grafts**, ${withEvidence} with evaluation numbers.`);
  out.push("");
  out.push("## By status");
  out.push("");
  out.push("| Status | Grafts | Meaning |");
  out.push("|---|---:|---|");
  for (const s of statuses) out.push(`| ${byStatus.get(s) ? `[${s}](#${s})` : s} | ${byStatus.get(s) ?? 0} | ${STATUS_NOTE[s] ?? ""} |`);
  out.push("");
  out.push("## By donor");
  out.push("");
  out.push(`| Donor | Grafts | ${statuses.map((s) => s[0].toUpperCase() + s.slice(1)).join(" | ")} |`);
  out.push(`|---|---:|${statuses.map(() => "---:|").join("")}`);
  const donors = [...countBy(records, "donor")].sort((a, b) => b[1] - a[1] || a[0].localeCompare(b[0]));
  for (const [donor, n] of donors) {
    const per = statuses.map((s) => records.filter((r) => r.donor === donor && r.status === s).length || "");
    out.push(`| [${donor}](/learning/harnesses/${donor}/) | ${n} | ${per.join(" | ")} |`);
  }
  for (const s of statuses) {
    const group = records.filter((r) => r.status === s);
    if (!group.length) continue;
    out.push("");
    out.push(`## ${s[0].toUpperCase() + s.slice(1)}`);
    out.push("");
    out.push(`${group.length} grafts. ${STATUS_NOTE[s] ?? ""}`.trim());
    out.push("");
    out.push("| Graft | Donor | Strategy | Opened | Evaluation |");
    out.push("|---|---|---|---|---|");
    for (const r of group) {
      const opened = r.decided ? `${r.opened} (decided ${r.decided})` : r.opened;
      out.push(
        `| [${r.id}](${graftUrl(r.slug)}) ${esc(r.title)} | ${r.donor} | ${code(r.strategy)} | ${opened || "—"} | ${evidenceCell(r.evaluation)} |`,
      );
    }
  }
  return out.join("\n") + "\n";
}

if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) {
  process.stdout.write(renderResults(loadRecords(process.argv[2] ?? "learning/grafts")));
}
