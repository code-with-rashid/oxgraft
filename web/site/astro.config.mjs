import { defineConfig } from "astro/config";
import starlight from "@astrojs/starlight";

const MERMAID = `
const blocks = document.querySelectorAll("pre.mermaid");
if (blocks.length) {
  const { default: mermaid } = await import("https://cdn.jsdelivr.net/npm/mermaid@11.4.1/dist/mermaid.esm.min.mjs");
  const sources = [...blocks].map((b) => b.textContent);
  const draw = async () => {
    const dark = document.documentElement.dataset.theme !== "light";
    mermaid.initialize({ startOnLoad: false, theme: dark ? "dark" : "neutral", fontFamily: "system-ui, -apple-system, Segoe UI, Roboto, sans-serif" });
    blocks.forEach((b, i) => { b.removeAttribute("data-processed"); b.textContent = sources[i]; });
    await mermaid.run({ nodes: blocks });
  };
  await draw();
  new MutationObserver(draw).observe(document.documentElement, { attributes: true, attributeFilter: ["data-theme"] });
}
`;

export default defineConfig({
  site: "https://oxgraft.dev",
  integrations: [
    starlight({
      title: "Oxgraft",
      description: "The best of every coding agent, grafted into one.",
      social: [{ icon: "github", label: "GitHub", href: "https://github.com/code-with-rashid/oxgraft" }],
      // Mermaid diagrams (```mermaid in the repo's Markdown, rewritten by
      // scripts/sync-content.mjs) are drawn in the browser, following the theme.
      head: [{ tag: "script", attrs: { type: "module" }, content: MERMAID }],
      editLink: { baseUrl: "https://github.com/code-with-rashid/oxgraft/edit/main/" },
      sidebar: [
        { label: "Start", items: [{ label: "Overview", link: "/" }, { autogenerate: { directory: "start" } }] },
        { label: "Concepts", items: [{ autogenerate: { directory: "concepts" } }] },
        { label: "Reference", items: [{ autogenerate: { directory: "reference" } }] },
        { label: "Project", items: [{ autogenerate: { directory: "guides" } }] },
        {
          label: "Learning",
          items: [
            { label: "How Oxgraft learns", link: "/learning/" },
            { label: "Capability matrix", link: "/learning/capability-matrix/" },
            { label: "Graft results", link: "/learning/results/" },
            { label: "Harnesses", items: [{ autogenerate: { directory: "learning/harnesses" } }] },
            { label: "Grafts", items: [{ autogenerate: { directory: "learning/grafts" } }] },
          ],
        },
        { label: "Architecture decisions", items: [{ autogenerate: { directory: "adr" } }] },
      ],
    }),
  ],
});
