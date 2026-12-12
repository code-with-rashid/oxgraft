// Copies the repo's Markdown (docs/, learning/, top-level guides) into the
// Starlight content folder, adding the `title` frontmatter Starlight needs.
// The repo files stay the source of truth; the generated folders under
// src/content/docs/ are git-ignored.
//
// Two rewrites keep pages that read well on GitHub working on the site too:
// - ```mermaid blocks become <pre class="mermaid"> (rendered in the browser);
// - relative links to other synced pages point at their site URL, and links to
//   any other repo file point at GitHub.
import { existsSync, mkdirSync, readdirSync, readFileSync, rmSync, writeFileSync, cpSync } from "node:fs";
import { basename, dirname, join, posix, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import { loadRecords, renderResults } from "../../../scripts/graft-results.mjs";

const here = dirname(fileURLToPath(import.meta.url));
const root = resolve(here, "../../..");
const out = resolve(here, "../src/content/docs");
const pub = resolve(here, "../public");
const repoUrl = "https://github.com/code-with-rashid/oxgraft/blob/main/";

// order: within a section, files are listed in this order in the sidebar.
const sections = [
  { dest: "start", dir: "docs", files: ["README.md", "getting-started.md", "try-without-a-key.md", "first-real-run.md"] },
  {
    dest: "concepts",
    dir: "docs/concepts",
    files: ["how-it-works.md", "safety.md", "sessions-and-undo.md", "configuration.md", "subagents.md", "seams-and-strategies.md"],
  },
  { dest: "reference", dir: "docs", files: ["usage.md", "headless.md", "evaluation.md"] },
  { dest: "guides", files: ["AGENTS.md", "ROADMAP.md", "STATUS.md", "CONTRIBUTING.md"] },
  { dest: "learning", dir: "learning", files: ["README.md", "capability-matrix.md"] },
  { dest: "learning/harnesses", dir: "learning/harnesses" },
  { dest: "learning/grafts", dir: "learning/grafts" },
  { dest: "adr", dir: "docs/adr" },
];

for (const s of sections) rmSync(join(out, s.dest), { recursive: true, force: true });

// First pass: every repo path that becomes a page, and its URL.
const pages = [];
for (const s of sections) {
  const base = s.dir ? join(root, s.dir) : root;
  if (!existsSync(base)) continue;
  const names =
    s.files ?? readdirSync(base).filter((f) => f.endsWith(".md") && !f.startsWith("_") && f !== "TEMPLATE.md").sort();
  names.forEach((name, i) => {
    const src = join(base, name);
    if (!existsSync(src)) return;
    const repoPath = posix.join(s.dir ?? "", name);
    const slug = name === "README.md" ? "index" : name.toLowerCase().replace(/\.md$/, "");
    const url = "/" + (slug === "index" ? s.dest + "/" : `${s.dest}/${slug}/`);
    pages.push({ src, repoPath, dest: s.dest, slug, url, order: s.files ? i + 1 : undefined });
  });
}
const urlOf = new Map(pages.map((p) => [p.repoPath, p.url]));

for (const p of pages) {
  const text = readFileSync(p.src, "utf8").replace(/\r\n/g, "\n");
  mkdirSync(join(out, p.dest), { recursive: true });
  writeFileSync(join(out, p.dest, p.slug + ".md"), toPage(text, p));
}

// The graft results page is generated from the records on every build, so it
// is never checked in and cannot drift from them.
mkdirSync(join(out, "learning"), { recursive: true });
writeFileSync(join(out, "learning", "results.md"), renderResults(loadRecords(join(root, "learning/grafts"))));

// Images referenced by docs (docs/images/*) are served from /images/.
if (existsSync(join(root, "docs/images"))) {
  rmSync(join(pub, "images"), { recursive: true, force: true });
  mkdirSync(pub, { recursive: true });
  cpSync(join(root, "docs/images"), join(pub, "images"), { recursive: true });
}
console.log(`sync-content: ${pages.length + 1} pages`);

function toPage(text, page) {
  let fm = "";
  let body = text;
  const m = text.match(/^---\n([\s\S]*?)\n---\n/);
  if (m) {
    fm = m[1];
    body = text.slice(m[0].length);
  }
  const heading = body.match(/^# (.+)$/m);
  const fmTitle = fm.match(/^title:\s*(.+)$/m);
  const title = (fmTitle?.[1] ?? heading?.[1] ?? basename(page.src, ".md")).replace(/^"|"$/g, "");
  if (heading) body = body.replace(heading[0], "");
  body = mermaid(links(body, page.repoPath));
  // Keep the original frontmatter visible as a table-friendly block for grafts and profiles.
  const meta = m ? "\n```yaml\n" + fm + "\n```\n" : "";
  const desc = fm.match(/^status:\s*(\S+)/m)?.[1];
  const head = [`title: ${JSON.stringify(title)}`];
  if (desc) head.push(`description: ${JSON.stringify("Status: " + desc)}`);
  if (page.order) head.push(`sidebar:\n  order: ${page.order}`);
  return `---\n${head.join("\n")}\n---\n${meta}${body}`;
}

function mermaid(body) {
  return body.replace(/^```mermaid\n([\s\S]*?)^```$/gm, (_, code) => {
    const esc = code.replace(/&/g, "&amp;").replace(/</g, "&lt;").replace(/>/g, "&gt;");
    return `<pre class="mermaid">\n${esc}</pre>`;
  });
}

// Rewrites relative Markdown links and images outside code blocks.
function links(body, from) {
  const parts = body.split(/(^```[\s\S]*?^```$)/m);
  return parts
    .map((part, i) => {
      if (i % 2 === 1) return part;
      return part.replace(/(!?)\[([^\]]*)\]\(([^)\s]+)\)/g, (all, bang, label, href) => {
        if (/^(https?:|mailto:|#|\/)/.test(href)) return all;
        const [path, hash = ""] = href.split("#");
        const target = posix.normalize(posix.join(posix.dirname(from), path));
        if (bang && target.startsWith("docs/images/")) return `![${label}](/${target.slice(5)})`;
        const url = urlOf.get(target);
        if (url) return `${bang}[${label}](${url}${hash ? "#" + hash : ""})`;
        if (target.startsWith("..")) return all;
        return `${bang}[${label}](${repoUrl}${target}${hash ? "#" + hash : ""})`;
      });
    })
    .join("");
}
