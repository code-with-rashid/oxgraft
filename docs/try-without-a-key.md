# Try it without an API key

Oxgraft ships a scripted `mock:` model, so you can watch the whole loop
(tool calls, approvals, checkpoints, the event stream) without an account or
network. The model's replies come from a JSON file; everything else (tools,
safety checks, sessions, undo) is the real thing.

## 1. A tiny project

```sh
mkdir oxdemo && cd oxdemo && git init -q
mkdir src && printf 'print("hello world")\n' > src/greet.py
git add -A && git commit -qm init
```

## 2. A script for the "model"

Save as `script.json`. Each entry is one model turn: some text, and the tool
calls it asks for.

```json
{"turns": [
  {"text": "Let me look at the greeting first.",
   "tool_calls": [{"name": "read", "input": {"path": "src/greet.py"}}]},
  {"text": "I'll make the name configurable.",
   "tool_calls": [{"name": "edit", "input": {"path": "src/greet.py",
     "old_string": "print(\"hello world\")",
     "new_string": "import sys\nname = sys.argv[1] if len(sys.argv) > 1 else \"world\"\nprint(f\"hello {name}\")"}}]},
  {"text": "Checking it runs.",
   "tool_calls": [{"name": "bash", "input": {"command": "python3 src/greet.py Ada"}}]},
  {"text": "Done: `src/greet.py` now takes an optional name and still defaults to \"world\"."}
]}
```

## 3. Run it and answer the prompts

```sh
oxgraft run --model mock:script.json "make the greeting take a name"
```

This is real output. Reading needs no approval; the edit and the command
ask first. Here the edit was approved (`y`) and the command declined (`n`):

```text
Let me look at the greeting first.
  → read src/greet.py
I'll make the name configurable.
  → edit src/greet.py
    │ - print("hello world")
    │ + import sys
    │ + name = sys.argv[1] if len(sys.argv) > 1 else "world"
    │ + print(f"hello {name}")
  allow edit: src/greet.py? [y]es / [n]o / [a]lways for all edit, or say what to do instead: y
Checking it runs.
  → bash python3 src/greet.py Ada
  allow bash: python3 src/greet.py Ada? [y]es / [n]o / [a]lways for this exact command, or say what to do instead: n
    ✗ The user declined this action. Do not retry it; choose another approach or explain what you need.
Done: `src/greet.py` now takes an optional name and still defaults to "world".

[done · 4 turns · 636 in / 43 out tokens]

changed in this run:
  src/greet.py | 4 +++-
  1 file changed, 3 insertions(+), 1 deletion(-)
undo all of it with: oxgraft restore 0 --session 20261129-145935-c7b9
session 20261129-145935-c7b9 · resume with: oxgraft run --resume 20261129-145935-c7b9 "..."
```

What happened, mapped onto [the loop](concepts/how-it-works.md):

```mermaid
sequenceDiagram
    participant M as mock model
    participant O as Oxgraft
    actor Y as You
    M->>O: turn 1: read src/greet.py
    O->>O: read is allowed by default
    O-->>M: file contents
    M->>O: turn 2: edit src/greet.py
    O->>Y: allow edit? (diff shown)
    Y-->>O: y
    O->>O: edit, checkpoint 1
    O-->>M: edited (1 → 3 lines)
    M->>O: turn 3: bash python3 …
    O->>Y: allow bash?
    Y-->>O: n
    O-->>M: declined: don't retry
    M->>O: turn 4: final answer
    O->>Y: summary + how to undo
```

> A mock model can't react: its turn 4 claims success even though you
> declined the check. A real model would read the "declined" result and
> change course. That's also why the mock is good for testing Oxgraft and
> useless for judging models.

## 4. Look around, then undo

```sh
oxgraft diff            # the patch the session made
oxgraft checkpoints     # 0 start, 1 turn 2
oxgraft restore 0       # back to hello world
cat src/greet.py
```

## 5. The same run, for scripts

`--json` prints one event per line; `--yes` approves `ask` actions (deny
rules and the built-in `.env` deny still apply). Since `--yes` lets shell
commands run with nobody approving each one, a run without an OS sandbox
also prints a warning naming the fix (`--profile sandboxed`); for this mock
script it is harmless.

```sh
oxgraft run --json --yes --model mock:script.json "make the greeting take a name"
```

```json
{"type":"session_started","protocol":1,"profile":"default","session_id":"20261129-145935-9fb4","model":"/tmp/script.json"}
{"type":"strategy_selected","seam":"edit_format","strategy":"search_replace"}
{"type":"turn_started","turn":1}
{"type":"message","role":"assistant","text":"Let me look at the greeting first."}
{"type":"tool_call","id":"mock_1_0","tool":"read","input":{"path":"src/greet.py"}}
{"type":"approval_resolved","id":"mock_1_0","decision":"allow","decided_by":"policy"}
{"type":"tool_result","id":"mock_1_0","ok":true,"output":"     1\tprint(\"hello world\")\n"}
{"type":"approval_requested","id":"mock_2_0","tool":"edit","resource":"src/greet.py"}
{"type":"approval_resolved","id":"mock_2_0","decision":"allow","decided_by":"user"}
{"type":"tool_result","id":"mock_3_0","ok":true,"output":"exit code: 0\n--- stdout ---\nhello Ada\n"}
{"type":"files_changed","files":["src/greet.py"]}
{"type":"session_finished","ok":true,"turns":4,"input_tokens":622,"output_tokens":43}
```

(Shortened: the real stream also has `text_delta`, every `tool_call`, and
one `strategy_selected` per seam.) See [Headless runs](headless.md).

## Things to try

- `--mode read-only`: the edit is refused, and the model is told why.
- Change the bash command to `rm -rf src` and add `--mode full-auto`: edits
  and commands now run without asking, but this one still asks. The rails
  behind that question are best-effort, not a boundary, so `full-auto`
  without an OS sandbox warns at start.
- Add `{"error": "transient"}` as a turn to watch retries, or
  `{"error": "auth"}` to see exit code `1`.
- Point the edit at `.env`: denied before you're even asked.
