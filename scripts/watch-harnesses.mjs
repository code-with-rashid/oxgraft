#!/usr/bin/env node
// Reports which watched harnesses have upstream releases newer than
// last_reviewed in learning/watch.toml. Markdown to stdout (or --json).
//
// Two sources:
//   default  GitHub REST API (releases, archived flag, license). Set
//            GITHUB_TOKEN (or GH_TOKEN) to avoid rate limits.
//   --git    `git ls-remote --tags` only. Works where the API is blocked
//            (sandboxed agent sessions); no stars, license or archived data.
//
// A harness may set `tag_pattern` (a regex) in watch.toml when its repo tags
// several products (SDKs, editor extensions, nightlies). The newest tag that
// matches it, by version order, counts as "latest". Without a pattern the API
// mode uses the repo's latest release and git mode uses DEFAULT_TAG.
// Harnesses with `status = "archived"` are listed but never counted as stale; so
// are `status = "manual"` ones (no usable release tags, e.g. reviewed at a
// branch commit): re-review those on demand.
//
// --discover appends a list of candidate harnesses not yet watched: GitHub
// repository searches from [discover] in watch.toml, minus watched repos and
// `discover.ignore` (repos already triaged and declined). Needs the API.
import { execFileSync } from "node:child_process";
import { readFileSync } from "node:fs";
import { pathToFileURL } from "node:url";
import { parse } from "smol-toml";

const json = process.argv.includes("--json");
const discoverMode = process.argv.includes("--discover");
const gitMode = process.argv.includes("--git");
const DEFAULT_TAG = /^v?\d+\.\d+\.\d+$/;
const token = process.env.GITHUB_TOKEN || process.env.GH_TOKEN;
const headers = { Accept: "application/vnd.github+json", "User-Agent": "oxgraft-harness-watch" };
if (token) headers.Authorization = `Bearer ${token}`;

async function gh(path) {
  const res = await fetch(`https://api.github.com/${path}`, { headers });
  if (res.status === 404) return null;
  if (!res.ok) throw new Error(`${path}: HTTP ${res.status}`);
  return res.json();
}

// Orders tags like "rust-v0.174.0", "dsh-v0.2.3-alpha.4", "v2.1.0-vscode":
// numeric core first, then a release beats its own pre-releases.
export function compareTags(a, b) {
  const split = (t) => {
    const m = t.match(/(\d+(?:\.\d+)*)(.*)$/);
    if (!m) return { core: [], suffix: t };
    return { core: m[1].split(".").map(Number), suffix: m[2] };
  };
  const x = split(a);
  const y = split(b);
  for (let i = 0; i < Math.max(x.core.length, y.core.length); i++) {
    const d = (x.core[i] ?? 0) - (y.core[i] ?? 0);
    if (d) return d;
  }
  const pre = (s) => /^-(alpha|beta|rc|preview|pre|nightly)/i.test(s);
  if (pre(x.suffix) !== pre(y.suffix)) return pre(x.suffix) ? -1 : 1;
  const nums = (s) => (s.match(/\d+/g) ?? []).map(Number);
  const xs = nums(x.suffix);
  const ys = nums(y.suffix);
  for (let i = 0; i < Math.max(xs.length, ys.length); i++) {
    const d = (xs[i] ?? 0) - (ys[i] ?? 0);
    if (d) return d;
  }
  return 0;
}

export function newest(tags, pattern) {
  return tags.filter((t) => pattern.test(t)).sort(compareTags).at(-1);
}

// Repos from the [discover] searches that are not watched or ignored, most
// stars first. Skips archived repos and ones not pushed in `active_days`.
export function candidates(items, watched, ignore, { activeDays = 60, limit = 15, now = Date.now() } = {}) {
  const skip = new Set([...watched, ...ignore].map((r) => r.toLowerCase()));
  const seen = new Map();
  for (const r of items) {
    const name = r.full_name.toLowerCase();
    if (skip.has(name) || seen.has(name) || r.archived || r.fork) continue;
    if (now - Date.parse(r.pushed_at) > activeDays * 86_400_000) continue;
    seen.set(name, r);
  }
  return [...seen.values()].sort((a, b) => b.stargazers_count - a.stargazers_count).slice(0, limit);
}

async function discover(watch) {
  const cfg = watch.discover ?? {};
  const items = [];
  for (const q of cfg.queries ?? []) {
    const res = await gh(`search/repositories?q=${encodeURIComponent(q)}&sort=stars&per_page=50`);
    items.push(...(res?.items ?? []));
  }
  return candidates(items, watch.harness.map((h) => h.repo), cfg.ignore ?? [], { activeDays: cfg.active_days ?? 60 });
}

function patternOf(h) {
  return h.tag_pattern ? new RegExp(h.tag_pattern) : null;
}

async function inspectApi(h) {
  const repo = await gh(`repos/${h.repo}`);
  if (!repo) return { ...h, error: "repository not found (moved or renamed?)" };
  const pattern = patternOf(h);
  let latest;
  let url;
  if (pattern) {
    const releases = (await gh(`repos/${h.repo}/releases?per_page=100`)) ?? [];
    latest = newest(releases.filter((r) => !r.draft).map((r) => r.tag_name), pattern);
    if (!latest) {
      const tags = (await gh(`repos/${h.repo}/tags?per_page=100`)) ?? [];
      latest = newest(tags.map((t) => t.name), pattern);
    }
    url = latest && `https://github.com/${h.repo}/releases/tag/${latest}`;
  } else {
    const release = await gh(`repos/${h.repo}/releases/latest`);
    latest = release?.tag_name;
    url = release?.html_url;
  }
  if (!latest) {
    const tags = await gh(`repos/${h.repo}/tags?per_page=1`);
    latest = tags?.[0]?.name ?? `${repo.default_branch}@${repo.pushed_at?.slice(0, 10)}`;
    url = `https://github.com/${h.repo}/tags`;
  }
  const license = repo.license?.spdx_id ?? "none";
  return {
    ...summary(h, latest, url),
    archived: repo.archived,
    stars: repo.stargazers_count,
    license_changed: h.policy !== "reference" && license !== (h.spdx ?? h.license) ? `${h.spdx ?? h.license} → ${license}` : null,
    moved: repo.full_name.toLowerCase() !== h.repo.toLowerCase() ? repo.full_name : null,
  };
}

function inspectGit(h) {
  const out = execFileSync("git", ["ls-remote", "--tags", "--refs", `https://github.com/${h.repo}`], {
    encoding: "utf8",
    timeout: 120_000,
    stdio: ["ignore", "pipe", "pipe"],
  });
  const tags = out.split("\n").filter(Boolean).map((l) => l.split("\t")[1].replace("refs/tags/", ""));
  const latest = newest(tags, patternOf(h) ?? DEFAULT_TAG);
  if (!latest) return { id: h.id, repo: h.repo, error: "no tag matches tag_pattern" };
  return { ...summary(h, latest, `https://github.com/${h.repo}/releases/tag/${latest}`), archived: h.status === "archived" };
}

export const neverStale = (h) => h.status === "archived" || h.status === "manual";

function summary(h, latest, url) {
  const archived = neverStale(h);
  return {
    id: h.id,
    repo: h.repo,
    last_reviewed: h.last_reviewed ?? "",
    latest,
    url,
    stale: !archived && (h.last_reviewed ?? "") !== latest,
  };
}

if (import.meta.url === pathToFileURL(process.argv[1]).href) await main();

async function main() {
  const watch = parse(readFileSync("learning/watch.toml", "utf8"));
  const results = [];
  for (const h of watch.harness) {
    try {
      if (h.status === "manual") {
        results.push({ id: h.id, repo: h.repo, last_reviewed: h.last_reviewed ?? "", latest: "manual review", url: `https://github.com/${h.repo}/commits`, stale: false });
        continue;
      }
      results.push(gitMode ? inspectGit(h) : await inspectApi(h));
    } catch (err) {
      results.push({ id: h.id, repo: h.repo, error: err.message.split("\n")[0] });
    }
  }

  if (json) {
    console.log(JSON.stringify(results, null, 2));
  } else {
    const stale = results.filter((r) => r.stale);
    console.log(`# Harness watch (${new Date().toISOString().slice(0, 10)})\n`);
    console.log(`${stale.length} of ${results.length} harnesses have changes since last review.\n`);
    console.log("| Harness | Last reviewed | Latest | Stars | Flags |\n|---|---|---|---|---|");
    for (const r of results) {
      const flags = [
        r.error && `⚠️ ${r.error}`,
        r.archived && "archived",
        r.moved && `moved to ${r.moved}`,
        r.license_changed && `license changed: ${r.license_changed}`,
      ].filter(Boolean);
      const latest = r.url ? `[${r.latest}](${r.url})` : (r.latest ?? "?");
      const mark = r.stale ? "🔄 " : "";
      console.log(`| ${mark}${r.id} | ${r.last_reviewed || "never"} | ${latest} | ${r.stars ?? "?"} | ${flags.join("; ")} |`);
    }
    console.log("\nTriage with the `watch-harnesses` skill (.agents/skills/watch-harnesses/SKILL.md).");
  }

  if (discoverMode) {
    let found;
    try {
      found = await discover(watch);
    } catch (err) {
      found = [];
      console.log(`\n⚠️ discovery failed: ${err.message}`);
    }
    if (json) {
      console.log(JSON.stringify(found.map((r) => ({ repo: r.full_name, stars: r.stargazers_count, license: r.license?.spdx_id ?? "none" })), null, 2));
    } else {
      console.log("\n## Candidates not watched yet\n");
      console.log("Triage each: add it to watch.toml with a first review, or add it to `discover.ignore` with a reason.\n");
      console.log("| Repo | Stars | License | Pushed | Description |\n|---|---|---|---|---|");
      for (const r of found) {
        const desc = (r.description ?? "").replace(/\|/g, "/").slice(0, 100);
        console.log(`| [${r.full_name}](${r.html_url}) | ${r.stargazers_count} | ${r.license?.spdx_id ?? "none"} | ${r.pushed_at.slice(0, 10)} | ${desc} |`);
      }
    }
  }

  if (results.some((r) => r.license_changed || r.moved || r.error)) process.exitCode = 2;
}
