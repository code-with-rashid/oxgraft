# First real-model run

A checklist for the first runs against real models. Everything in draft PR
#4 has passed CI with the `mock:` provider, but none of it has met a real
model yet. Work through the steps in order; each one says what to look for.

## 1. Build this branch

```sh
git clone https://github.com/code-with-rashid/oxgraft && cd oxgraft
git switch ccr-5b53497d-kxyrin
cargo build --release -p oxgraft
export PATH="$PWD/target/release:$PATH"
```

## 2. Check each provider before using it

```sh
export ANTHROPIC_API_KEY=…
oxgraft doctor --live --model anthropic/claude-opus-5-5
OXGRAFT_STREAM=0 oxgraft doctor --live --model anthropic/claude-opus-5-5

export OPENROUTER_API_KEY=…   # or OPENAI_API_KEY with --model openai/<model>
oxgraft doctor --live --model openrouter/<model>

OLLAMA_CONTEXT_LENGTH=32768 ollama serve &
oxgraft doctor --live --model ollama/<model>
```

`--live` sends one reply and one tool call. If streaming fails and
`OXGRAFT_STREAM=0` works, note which provider.

## 3. One small task per provider

Use a scratch repo, not real work:

```sh
mkdir /tmp/ox-try && cd /tmp/ox-try && git init -q
printf 'def add(a, b):\n    return a - b\n' > calc.py
oxgraft run "fix the bug in calc.py and add a test for it"
```

Then the same task with the sandbox (Linux needs `bwrap`, macOS uses
Seatbelt):

```sh
oxgraft run --profile sandboxed "fix the bug in calc.py and add a test for it"
```

## 4. Things to watch for

These come from the 2026-12-12 watch round and the fixes made that day:

- **Long silences.** The stream idle timeout counts bytes, so a provider that
  sends keep-alives (OpenRouter) can hide a stalled stream for a long time.
  If a reply hangs, note the provider and how long.
- **Compaction with thinking.** Run a long chat with Claude until it compacts
  (`/compact` forces it). The summary request has never run on a history that
  holds extended thinking blocks.
- **Fallbacks.** If you set a `[provider] fallback` chain, check that a
  fallback uses its own model id and base URL.
- **Small windows.** With a small Ollama window and many MCP tools, a
  first-turn overflow should now fail at once and name the largest parts
  (GRAFT-0224), not compact or advise a lower `context_window`.
- **Refused requests.** A 403 (region, model access, gateway policy) should
  now say the request was refused, not that the key was rejected (GRAFT-0223).
- **Instruction files.** If `CLAUDE.md` links to `AGENTS.md`, the
  instructions should appear once (GRAFT-0221).
- **Unattended runs.** `--yes` or `full-auto` without a sandbox now prints one
  warning line (ADR 0020). That is expected.
- **Untrusted workspaces.** `verify_command`, `run --until` and language
  servers stay off until the workspace is trusted. To trust one, add it to
  `trusted_workspaces` in `~/.config/oxgraft/config.toml`, then run
  `oxgraft trust`.

## 5. Numbers for the grafts

Once the smoke runs work, the offline eval gives the first real numbers:

```sh
node scripts/eval.mjs --profiles baseline,default --model sonnet --repeat 3 --json results.json
```

Follow the [`run-evals` skill](../.agents/skills/run-evals/SKILL.md) to record
them. Every graft stays `trial` until a result like this backs it.

## 6. What to keep

For anything that goes wrong, `oxgraft sessions` lists the runs and
`oxgraft export <id>` writes one out. Saved sessions mask known secrets, but
read an export before sharing it.
