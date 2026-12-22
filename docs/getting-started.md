# Getting started

Five minutes from install to your first undone change.

## 1. Install

```sh
cargo install --git https://github.com/code-with-rashid/oxgraft oxgraft
```

Needs Rust 1.88+ and git. Prebuilt binaries will be attached to GitHub
releases.

## 2. Pick a model

Set a key and Oxgraft picks a sensible default, or name a model with
`--model provider/model`:

| You have | Do this |
|---|---|
| An Anthropic key | `export ANTHROPIC_API_KEY=…` (default model: `anthropic/claude-opus-5-5`; `--model sonnet` for a cheaper one) |
| An OpenAI key | `export OPENAI_API_KEY=…` and `--model openai/<model>` |
| OpenRouter, DeepSeek, Groq, Gemini, xAI, Mistral | `<PROVIDER>_API_KEY` and `--model <provider>/<model>` |
| Ollama or LM Studio | `--model ollama/<model>`; start Ollama with `OLLAMA_CONTEXT_LENGTH=32768 ollama serve` |
| Nothing yet | [try it without a key](try-without-a-key.md) |

Put the choice in `~/.config/oxgraft/config.toml` so you don't repeat it:

```toml
model = "anthropic/claude-opus-5-5"
```

## 3. Check the setup

```sh
cd your-repo
oxgraft doctor --live
```

`doctor` checks the model, the key, git, the shell, the sandbox and the
workspace's trust state; `--live` also sends one tiny request and one tool
call, so you know tool calling works before you rely on it.

## 4. Your first task

```sh
oxgraft                     # chat
oxgraft run "add a --verbose flag and a test for it"   # one task, then exit
```

Oxgraft reads freely, but asks before every edit and command:

```text
  → edit src/greet.py
    │ - print("hello world")
    │ + import sys
    │ + name = sys.argv[1] if len(sys.argv) > 1 else "world"
    │ + print(f"hello {name}")
  allow edit: src/greet.py? [y]es / [n]o / [a]lways for all edit, or say what to do instead:
```

Answer `y`, `n`, `a` (always, for this run), or type what it should do
instead ("use argparse"); that text goes back to the model. For a shell
command, `e` lets you rewrite it: your version runs instead, goes through
every check again (deny rules and risk rails still apply), and the model is
told what actually ran.

When it finishes you get a summary:

```text
[done · 4 turns · 636 in / 43 out tokens]

changed in this run:
  src/greet.py | 4 +++-
  1 file changed, 3 insertions(+), 1 deletion(-)
undo all of it with: oxgraft restore 0 --session 20261129-145935-c7b9
```

## 5. Undo

```sh
oxgraft checkpoints         # one snapshot per changing turn
oxgraft restore 0           # back to before the run (itself undoable)
```

See [Sessions, checkpoints and undo](concepts/sessions-and-undo.md).

## 6. Ask less often (when you trust it)

```sh
oxgraft --mode auto-edit                 # edits without asking; commands still ask
oxgraft run --allow-tool 'bash:cargo *' "fix the failing test"
oxgraft run --until "cargo test" "fix the failing test"   # not done until tests pass (trusted workspaces only)
```

Risky commands (`rm -rf`, `curl … | sh`, `sudo`) ask every time, whatever
you choose. See the [safety model](concepts/safety.md).

## Useful in chat

| Type | Does |
|---|---|
| `@src/main.rs` | attach a file to your message |
| `!cargo test` | run a command yourself; its output goes with your next message |
| `"""` | start / end a multi-line message |
| `/diff`, `/undo`, `/checkpoints`, `/restore N` | review and roll back |
| `/mode auto-edit`, `/model sonnet` | switch without restarting |
| `/compact`, `/cost`, `/commit`, `/help` | housekeeping |
| Ctrl-C | interrupt the current turn; twice to quit |

Next: [How it works](concepts/how-it-works.md).
