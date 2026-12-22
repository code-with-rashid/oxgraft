// Tests for the eval runner's profile and mock helpers (GRAFT-0199 review fix,
// SPEC-0003 AC154). Run: node --test scripts/eval.test.mjs
import assert from "node:assert/strict";
import { existsSync, readFileSync } from "node:fs";
import { test } from "node:test";
import { mockFor, profileToolsFrom } from "./eval.mjs";

test("a top-level tools key is read", () => {
  assert.deepEqual(profileToolsFrom('name = "m"\ntools = ["bash", "bash_output"]\n', "p"), ["bash", "bash_output"]);
  assert.equal(profileToolsFrom('name = "m"\n', "p"), null);
  assert.deepEqual(profileToolsFrom(readFileSync("profiles/minimal.toml", "utf8"), "minimal"), ["bash", "bash_output"]);
});

test("tools inside a multi-line system_prompt or a table is not the allowlist", () => {
  const inPrompt = 'name = "x"\nsystem_prompt = """\nYou can use these:\ntools = ["edit"]\n"""\n';
  assert.equal(profileToolsFrom(inPrompt, "p"), null);
  const literal = "name = 'x'\nsystem_prompt = '''\ntools = [\"edit\"]\n'''\ntools = [\"bash\"]\n";
  assert.deepEqual(profileToolsFrom(literal, "p"), ["bash"]);
  const oneLine = 'system_prompt = """short"""\ntools = ["read"]\n';
  assert.deepEqual(profileToolsFrom(oneLine, "p"), ["read"]);
  assert.equal(profileToolsFrom('[strategies]\ntools = ["edit"]\n', "p"), null);
});

test("a tools list not on one line is a usage error", () => {
  assert.throws(() => profileToolsFrom('tools = [\n  "bash",\n]\n', "p.toml"), /p\.toml: write `tools` on one line/);
});

test("a profile's own mock script wins over mock.json", () => {
  const dir = "evals/tasks/shell-output-fingerprint";
  const task = { dir, mock: `${dir}/mock.json` };
  assert.ok(existsSync(`${dir}/mock.minimal.json`));
  assert.equal(mockFor(task, "minimal"), `${dir}/mock.minimal.json`);
  assert.equal(mockFor(task, "default"), task.mock);
  // The default profiles keep the script that also reads with `read`.
  assert.match(readFileSync(task.mock, "utf8"), /"name": "read"/);
});

// Review fix 449, SPEC-0003 AC156: any one-line TOML array of strings.
test("tools in valid one-line TOML is read", () => {
  assert.deepEqual(profileToolsFrom('tools = ["bash"] # comment\n', "p"), ["bash"]);
  assert.deepEqual(profileToolsFrom("tools = ['bash', 'bash_output']\n", "p"), ["bash", "bash_output"]);
  assert.deepEqual(profileToolsFrom("tools = [ \"read\", 'grep', ]\n", "p"), ["read", "grep"]);
  assert.deepEqual(profileToolsFrom("tools = [\"a\\\"b\", 'c\\d']\n", "p"), ['a"b', "c\\d"]);
  assert.deepEqual(profileToolsFrom("tools = []\n", "p"), []);
  for (const bad of ['tools = ["bash" "read"]', "tools = [bash]", 'tools = ["bash"] extra', 'tools = "bash"']) {
    assert.throws(() => profileToolsFrom(`${bad}\n`, "p.toml"), /p\.toml: write `tools` on one line/, bad);
  }
});
