#!/usr/bin/env node
// Runs the tasks in evals/tasks/ against one or more profiles with one model
// and prints a Markdown table that pastes into a graft record's Evaluation
// section (see docs/evaluation.md and .agents/skills/run-evals/SKILL.md).
//
//   node scripts/eval.mjs --profiles baseline,default,tolerant --model sonnet [--repeat 3]
//   node scripts/eval.mjs --smoke      offline runner self-test with the mock model
//
// Exit codes: 0 done, 1 a run failed under --require-pass (or --smoke),
// 2 usage or setup error, 3 blocked (no API key for the model's provider).
import { spawnSync } from "node:child_process";
import { cpSync, existsSync, mkdirSync, mkdtempSync, readFileSync, readdirSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, isAbsolute, join, resolve } from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";

const ROOT = resolve(dirname(fileURLToPath(import.meta.url)), "..");
const TASKS_DIR = join(ROOT, "evals", "tasks");
const exe = process.platform === "win32" ? ".exe" : "";

const USAGE = `usage: node scripts/eval.mjs --profiles P1,P2 --model MODEL [options]
       node scripts/eval.mjs --smoke

  --profiles LIST     profile names (profiles/<name>.toml) or .toml paths
  --model MODEL       provider/model, an alias (sonnet, opus, ...), or "mock"
                      to drive each task with its mock.json (runner test only)
  --tasks LIST        task ids (default: every task in evals/tasks)
  --repeat N          runs per task and profile (default 1)
  --bin PATH          oxgraft binary (default: target/debug/oxgraft)
  --json FILE         also write every run and the summary as JSON
  --graft PROFILE     label PROFILE's row "with this graft" and default's
                      row "default (before)", as in the graft template
  --require-pass      exit 1 unless every run's check passed
  --keep              keep the temp workspaces and logs (path printed)
  --smoke             all tasks, --model mock, every profile in
                      SMOKE_PROFILES, --require-pass, plus runner assertions`;

const SMOKE_PROFILES = ["default", "baseline", "tolerant", "hashline", "minimal"];

// Providers that need a key, from crates/oxgraft-providers (anthropic.rs,
// openai.rs PRESETS). ollama, lmstudio and compatible run without one.
const KEY_ENV = {
  anthropic: ["ANTHROPIC_API_KEY", "ANTHROPIC_AUTH_TOKEN"],
  openai: ["OPENAI_API_KEY"],
  openrouter: ["OPENROUTER_API_KEY"],
  deepseek: ["DEEPSEEK_API_KEY"],
  groq: ["GROQ_API_KEY"],
  gemini: ["GEMINI_API_KEY"],
  xai: ["XAI_API_KEY"],
  mistral: ["MISTRAL_API_KEY"],
};
const ALIASES = new Set(["opus", "sonnet", "haiku", "fable"]); // all anthropic/
// Settings that would override what the runner passes, or leak between runs.
const STRIP_ENV = ["OXGRAFT_MODEL", "OXGRAFT_PROFILE", "OXGRAFT_MAX_TURNS", "OXGRAFT_APPROVAL_MODE", "OXGRAFT_DATA_DIR"];

class UsageError extends Error {}

function parseArgs(argv) {
  const opts = { repeat: 1, profiles: [], tasks: null, keep: false, requirePass: false, smoke: false };
  const value = (i, name) => {
    if (i + 1 >= argv.length || argv[i + 1].startsWith("--")) throw new UsageError(`${name} needs a value`);
    return argv[i + 1];
  };
  const list = (s) => s.split(",").map((x) => x.trim()).filter(Boolean);
  for (let i = 0; i < argv.length; i++) {
    const a = argv[i];
    switch (a) {
      case "--profiles": opts.profiles = list(value(i++, a)); break;
      case "--model": opts.model = value(i++, a); break;
      case "--tasks": opts.tasks = list(value(i++, a)); break;
      case "--repeat": opts.repeat = Number(value(i++, a)); break;
      case "--bin": opts.bin = value(i++, a); break;
      case "--json": opts.json = value(i++, a); break;
      case "--graft": opts.graft = value(i++, a); break;
      case "--require-pass": opts.requirePass = true; break;
      case "--keep": opts.keep = true; break;
      case "--smoke": opts.smoke = true; break;
      case "-h": case "--help": console.log(USAGE); process.exit(0); break;
      default: throw new UsageError(`unknown argument ${a}`);
    }
  }
  if (opts.smoke) {
    opts.model ??= "mock";
    if (opts.profiles.length === 0) opts.profiles = SMOKE_PROFILES;
    opts.requirePass = true;
  }
  if (!opts.model) throw new UsageError("--model is required");
  if (opts.profiles.length === 0) throw new UsageError("--profiles is required");
  if (!Number.isInteger(opts.repeat) || opts.repeat < 1) throw new UsageError("--repeat must be a positive integer");
  if (opts.graft && !opts.profiles.includes(opts.graft)) throw new UsageError(`--graft ${opts.graft} is not in --profiles`);
  const target = process.env.CARGO_TARGET_DIR || join(ROOT, "target");
  opts.bin = resolve(opts.bin ?? join(target, "debug", `oxgraft${exe}`));
  return opts;
}

// meta.toml is a flat subset of TOML: key = "string" | integer | ["a", "b"].
// Parsed here so the runner needs nothing installed (it runs in CI's Rust job).
function parseMeta(text, where) {
  const meta = {};
  for (const [n, raw] of text.split(/\r?\n/).entries()) {
    const line = raw.replace(/^\s+|\s+$/g, "");
    if (!line || line.startsWith("#")) continue;
    const m = /^([A-Za-z0-9_]+)\s*=\s*(.+)$/.exec(line);
    if (!m) throw new UsageError(`${where}:${n + 1}: expected key = value`);
    try {
      meta[m[1]] = JSON.parse(m[2]);
    } catch {
      throw new UsageError(`${where}:${n + 1}: value must be a "string", an integer or a ["list"]`);
    }
  }
  for (const key of ["timeout_secs", "max_turns"]) {
    if (!Number.isInteger(meta[key]) || meta[key] < 1) throw new UsageError(`${where}: ${key} must be a positive integer`);
  }
  if (!Array.isArray(meta.tags ?? [])) throw new UsageError(`${where}: tags must be a list`);
  // A mock.json written in one edit format only fits the profiles using it.
  if (meta.mock_profiles !== undefined && !(Array.isArray(meta.mock_profiles) && meta.mock_profiles.length)) {
    throw new UsageError(`${where}: mock_profiles must be a non-empty list`);
  }
  return meta;
}

function loadTasks(only) {
  if (!existsSync(TASKS_DIR)) throw new UsageError(`${TASKS_DIR} does not exist`);
  const ids = readdirSync(TASKS_DIR, { withFileTypes: true }).filter((d) => d.isDirectory()).map((d) => d.name).sort();
  for (const id of only ?? []) if (!ids.includes(id)) throw new UsageError(`unknown task ${id} (have: ${ids.join(", ")})`);
  return ids
    .filter((id) => !only || only.includes(id))
    .map((id) => {
      const dir = join(TASKS_DIR, id);
      for (const f of ["task.md", "check", "meta.toml", "setup"]) {
        if (!existsSync(join(dir, f))) throw new UsageError(`evals/tasks/${id}: missing ${f}`);
      }
      const mock = join(dir, "mock.json");
      return {
        id,
        dir,
        prompt: readFileSync(join(dir, "task.md"), "utf8").trim(),
        meta: parseMeta(readFileSync(join(dir, "meta.toml"), "utf8"), `evals/tasks/${id}/meta.toml`),
        mock: existsSync(mock) ? mock : null,
      };
    });
}

function resolveProfile(p) {
  if (p.endsWith(".toml") || p.includes("/") || p.includes("\\")) {
    const path = isAbsolute(p) ? p : resolve(p);
    if (!existsSync(path)) throw new UsageError(`profile file ${p} does not exist`);
    return path;
  }
  const path = join(ROOT, "profiles", `${p}.toml`);
  if (!existsSync(path)) {
    const have = readdirSync(join(ROOT, "profiles")).filter((f) => f.endsWith(".toml")).map((f) => f.slice(0, -5));
    throw new UsageError(`unknown profile ${p} (have: ${have.join(", ")})`);
  }
  return path;
}

/** The env vars the model's provider needs, or [] if it needs none (or is unknown). */
function keyEnvFor(model) {
  if (model === "mock" || model.startsWith("mock:")) return [];
  const provider = ALIASES.has(model.toLowerCase()) ? "anthropic" : model.split("/")[0];
  return KEY_ENV[provider] ?? [];
}

function runEnv(runDir) {
  const env = { ...process.env };
  for (const k of STRIP_ENV) delete env[k];
  const home = join(runDir, "home");
  mkdirSync(home, { recursive: true });
  // No user config, global instructions or skills: every run starts the same.
  Object.assign(env, {
    HOME: home,
    USERPROFILE: home,
    XDG_CONFIG_HOME: join(home, ".config"),
    XDG_DATA_HOME: join(home, ".local", "share"),
    APPDATA: join(home, "AppData"),
    OXGRAFT_DATA_DIR: join(runDir, "data"),
    GIT_AUTHOR_NAME: "eval",
    GIT_AUTHOR_EMAIL: "eval@localhost",
    GIT_COMMITTER_NAME: "eval",
    GIT_COMMITTER_EMAIL: "eval@localhost",
  });
  return env;
}

function parseEvents(stdout) {
  const m = {
    finished: false, ok: false, reason: null, turns: 0, input_tokens: 0, output_tokens: 0,
    tool_calls: 0, tool_errors: 0, edit_errors: 0, compactions: 0, retries: 0, denials: 0,
    warnings: 0, bad_lines: 0, tools: {},
  };
  const toolOf = new Map();
  // Compactions come from `context_compacted` events (GRAFT-0154); binaries older
  // than that only print the warning, so its text is the fallback.
  let compactedEvents = 0;
  let compactedWarnings = 0;
  for (const line of stdout.split("\n")) {
    if (!line.trim()) continue;
    let e;
    try {
      e = JSON.parse(line);
    } catch {
      m.bad_lines++;
      continue;
    }
    switch (e.type) {
      case "tool_call":
        m.tool_calls++;
        m.tools[e.tool] = (m.tools[e.tool] ?? 0) + 1;
        toolOf.set(e.id, e.tool);
        break;
      case "tool_result":
        if (!e.ok) {
          m.tool_errors++;
          if (["edit", "write", "apply_patch"].includes(toolOf.get(e.id))) m.edit_errors++;
        }
        break;
      case "approval_resolved":
        if (e.decision !== "allow") m.denials++;
        break;
      case "retrying":
        m.retries++;
        break;
      case "warning":
        m.warnings++;
        if (/^context compacted/.test(e.message ?? "")) compactedWarnings++;
        break;
      case "context_compacted":
        compactedEvents++;
        break;
      case "session_finished":
        Object.assign(m, {
          finished: true, ok: !!e.ok, reason: e.reason ?? null, turns: e.turns ?? 0,
          input_tokens: e.input_tokens ?? 0, output_tokens: e.output_tokens ?? 0,
        });
        break;
    }
  }
  m.compactions = compactedEvents || compactedWarnings;
  return m;
}

function git(cwd, env, args) {
  return spawnSync("git", args, { cwd, env, stdio: "ignore" }).status === 0;
}

function runOne(task, profile, profilePath, rep, opts, root) {
  const runDir = join(root, task.id, profile, String(rep));
  const ws = join(runDir, "ws");
  mkdirSync(runDir, { recursive: true });
  cpSync(join(task.dir, "setup"), ws, { recursive: true });
  const env = runEnv(runDir);
  // A committed git repo, as in real use; the model may use `git diff`.
  if (git(ws, env, ["init", "-q"])) {
    git(ws, env, ["add", "-A"]);
    git(ws, env, ["commit", "-q", "--no-gpg-sign", "-m", "task setup"]);
  }
  const model = opts.model === "mock" ? `mock:${mockFor(task, profile)}` : opts.model;
  const args = ["run", "--json", "--yes", "--profile", profilePath, "--model", model, "--max-turns", String(task.meta.max_turns)];
  const started = process.hrtime.bigint();
  const res = spawnSync(opts.bin, args, {
    cwd: ws, env, input: task.prompt, encoding: "utf8",
    timeout: task.meta.timeout_secs * 1000, maxBuffer: 512 * 1024 * 1024,
  });
  const wall_ms = Number((process.hrtime.bigint() - started) / 1000000n);
  if (res.error && res.error.code !== "ETIMEDOUT") throw new UsageError(`cannot run ${opts.bin}: ${res.error.message}`);
  const timed_out = res.error?.code === "ETIMEDOUT";
  const events = parseEvents(res.stdout ?? "");
  const stderr = res.stderr ?? "";

  const chk = spawnSync("sh", [join(task.dir, "check")], {
    cwd: ws, env: { ...env, EVAL_TASK_DIR: task.dir }, encoding: "utf8", timeout: 120_000,
  });
  const check_output = `${chk.stdout ?? ""}${chk.stderr ?? ""}`.trim();
  const run = {
    task: task.id, profile, rep, pass: chk.status === 0, exit_code: res.status, timed_out, wall_ms,
    ...events, check_output: check_output.slice(-2000), stderr: stderr.trim().slice(-2000),
  };
  if (opts.keep) {
    writeFileSync(join(runDir, "events.jsonl"), res.stdout ?? "");
    writeFileSync(join(runDir, "stderr.txt"), stderr);
    writeFileSync(join(runDir, "check.txt"), check_output);
  } else {
    rmSync(runDir, { recursive: true, force: true });
  }
  return run;
}

// ----------------------------------------------------------------- report

const mean = (xs) => (xs.length ? xs.reduce((a, b) => a + b, 0) / xs.length : 0);
const k = (n) => (n >= 1000 ? `${(n / 1000).toFixed(1)}k` : `${Math.round(n)}`);
const secs = (ms) => `${(ms / 1000).toFixed(1)} s`;

function summarise(runs) {
  const tokens = runs.map((r) => r.input_tokens + r.output_tokens);
  return {
    runs: runs.length,
    passes: runs.filter((r) => r.pass).length,
    mean_tokens: mean(tokens),
    mean_input_tokens: mean(runs.map((r) => r.input_tokens)),
    mean_output_tokens: mean(runs.map((r) => r.output_tokens)),
    mean_turns: mean(runs.map((r) => r.turns)),
    mean_wall_ms: mean(runs.map((r) => r.wall_ms)),
    mean_tool_calls: mean(runs.map((r) => r.tool_calls)),
    tool_errors: runs.reduce((a, r) => a + r.tool_errors, 0),
    edit_errors: runs.reduce((a, r) => a + r.edit_errors, 0),
    compactions: runs.reduce((a, r) => a + r.compactions, 0),
    timeouts: runs.filter((r) => r.timed_out).length,
    unfinished: runs.filter((r) => !r.ok).length,
  };
}

function label(profile, opts) {
  if (!opts.graft) return profile;
  if (profile === opts.graft) return "with this graft";
  if (profile === "default") return "default (before)";
  return profile;
}

function markdown(report, opts) {
  const { tasks, profiles, summary, runs } = report;
  const out = [];
  out.push(`Model \`${report.model}\`, ${tasks.length} tasks × ${opts.repeat} run(s) per profile, ${report.oxgraft} (${report.commit}), ${report.date}.`);
  out.push("");
  out.push("| Profile | Tasks | Pass rate | Tokens | Wall time | Notes |");
  out.push("|---|---|---|---|---|---|");
  for (const p of profiles) {
    const s = summary[p];
    const pct = s.runs ? Math.round((100 * s.passes) / s.runs) : 0;
    const notes = [
      opts.graft && p === opts.graft ? `profile \`${p}\`` : null,
      `${s.mean_turns.toFixed(1)} turns`,
      `${s.mean_tool_calls.toFixed(1)} tool calls`,
      `${s.edit_errors} failed edits`,
      `${s.tool_errors} tool errors`,
      `${s.compactions} compactions`,
      s.timeouts ? `${s.timeouts} timeouts` : null,
      s.unfinished ? `${s.unfinished} runs not ok` : null,
    ].filter(Boolean).join(", ");
    const ran = new Set(runs.filter((r) => r.profile === p).map((r) => r.task)).size;
    out.push(`| ${label(p, opts)} | ${ran} × ${opts.repeat} | ${s.passes}/${s.runs} (${pct}%) | ${k(s.mean_tokens)} (in ${k(s.mean_input_tokens)} / out ${k(s.mean_output_tokens)}) | ${secs(s.mean_wall_ms)} | ${notes} |`);
  }
  out.push("");
  out.push("Tokens and wall time are means per run. Per task (passes/runs · mean tokens · mean turns):");
  out.push("");
  out.push(`| Task | ${profiles.map((p) => label(p, opts)).join(" | ")} |`);
  out.push(`|---|${profiles.map(() => "---").join("|")}|`);
  for (const t of tasks) {
    const cells = profiles.map((p) => {
      const rs = runs.filter((r) => r.task === t && r.profile === p);
      const s = summarise(rs);
      return `${s.passes}/${s.runs} · ${k(s.mean_tokens)} · ${s.mean_turns.toFixed(1)}`;
    });
    out.push(`| ${t} | ${cells.join(" | ")} |`);
  }
  const failed = runs.filter((r) => !r.pass);
  if (failed.length) {
    out.push("");
    out.push("Failures:");
    out.push("");
    for (const r of failed) {
      const why = r.timed_out ? "timed out" : r.check_output.split("\n").filter(Boolean).pop() || `check failed (oxgraft exit ${r.exit_code})`;
      out.push(`- ${r.task} / ${r.profile} #${r.rep}: ${why}${r.reason ? `; run ended: ${r.reason}` : ""}`);
    }
  }
  out.push("");
  out.push("Command:");
  out.push("");
  out.push("```sh");
  out.push(report.command);
  out.push("```");
  return out.join("\n");
}

// ------------------------------------------------------------------- main

function main() {
  let opts;
  try {
    opts = parseArgs(process.argv.slice(2));
  } catch (e) {
    if (e instanceof UsageError) {
      console.error(`eval: ${e.message}\n\n${USAGE}`);
      return 2;
    }
    throw e;
  }
  if (opts.smoke && process.platform === "win32") {
    console.log("eval: smoke test skipped on Windows (tasks' checks need a POSIX sh)");
    return 0;
  }
  const tasks = loadTasks(opts.tasks);
  const profiles = opts.profiles.map((p) => [p, resolveProfile(p)]);
  if (!existsSync(opts.bin)) throw new UsageError(`no oxgraft binary at ${opts.bin}; run \`cargo build -p oxgraft\` or pass --bin`);
  const command = `node scripts/eval.mjs ${process.argv.slice(2).filter((a, i, all) => a !== "--bin" && all[i - 1] !== "--bin").join(" ")}`;
  const version = spawnSync(opts.bin, ["--version"], { encoding: "utf8" }).stdout?.trim() || "oxgraft ?";
  const head = spawnSync("git", ["rev-parse", "--short", "HEAD"], { cwd: ROOT, encoding: "utf8" }).stdout?.trim() || "unknown";
  const dirty = spawnSync("git", ["status", "--porcelain"], { cwd: ROOT, encoding: "utf8" }).stdout?.trim();
  const report = {
    schema: 1, status: "ok", model: opts.model, profiles: opts.profiles, tasks: [], repeat: opts.repeat,
    oxgraft: version, commit: dirty ? `${head}-dirty` : head, date: new Date().toISOString().slice(0, 10), command,
    passthrough_env: Object.keys(process.env).filter((e) => e.startsWith("OXGRAFT_") && !STRIP_ENV.includes(e)).sort(),
    skipped: [], runs: [], summary: {},
  };
  const writeJson = () => opts.json && writeFileSync(opts.json, `${JSON.stringify(report, null, 2)}\n`);

  // The OpenHands verify-sdk idea: a live recipe with no key is "blocked", not failed.
  const keys = keyEnvFor(opts.model);
  if (keys.length && !keys.some((e) => process.env[e])) {
    report.status = "blocked";
    report.blocked_reason = `no API key: set ${keys.join(" or ")} to evaluate ${opts.model}`;
    writeJson();
    console.log(`blocked: ${report.blocked_reason}`);
    return 3;
  }

  const runnable = tasks.filter((t) => {
    if (opts.model !== "mock" || t.mock) return true;
    report.skipped.push({ task: t.id, reason: "no mock.json" });
    return false;
  });
  report.tasks = runnable.map((t) => t.id);
  const root = mkdtempSync(join(tmpdir(), "oxgraft-eval-"));
  const mockOnlyFor = (task, profile) =>
    opts.model === "mock" && task.meta.mock_profiles && !task.meta.mock_profiles.includes(profile) &&
    mockFor(task, profile) === task.mock;
  // A profile with a `tools` allowlist (GRAFT-0199) can't replay a mock that
  // calls other tools: skipped, like a mock written for another edit format.
  const allowlists = new Map(profiles.map(([p, path]) => [p, profileTools(path)]));
  const mockMissing = (task, profile) => {
    const allowed = allowlists.get(profile);
    if (opts.model !== "mock" || !allowed) return [];
    return [...mockTools(task, profile)].filter((t) => !allowed.includes(t));
  };
  const skips = (t, p) => mockOnlyFor(t, p) || mockMissing(t, p).length > 0;
  const total = runnable.reduce((a, t) => a + profiles.filter(([p]) => !skips(t, p)).length, 0) * opts.repeat;
  let n = 0;
  const assertions = [];
  for (const task of runnable) {
    if (opts.smoke && checkPassesUntouched(task, root)) {
      assertions.push(`${task.id}: check passes on the untouched setup, so it proves nothing`);
    }
    for (const [profile, path] of profiles) {
      if (mockOnlyFor(task, profile)) {
        report.skipped.push({ task: task.id, profile, reason: `mock.json is for ${task.meta.mock_profiles.join(", ")}` });
        continue;
      }
      const missing = mockMissing(task, profile);
      if (missing.length) {
        report.skipped.push({ task: task.id, profile, reason: `mock.json calls ${missing.join(", ")}, which the profile does not offer` });
        continue;
      }
      for (let rep = 1; rep <= opts.repeat; rep++) {
        const run = runOne(task, profile, path, rep, opts, root);
        report.runs.push(run);
        n++;
        console.error(`[${n}/${total}] ${task.id} / ${profile} #${rep}: ${run.pass ? "pass" : "FAIL"} (${run.turns} turns, ${k(run.input_tokens + run.output_tokens)} tokens, ${secs(run.wall_ms)})`);
        if (run.exit_code === 2) {
          throw new UsageError(`oxgraft rejected the run (exit 2): ${run.stderr.split("\n").pop()}`);
        }
        if (/no credentials/.test(run.stderr) && n === 1) {
          report.status = "blocked";
          report.blocked_reason = run.stderr.split("\n").pop();
          writeJson();
          console.log(`blocked: ${report.blocked_reason}`);
          return 3;
        }
        if (opts.smoke) assertions.push(...smokeAssertions(task, run));
      }
    }
  }
  for (const [p] of profiles) report.summary[p] = summarise(report.runs.filter((r) => r.profile === p));
  writeJson();
  console.log(markdown(report, opts));
  if (report.skipped.length) {
    const what = (s) => `${s.task}${s.profile ? ` / ${s.profile}` : ""} (${s.reason})`;
    console.log(`\nSkipped: ${report.skipped.map(what).join(", ")}`);
  }
  if (opts.keep) console.error(`eval: workspaces and logs kept in ${root}`);
  else rmSync(root, { recursive: true, force: true });

  if (assertions.length) {
    console.error(`\neval: smoke test failed:\n${assertions.map((a) => `  - ${a}`).join("\n")}`);
    return 1;
  }
  if (opts.requirePass && report.runs.some((r) => !r.pass)) return 1;
  return 0;
}

/** A profile's `tools = [...]` allowlist, or null. */
function profileTools(path) {
  return profileToolsFrom(readFileSync(path, "utf8"), path);
}

/**
 * The top-level `tools = [...]` key of a profile's TOML text (one line, as in
 * profiles/), or null. Lines inside a multi-line string (a `system_prompt`)
 * or a table are not top-level keys (GRAFT-0199 review fix).
 */
export function profileToolsFrom(text, where) {
  let open = null; // the delimiter of the multi-line string being read
  for (const line of text.split(/\r?\n/)) {
    if (open) {
      if (line.includes(open)) open = null;
      continue;
    }
    const key = line.trim();
    if (key.startsWith("[")) return null; // a table: no more top-level keys
    const delim = ['"""', "'''"].find((d) => line.includes(d));
    if (delim && line.split(delim).length === 2) {
      open = delim;
      continue;
    }
    const m = /^tools\s*=\s*(.*)$/.exec(key);
    if (!m) continue;
    const tools = tomlStringArray(m[1]);
    if (tools) return tools;
    throw new UsageError(`${where}: write \`tools\` on one line as ["a", "b"]`);
  }
  return null;
}

/**
 * A TOML array of strings written on one line (`["a", 'b',] # note`): basic
 * strings with escapes or literal strings, a trailing comma and a comment
 * allowed (GRAFT-0199 review fix 449), or null when `text` is anything else.
 */
function tomlStringArray(text) {
  let i = 0;
  const space = () => {
    while (i < text.length && (text[i] === " " || text[i] === "\t")) i++;
  };
  space();
  if (text[i] !== "[") return null;
  i++;
  const out = [];
  for (;;) {
    space();
    if (text[i] === "]") break;
    const quote = text[i];
    if (quote !== '"' && quote !== "'") return null;
    const start = i;
    i++;
    while (i < text.length && text[i] !== quote) i += quote === '"' && text[i] === "\\" ? 2 : 1;
    if (i >= text.length) return null;
    i++;
    if (quote === "'") {
      out.push(text.slice(start + 1, i - 1));
    } else {
      try {
        out.push(JSON.parse(text.slice(start, i)));
      } catch {
        return null;
      }
    }
    space();
    if (text[i] === ",") i++;
    else if (text[i] !== "]") return null;
  }
  i++;
  space();
  return i >= text.length || text[i] === "#" ? out : null;
}

/**
 * The mock script a profile replays for a task: `mock.<profile>.json` when
 * the task has one (e.g. a bash-only solution for `minimal`), else
 * `mock.json`, so a profile with its own script doesn't change what the
 * others cover (GRAFT-0199 review fix).
 */
export function mockFor(task, profile) {
  const own = join(task.dir, `mock.${profile}.json`);
  return existsSync(own) ? own : task.mock;
}

/** The tool names a profile's mock script for a task calls. */
function mockTools(task, profile) {
  const script = JSON.parse(readFileSync(mockFor(task, profile), "utf8"));
  return new Set(script.turns.flatMap((t) => (t.tool_calls ?? []).map((c) => c.name)));
}

function checkPassesUntouched(task, root) {
  const ws = join(root, task.id, "untouched");
  cpSync(join(task.dir, "setup"), ws, { recursive: true });
  const res = spawnSync("sh", [join(task.dir, "check")], {
    cwd: ws, env: { ...process.env, EVAL_TASK_DIR: task.dir }, stdio: "ignore", timeout: 120_000,
  });
  rmSync(ws, { recursive: true, force: true });
  return res.status === 0;
}

/** The mock runs are scripted: the runner must see exactly what the script does. */
function smokeAssertions(task, run) {
  const where = `${task.id} / ${run.profile}`;
  const script = JSON.parse(readFileSync(mockFor(task, run.profile), "utf8"));
  const calls = script.turns.reduce((a, t) => a + (t.tool_calls?.length ?? 0), 0);
  const problems = [];
  if (!run.pass) problems.push(`${where}: check failed: ${run.check_output || run.stderr}`);
  if (run.exit_code !== 0 || !run.ok) problems.push(`${where}: oxgraft exit ${run.exit_code}, ok=${run.ok}: ${run.stderr}`);
  if (run.turns !== script.turns.length) problems.push(`${where}: ${run.turns} turns, script has ${script.turns.length}`);
  if (run.tool_calls !== calls) problems.push(`${where}: ${run.tool_calls} tool calls, script has ${calls}`);
  if (run.tool_errors) problems.push(`${where}: ${run.tool_errors} tool errors`);
  if (!(run.input_tokens > 0 && run.output_tokens > 0)) problems.push(`${where}: no token counts`);
  if (run.bad_lines) problems.push(`${where}: ${run.bad_lines} stdout lines are not JSON`);
  return problems;
}

if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) {
  try {
    process.exitCode = main();
  } catch (e) {
    if (!(e instanceof UsageError)) throw e;
    console.error(`eval: ${e.message}`);
    process.exitCode = 2;
  }
}
