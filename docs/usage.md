# Using Oxgraft

The reference: every command, flag and config key. New here? Start with
[Getting started](getting-started.md); for the ideas behind it, see
[How it works](concepts/how-it-works.md).

## Install

From source (Rust 1.88+):

```sh
cargo install --git https://github.com/code-with-rashid/oxgraft oxgraft
```

Prebuilt binaries are attached to GitHub releases once a `v*` tag is pushed
(see `.github/workflows/release.yml`).

## Pick a model

Model strings are `provider/model`. Credentials come from environment variables.

| Provider | Example | Key |
|---|---|---|
| Anthropic | `anthropic/claude-opus-5-5` (default when the key is set) | `ANTHROPIC_API_KEY` |
| Claude on Amazon Bedrock | `bedrock/us.anthropic.claude-sonnet-4-5-20250929-v1:0` | `AWS_ACCESS_KEY_ID` + `AWS_SECRET_ACCESS_KEY`, `AWS_BEARER_TOKEN_BEDROCK`, or a profile in `~/.aws/credentials`; `AWS_REGION` |
| Claude on Google Vertex AI | `vertex/claude-sonnet-4-5@20250929` | `ANTHROPIC_VERTEX_PROJECT_ID`, `CLOUD_ML_REGION`; token from `GOOGLE_OAUTH_ACCESS_TOKEN`, Application Default Credentials or `gcloud` |
| OpenAI | `openai/<model>` | `OPENAI_API_KEY` |
| OpenRouter | `openrouter/<vendor>/<model>` | `OPENROUTER_API_KEY` |
| DeepSeek, Groq, Gemini, xAI, Mistral | `deepseek/<model>`, `groq/<model>`, … | `<PROVIDER>_API_KEY` |
| Ollama / LM Studio (local) | `ollama/<model>`, `lmstudio/<model>` | none |
| Any OpenAI-compatible server | `compatible/<model>` + `OXGRAFT_COMPATIBLE_BASE_URL` | `OXGRAFT_COMPATIBLE_API_KEY` (optional) |

`oxgraft models` prints the full table, including base-URL override variables.

Short names work for Anthropic's current models: `--model opus`, `sonnet`,
`haiku` or `fable` (see `oxgraft models`).

### Claude on Amazon Bedrock

`--model bedrock/<model id>` (or `bedrock:<model id>`) sends requests to
Bedrock Runtime in your AWS account. The model id is whatever Bedrock calls
the model: a model id such as `anthropic.claude-opus-4-6-v1`, a cross-region
inference profile such as `us.anthropic.claude-sonnet-4-5-20250929-v1:0` or
`global.anthropic.…`, or an inference profile ARN. Enable the model in the
Bedrock console first.

```sh
export AWS_REGION=us-east-1
export AWS_ACCESS_KEY_ID=… AWS_SECRET_ACCESS_KEY=…   # plus AWS_SESSION_TOKEN for temporary credentials
oxgraft run --model bedrock/us.anthropic.claude-sonnet-4-5-20250929-v1:0 "…"
```

- Credentials: a Bedrock API key in `AWS_BEARER_TOKEN_BEDROCK` wins when set,
  then the access key pair (and session token) in the environment. With
  neither, Oxgraft reads the static keys (`aws_access_key_id`,
  `aws_secret_access_key`, `aws_session_token` or the legacy
  `aws_security_token`) of profile `AWS_PROFILE` (or
  `default`) from `~/.aws/credentials` (`AWS_SHARED_CREDENTIALS_FILE`), then
  `~/.aws/config` (`AWS_CONFIG_FILE`, where the profile is
  `[profile NAME]`); the keys all come from the credentials file when it has
  them for the profile, else from the config file. Oxgraft
  signs requests itself (SigV4, no AWS SDK). SSO (`sso_*`),
  `credential_process`, assumed roles (`role_arn`), web identity and instance
  roles are not read: a profile that uses them is an error naming the setting,
  even when it also has keys the AWS tools would not use (`credential_process`
  is never run; beside keys in the credentials file it is ignored, as the AWS
  tools do). Export the current credentials first:
  `eval "$(aws configure export-credentials --profile NAME --format env)"`.
  `AWS_DEFAULT_PROFILE` names the profile when `AWS_PROFILE` is unset (both
  set to different profiles is an error). A named profile that is in neither
  file is an error.
- The region is `AWS_REGION`, else `AWS_DEFAULT_REGION`, else the profile's
  `region` in the config file. A gateway or VPC
  endpoint goes in `ANTHROPIC_BEDROCK_BASE_URL` (or
  `AWS_ENDPOINT_URL_BEDROCK_RUNTIME`).
- Streaming, tools, images, prompt caching and adaptive thinking work as with
  `anthropic/`, for the models Bedrock offers them on. Thinking and effort
  follow the Claude model named inside the id; an application inference
  profile ARN hides the model, so neither is sent and images are refused.
- Throttling (429) and service errors (5xx) are retried; a bad signature or
  expired token (403) is not, and the error says what to check. The secret key,
  session token and Bedrock API key are masked in tool output, including keys
  read from the AWS files.

### Claude on Google Vertex AI

`--model vertex/<model id>` (or `vertex:<model id>`) sends requests to
Vertex AI in your Google Cloud project. The model id is the one Model Garden
shows, such as `claude-sonnet-4-5@20250929`; enable the model in Model Garden
and the Vertex AI API in the project first.

```sh
export ANTHROPIC_VERTEX_PROJECT_ID=my-project
export CLOUD_ML_REGION=global          # or a region that offers the model, e.g. us-east5
gcloud auth login                      # once; Oxgraft runs `gcloud auth print-access-token`
oxgraft run --model vertex/claude-sonnet-4-5@20250929 "…"
```

- The access token comes from `GOOGLE_OAUTH_ACCESS_TOKEN` (or
  `VERTEX_ACCESS_TOKEN`) when set. Otherwise Oxgraft uses Application Default
  Credentials of type `authorized_user` (what
  `gcloud auth application-default login` writes): the file named by
  `GOOGLE_APPLICATION_CREDENTIALS`, else gcloud's well-known file
  (`$CLOUDSDK_CONFIG/application_default_credentials.json`, else
  `~/.config/gcloud/application_default_credentials.json`, or
  `%APPDATA%\gcloud\application_default_credentials.json` on Windows). It
  exchanges the refresh token at `https://oauth2.googleapis.com/token` at the
  first request and keeps the access token until five minutes before it
  expires (an `expires_in` over an hour counts as an hour). Otherwise it runs `gcloud auth print-access-token` at the first
  request (30 s timeout) and keeps the token for 45 minutes. A fetched token
  is fetched again once if Vertex answers 401.
- Service-account key files and other credential types (workload identity
  federation, impersonation) are not read: if `GOOGLE_APPLICATION_CREDENTIALS`
  names one, or a file that is missing or not valid JSON, Oxgraft stops with
  an error rather than trying another identity. Activate a service account in
  gcloud (`gcloud auth activate-service-account`) and unset the variable, or
  pass a token in `GOOGLE_OAUTH_ACCESS_TOKEN`. A well-known file of another
  type, or one that is malformed, is skipped and gcloud is used.
- A well-known application-default credentials file wins over gcloud's
  logged-in account: a stale file left by
  `gcloud auth application-default login` for another account makes Oxgraft
  act as that account. Run `gcloud auth application-default revoke` (or
  login again) when you switch accounts.
- The project is `ANTHROPIC_VERTEX_PROJECT_ID` (or `GOOGLE_CLOUD_PROJECT`);
  the region `CLOUD_ML_REGION` is required. A proxy or private endpoint goes
  in `ANTHROPIC_VERTEX_BASE_URL`.
- Streaming, tools, images, prompt caching and adaptive thinking work as with
  `anthropic/`, for the models Vertex offers them on.
- Quota errors (429) are retried after the delay Google gives; permission
  errors (403) and unknown models (404) are not, and the error says what to
  check. Tokens are masked in tool output, including fetched ones and the refresh
  token and client secret of an Application Default Credentials file.

### Gateway tokens from a helper command

Company gateways (LiteLLM, Portkey, an internal proxy) often want a
short-lived token from an SSO tool. Instead of exporting it by hand and
restarting when it expires, name a helper in your **user** config
(trial, GRAFT-0214; off unless set):

```toml
# ~/.config/oxgraft/config.toml
[provider]
headers_command = ["/usr/local/bin/gateway-token", "--audience", "llm"]
headers_providers = ["anthropic"]   # required: only these providers get the headers
headers_ttl_secs = 300              # default; 0 runs the helper for every request
```

```sh
export ANTHROPIC_BASE_URL=https://llm-gateway.example.internal
oxgraft run --model anthropic/claude-sonnet-5-5 "…"   # no ANTHROPIC_API_KEY needed
```

- The helper prints one header per line, `Name: value`
  (`Authorization: Bearer eyJ…`, `x-api-key: …`, `X-Team: infra`). Its
  headers replace Oxgraft's own of the same name, so a listed provider needs
  no key in the environment. Providers not in `headers_providers` never see
  them, including fallback and subagent models.
- It runs without a shell: the list is the program and its arguments. For a
  pipeline write `["sh", "-c", "sso-cli token | jq -r '\"Authorization: Bearer \" + .token'"]`.
  The program is an absolute path, `~/…`, or a name on an absolute `PATH`
  directory; never one inside the workspace or the current directory. It
  starts in your home directory with no input; its stderr is discarded.
- It runs before the first request, again after `headers_ttl_secs`, and
  again once when the server answers 401 or 403 (the request is then
  repeated once). A session outlives its token without a restart.
- Fail closed: if the helper can't start, exits non-zero, takes more than
  30 s (it is stopped) or prints anything else than header lines, the request
  fails with an error naming the program, and nothing is sent. Errors never
  quote its output: run it yourself to see what it printed.
- Values are never shown in events, errors, `oxgraft config` or
  `oxgraft doctor` (which names the program but does not run it), and are
  masked in tool output like keys from the environment.
- Only your user config can set it. A workspace `.oxgraft/config.toml` that
  does, trusted or not, is ignored with a warning: the helper runs before
  anything else and prints a secret.
- `anthropic` and the OpenAI-compatible presets (`openai`, `openrouter`,
  `compatible`, …) can take the headers. `bedrock` and `vertex` can't (they
  sign their requests or fetch their own token): naming them is an error.

### Local models (Ollama, LM Studio)

- Start Ollama with a bigger context, or it silently drops the start of long
  prompts (Oxgraft's instructions and tool list come first):
  `OLLAMA_CONTEXT_LENGTH=32768 ollama serve`.
- Use a model that supports tool calling; `oxgraft doctor --live` checks.
- For local providers Oxgraft assumes a 32k window and compacts the context
  before it fills up; set `context_window` if your server uses another size.

## Run

```sh
oxgraft doctor --live                     # check setup, then send two tiny requests (reply + tool call)
oxgraft                                   # interactive chat (prompts before edits and commands)
oxgraft run "fix the failing test"        # one task, then exit
oxgraft run "explain @src/main.rs"        # @path attaches a file from the workspace
oxgraft run -i shot.png "why is the button cut off?"   # attach an image (see "Attach images" below)
oxgraft run --json --yes "…"              # headless: JSONL events on stdout, approve `ask` actions (not risky shell commands; `--yes-risky`)
oxgraft run -q "summarise CHANGELOG.md" > summary.txt   # only the final answer
oxgraft run -q --output-schema schema.json "…"   # final answer is JSON matching the schema
oxgraft run --resume last "now add docs"  # continue the latest session
oxgraft run --fork last@4 "try it another way"  # new session from the first 4 messages of another
oxgraft run --until "cargo test" "fix the failing test"  # not done until the check passes (trusted workspaces only)
oxgraft run --rubric done.md "add the --verbose flag"   # a grader model checks the diff and answer against done.md
oxgraft run --worktree "try the refactor"   # on a new branch in .oxgraft/worktrees/, checkout untouched
oxgraft worktree list                     # worktrees kept by writing subagents (writing_subagents = true), with their changes
oxgraft worktree apply ID                 # apply one's changes to the workspace (all or nothing), then remove it
oxgraft worktree discard ID               # remove one and its branch, unapplied
oxgraft sessions                          # list saved sessions
oxgraft export -o run.md                  # the latest session as a Markdown transcript
oxgraft prune --keep 20                   # delete older sessions and their undo backups
oxgraft stats                             # sessions and tokens per model in this workspace
oxgraft approvals suggest                 # allow rules for commands you keep approving by hand (prints TOML, changes nothing)
oxgraft undo                              # restore files changed by the latest session
oxgraft checkpoints                       # workspace snapshots of the latest session, one per changing turn
oxgraft restore 2                         # put the workspace back to checkpoint 2 (undoable)
oxgraft restore 2 --only-agent            # trial: only the paths the agent's turns changed since then; your own edits stay (--force for paths you both changed)
oxgraft diff                              # everything the latest session changed, as a patch
oxgraft config                            # settings in effect here, after every layer
oxgraft --profile sandboxed run "…"       # shell commands confined to the workspace, offline
oxgraft --mode read-only run "explain the auth flow"   # no edits or commands at all
oxgraft run --plan "migrate to the new API"     # read-only; ends with a plan. Then: oxgraft run --resume last --mode suggest "go ahead"
oxgraft --mode auto-edit                  # edits without asking; commands still ask
oxgraft --mode full-auto run "…"          # edits and commands without asking (risky ones still ask); warns without an OS sandbox
oxgraft run --allow-tool 'bash:cargo *' --deny-tool web_fetch "…"   # per-run permissions
```

In chat: `"""` starts and ends a multi-line message; `!command` (run it yourself; the output goes with your next message), `/compact`, `/diff`, `/commit`, `/init`, `/mode X`, `/model M`, `/checkpoints`, `/restore N`, `/undo`, `/cost`, `/clear`, `/sessions`, `/resume ID`, `/export`,
`/help`, `/exit`. Ctrl-C interrupts the current run (and any running command);
press it again to quit. While the model thinks, a terminal shows one live line on stderr
(`thinking… 12s · Ctrl-C to interrupt`), erased before any output or approval prompt; it never
appears when output is piped or with `--json`, `TERM=dumb` hides it, `NO_COLOR` makes it plain,
and `thinking_indicator = false` turns it off. With messages piped into
chat, each line is a message and actions that need approval are declined
unless you pass `--yes` (see [Headless runs](headless.md)).

The questions risky commands get (the risk rails) are best-effort, not a
containment guarantee (ADR 0020). When shell commands run with nobody
approving each one (`--yes`, `--yes-risky`, `full-auto`, an allow rule for
`bash`, or an `allow_all` profile such as `ci`), use `--profile sandboxed`,
or a container with a profile that sets `outer_sandbox = true` (as `ci`
does); otherwise the run warns at start. See
[Unattended runs need a sandbox](concepts/safety.md#unattended-runs-need-a-sandbox).

Exit codes: `0` done, `1` provider or internal failure, `2` usage/config error,
`3` stopped by a guard (max turns, token budget, refusal, interrupt).

### Attach images

Give the model a screenshot or diagram with `--image` (`-i`, repeat it for
more), or mention an image file with `@` in a task or chat message:

```sh
oxgraft run -i docs/shot.png "the header overlaps the menu; fix the CSS"
oxgraft run -i before.png -i after.png "what changed between these?"
oxgraft                                   # then: what does the error in @crash.webp mean?
```

- Formats: PNG, JPEG, GIF and WebP, at most 3.75 MiB each (5 MiB once
  base64-encoded, the per-image limit the APIs measure) and 8000 px on a side,
  and 20 per message (`--image` and `@` mentions together). The format is read from the file's
  contents, so a text file named `x.png` is refused.
- At most 20 MiB of images go in one request, counting every image still in
  the conversation (each request sends the whole history again; Anthropic
  refuses requests over 32 MB). `--image` files over that are refused before
  anything is sent; an `@` mention past either cap prints a warning and is
  skipped. In chat, `/compact` or `/clear` drops earlier images.
- Paths are relative to the workspace (absolute paths must be inside it) and
  follow the same approval rules as the `read` tool: a path you deny reading,
  such as `.env` under the default rules, can't be attached.
- `run --image` refuses a bad path before anything is sent (exit code `2`).
  An `@` mention of a missing file is left as text; one that exists but is
  refused prints a warning and is not attached.
- Images need a model that takes them: Claude models, and OpenAI-compatible
  vision models (OpenAI, OpenRouter, Gemini, xAI, Mistral, Ollama or LM
  Studio with a vision model). DeepSeek and the mock with `"images": false`
  refuse them, and the run fails (exit code `1`) with an error naming the
  model; images are never dropped silently. A text-only model behind an
  OpenAI-compatible server answers with its own error.
- Images are saved with the session (it grows by about 1.4 times each image's
  size), so `--resume` sends them again. Resuming on a model that can't take
  them fails the same way; `/compact` replaces the history with a text summary.

**Images the model reads itself (trial).** With `read_images = true` in your
config, the `read` tool returns PNG, JPEG, GIF and WebP files as images, so the
model can open a screenshot, diagram or mockup it finds in the workspace
without you attaching it. Off by default: `read` then refuses image files as
binary, as before; other files read the same either way.

- The same rules as attached images: workspace files only, the `read`
  approval rules, the format told by the file's contents, at most 3.75 MiB
  and 8000 px a side per image, 20 per message, and 20 MiB of images per
  request counting every image still in the conversation (images the model
  read are sent again each turn too). A request carries at most 100 images,
  and once it holds more than 20 each must be at most 2000 px a side (the
  API's many-image limit): a read past either becomes a note, and older
  images that would break a request are named in text in it instead of sent
  (the session keeps them).
- An image that can't be shown never fails the run: the model gets a line in
  the tool result naming its type, size and why (`[image not attached
  (image/png, 81234 bytes): mock/m does not accept image input]`), for a
  model without image support, past a cap, or with `read_images` off. One
  that is shown gets `[image attached: image/png, 81234 bytes]`.
- Claude models get the image inside the tool result. OpenAI-compatible
  servers can't put images in tool messages, so the image follows them in a
  user message labelled with the tool call's id.
- Read images are saved with the session and resumed with it. After `/model`
  switches to a model without image support, they are named in text instead
  (the session keeps them); `/compact` summaries name them too. Old tool
  results that context pruning shortens drop their images as well.

### Headless events (`--json`)

One JSON object per line (protocol version 1). The event list, a sequence
diagram, exit codes and scripting recipes are in [Headless runs](headless.md).

## Configure

How the layers combine and what an untrusted workspace may set:
[Configuration](concepts/configuration.md).


`~/.config/oxgraft/config.toml` (Windows: `%APPDATA%\oxgraft\config.toml`), or
`.oxgraft/config.toml` in a workspace. Flags and `OXGRAFT_*` env vars override files.

```toml
model = "anthropic/claude-opus-5-5"
profile = "auto"               # auto (by model family), default, baseline, ci, tolerant, codex-like, sandboxed, fewer-prompts, git-rails, lean-context, trace-compaction, summary-fallback, hashline, minimal, or a path
effort = "high"                # Anthropic effort: low, medium, high, xhigh, max, none
thinking = true                # adaptive thinking on Anthropic models that support it
bell = true                    # ring the terminal bell when a task of 30 s or more finishes
thinking_indicator = true      # live "thinking… 12s · Ctrl-C to interrupt" line on a terminal
subagent_model = "haiku"      # cheaper model for the read-only `task` subagent
max_turns = 50
max_tokens = 16000             # per response
max_session_tokens = 2000000   # stop a run above this many tokens
wrap_up_on_limit = false       # trial: when max_turns or max_session_tokens stops a run, ask once (no tools) for a short wrap-up answer; still exits 3
turn_meter = false             # trial: after each turn's tool results the model sees one line: "[meter] turn 3 of 50 | context 48,210 / 200,000 tokens (24%) | total in … (cached …) out … | budget … | $0.42 | 2.1 min elapsed"
price = { input = 3.0, output = 15.0, cached_input = 0.3 }   # USD per million tokens; only used for the meter's cost (left out when unset)
context_window = 200000        # compaction at 80%; 0 disables
verify_prompt = false          # trial: without a verify_command, ask the model to check its work by running it, from a clean state
report_changed_files = false   # trial: after a bash command or post_tool hook, name the files you read that it changed on disk (read them again before editing)
argument_repair = false        # trial: repair unambiguous tool-argument slips (a JSON string for an array, "5" for an integer, `cmd` for `command`, `file_path` for `path`) instead of asking the model again; the result starts with a note naming each repair
grep_symbols = false           # trial: grep puts `@@ in fn parse_header` (the enclosing function, class or impl; best effort) before hits in source files
parallel_reads = false         # trial: run consecutive read/ls/glob/grep/map calls of one reply concurrently (up to 8) when none needs an approval prompt; results stay in call order
compact_at = 0                 # trial: also compact once a request reaches this many tokens (e.g. 400000 on 1M-token models); 0 = off
recall = false                 # trial: archive what compaction replaces (.oxgraft/sessions/<id>.archive.jsonl) and give the model a `recall` tool to search it
compaction_file_lists = false  # trial: after each compaction, list the files modified (shell changes included, with checkpoints) and read so far, newest first, capped
instructions = "Use British English. Prefer small commits."   # added to the system prompt (also --append-system-prompt)
verify_command = "auto"       # or a command; after edits, failures go back to the model (trusted workspaces only, even from this file)
verify_gate = 3                # trial, off by default: after 3 file changes with no test or build run, refuse more until one runs
stale_results_stop = 12        # trial, off by default: after 8 tool results in a row that repeat ones already seen this run, warn the model; at 12, stop (exit 3)
finish_checklist = false       # trial: true, or a checklist file (<= 4 KiB); once per message, a run that changed files is asked to check its work before finishing (see "How Oxgraft works")
stream = true                  # show replies as they are written (OXGRAFT_STREAM=0 to turn off)
                                 # a stalled stream is retried once; OXGRAFT_STREAM_MAX_SECS (default 1800) caps a stream's total time
checkpoints = true             # snapshot the workspace after changing turns (private git repo in your data dir; OXGRAFT_DATA_DIR overrides); an untrusted workspace can't turn it off
pin_system_prompt = false      # trial: keep a session's system prompt byte-stable (prompt cache); AGENTS.md edits arrive as a diff with your next message
defer_mcp_tools = false        # trial: MCP tool schemas stay out of requests until the model finds them with `tool_search` (saves context with big MCP servers)
defer_mcp_tools_eager_bytes = 8192  # trial: with defer_mcp_tools, a catalog of at most 10 MCP tools and this many schema bytes is sent whole (no `tool_search`) until the catalog outgrows that (then it defers for the rest of the session); 0 always defers
read_images = false            # trial: `read` returns PNG/JPEG/GIF/WebP files as images the model sees (see "Attach images")
memory = false                 # trial: the model may propose short notes for later sessions; you approve each one (see "Memory")
memory_scope = "workspace"     # where notes are kept: "workspace" (one list per workspace) or "global"
diagnostics_after_edit = false # trial: after edit/write, append the file's errors from your [lsp_servers] (see "Errors after each edit")
diagnostics_after_edit_ms = 2000  # how long an edit waits for them (100-10000)
sandbox_network = []           # hosts sandboxed commands may reach over HTTP(S) through Oxgraft's proxy, e.g.
                               # ["crates.io", "static.crates.io", "index.crates.io", "*.npmjs.org"]; exact names or
                               # "*." + name (subdomains only), optionally ":port" for HTTPS on a port other than 443;
                               # empty = no network in the sandbox. User config, or a
                               # trusted workspace (adds to yours); see "The OS sandbox" in Safety
writing_subagents = false      # trial: `task` may start subagents that edit and run commands in their own git worktree; needs an OS sandbox profile, e.g. `sandboxed` (see docs/concepts/subagents.md)
scratchpad = false             # trial (user config or trusted workspace): each session gets a private scratch directory outside the workspace (<data dir>/scratchpad/<session>-<hash>) for throwaway scripts and notes, named in the system prompt, writable by sandboxed bash commands, shared with writing subagents, listed after compaction; removed with the session or after 30 days unused
sandbox_hide_credentials = false  # trial: sandboxed commands can't read ~/.ssh, ~/.aws, ~/.gnupg and other credential stores, or workspace .env / .env.* files (templates such as .env.example stay readable); any config may turn it on, only yours or a trusted workspace off (see "Hiding credentials" in docs/concepts/safety.md)
stop_leftovers = false         # trial (user config or trusted workspace; Unix): when `chat` ends, stop what the model's foreground commands left running in their process group (`server &`, `nohup … &`); the result names them; `setsid` and daemons escape; `run` keeps them running
unattended_requires_sandbox = false  # refuse shell commands in runs where nobody approves each one (`--yes`, `full-auto`, `bash` allow rules, `allow_all`) unless the profile's OS sandbox confines them or it sets `outer_sandbox = true`; false only warns (a later release refuses by default); any config may turn it on, only yours or a trusted workspace off
git_rails_protected_push = false  # trial, with the `git-rails` profile: also ask before any push that names main, master or release/* (force pushes and deletes always ask there); any config may turn it on, only yours or a trusted workspace off

# User config only: workspaces whose own hooks and MCP servers may run.
trusted_workspaces = ["/home/me/code/my-repo"]

[provider]
fallback = []                  # trial: models to try in order when the configured one is rate limited,
                               # overloaded, failing (5xx), out of quota or its key is refused, e.g.
                               # ["bedrock/us.anthropic.claude-opus-4-6-v1", "openai/gpt-5"]; the failed model
                               # rests (rate limit 60 s or Retry-After, quota until 00:00 UTC, refused key 6 h
                               # for every model on that key). Never after the configured model's refusal, 400 or
                               # context overflow. Empty = fail as before. User config or trusted workspaces only.
                               # Tokens, cost and the context window are counted as the configured model's
# headers_command = ["/usr/local/bin/gateway-token"]  # trial, user config only: a program and its arguments (no
                               # shell) printing `Name: value` header lines for gateway tokens; see "Gateway tokens
                               # from a helper command". Fails closed: no request without its headers
# headers_providers = ["anthropic"]  # required with headers_command: the only providers that get the headers
# headers_ttl_secs = 300       # reuse the headers this long (0: every request); a 401/403 re-runs it once

[[hooks]]
event = "post_tool"            # pre_tool | post_tool | session_start | session_end | user_prompt | stop
tools = ["edit", "write"]      # empty = all tools
command = "cargo fmt --all"    # exit 2 = feedback (post_tool, stop) or block (pre_tool, user_prompt);
                               # session_start / user_prompt stdout is added to the task; a pre_tool hook can
                               # also ask you to approve the call (see "Hooks")
# cwd = "workspace"            # user config only: start in the workspace even when it is untrusted (your risk)

[mcp_servers.github]
command = "github-mcp-server"
args = ["stdio"]
env = { GITHUB_TOKEN = "…" }
env_vars = ["GH_HOST"]             # passed through from your environment
# cwd = "workspace"                # user config only: start in an untrusted workspace too (your risk); without it a
#                                  # server there starts in a private empty dir and one given `.` is refused

[mcp_servers.remote]               # Streamable HTTP server
url = "https://mcp.example.com/mcp"
headers = { Authorization = "Bearer ${EXAMPLE_TOKEN}" }   # ${VAR} reads the environment
```

A stdio MCP server starts with a clean environment: only `HOME`, `LOGNAME`,
`PATH`, `SHELL`, `USER`, `LANG`, `LC_ALL`, `LC_CTYPE`, `TERM`, `TMPDIR` and `TZ`
(plus `SYSTEMROOT`, `WINDIR`, `COMSPEC`, `PATHEXT`, `APPDATA`, `LOCALAPPDATA`,
`USERPROFILE`, `TEMP`, `TMP`, `PROGRAMDATA` and `PROGRAMFILES` on Windows) come
from your environment, then the variables named in `env_vars`, then `env`. Your
provider API keys are never passed on unless you list them.

A stdio server's output lines that aren't valid UTF-8 are skipped; if the
server stops answering altogether (it exits or closes its output), its tool
calls fail at once rather than waiting for a timeout. Replies from an HTTP
server, including server-sent events, are read up to 64 MiB.

A project `.mcp.json` (`{"mcpServers": {...}}`, the Claude Code format) is read
only for trusted workspaces. The same goes for a workspace's `model`,
`profile`, `verify_command`, hooks, rules and its own `profiles/*.toml`: a
cloned repository can't change which model you talk to or what runs without
asking until you add it to `trusted_workspaces`. If those files change after
you trusted the workspace (a `git pull` adds a hook), it is untrusted again
until you review the change and run `oxgraft trust`.

Your own `verify_command`, `--until` and `[lsp_servers]` also need a trusted
workspace, because they run or analyse the project's code with no approval
(tests, build scripts, proc macros): in an untrusted one `verify_command` is
not run, no language server starts and `--until` is refused (exit 2), each
with a message that says how to trust the workspace.

### Hooks

A hook runs a command at a point in the session, in the workspace (in an
untrusted workspace, your own hooks start in a private empty directory
instead unless they set `cwd = "workspace"`; see
[configuration](concepts/configuration.md)), with `OXGRAFT_WORKSPACE`,
`OXGRAFT_HOOK_EVENT`, `OXGRAFT_TOOL` and `OXGRAFT_TOOL_INPUT` (the call as
JSON) set; `post_tool` hooks also get `OXGRAFT_TOOL_OUTPUT`. `session_start`
and `user_prompt` hooks get your message in `OXGRAFT_PROMPT` instead of
`OXGRAFT_TOOL_INPUT`, and `stop` hooks the final answer in
`OXGRAFT_FINAL_MESSAGE`. A value over 64 KiB (16 KiB on Windows) is cut, and
then the same name with `_FILE` added (`OXGRAFT_TOOL_INPUT_FILE`,
`OXGRAFT_TOOL_OUTPUT_FILE`, `OXGRAFT_PROMPT_FILE`,
`OXGRAFT_FINAL_MESSAGE_FILE`) names a temporary file with the whole text,
removed when the hook ends: a hook that checks content should read the file
when it is set. A `pre_tool` hook
decides whether a call goes ahead:

| The hook… | The call |
|---|---|
| exits 0 (prints nothing, or no decision; `"decision": null` is no decision) | goes on to the approval rules as usual |
| exits 2 | is blocked; stderr is the reason the model sees |
| fails (other exit code, timeout, can't start) | is blocked (fail closed) |
| exits 0 printing `{"decision": "ask", "reason": "…"}` | goes to you at the approval prompt |
| exits 0 printing `{"decision": "deny", "reason": "…"}` | is blocked, like exit 2 |

The JSON may also use the Claude Code shape, `{"hookSpecificOutput":
{"permissionDecision": "ask", "permissionDecisionReason": "…"}}` (given both,
the stricter decides); `allow` changes nothing, and an unknown decision
blocks. Print only the JSON object on stdout (logs go to stderr): a decision
with other text around it blocks the call, and so does a background process
still holding the hook's output open when its timeout runs out
(`cmd >/dev/null 2>&1 &` avoids that). An `ask` reaches the prompt
in every mode, `auto-edit` and `full-auto` included, past allow rules and
earlier "always" answers; the prompt shows the hook's reason and offers no
"always". Only a person can approve it: `--yes`, `--yes-risky` and headless
runs deny it with the reason (`approval_requested` carries `asked_by:
"hook"`), as do read-only subagents; a writing subagent's question comes to
you. A deny rule, or another hook that blocks, still wins.

Unlike Claude Code, where only exit 2 blocks, a `pre_tool` hook that fails
in any way blocks the call. Hooks run for every tool the model calls,
`task`, `tool_search` and `recall` included, and `--deny-tool task` (or a
deny rule naming one of these) removes that tool.

Hooks run outside any sandbox, so Oxgraft protects the files they run. When
the session starts it reads each hook command as the shell would (quotes,
`$OXGRAFT_WORKSPACE` and other variables, a leading `cd`, wrappers such as
`timeout 10` or `env -i`, interpreter options such as `bash -o pipefail` or
`python3 -W ignore`, `sh -c '…'`, `sh < file`) and records the content of
each file it runs (the program when it is a path, such as
`./scripts/lint.sh`; the script an interpreter runs, such as
`sh "$OXGRAFT_WORKSPACE/hook.sh"` or `python3 tools/check.py`; a bare
program wherever `PATH` could find it) that lies in the workspace, the
temporary directory or a sandbox's writable path, or that a link in one of
them leads to (`tools -> ../shared` in the workspace pins
`./tools/lint.sh`). `trap`, `find -exec`, `function` bodies, `watch`,
`flock`, `script -c`, `awk -f` and variables such as `BASH_ENV=./rc` and
`LD_PRELOAD` are read too. If the agent (or anyone)
changes, adds or removes that file later, the hook is not run: a `pre_tool`
hook then blocks the call, and other hooks are skipped, each with a warning
naming the file. Start Oxgraft again to run the new version. Only what the
command names is covered: what a program reads by itself (a `Makefile`,
`package.json`, a script another script sources) is not, so keep such
hooks to programs outside the workspace or use a sandboxed profile.

When part of a command can't be read for sure (a `$(…)`, `$1`, a glob, a
variable set by `read`, a script piped from `echo` or a here-document, a
`<(…)`, `NODE_OPTIONS`), Oxgraft names the hook at start. If the workspace
is untrusted or commands run in an OS sandbox (strict mode), that hook is
not run at all.

Strict mode works from an allowlist: a hook runs only if Oxgraft models
every construct in it. Anything else is refused, with a warning that names
the hook, even when it looks harmless. Oxgraft models these constructs:

- Plain commands, pipelines, `&&`/`||`/`;`, `if`/`while`/`for`/`case`, and
  subshells. A variable assigned in only one branch, a loop body, a
  pipeline or the background may or may not be set afterwards, so it
  becomes unknown; a `PATH` changed (or `unset`) that way is looked up both
  ways.
- Quotes and literal paths.
- Variables Oxgraft can follow, including when they are word-split and
  globbed unquoted. Changing `IFS` makes a variable unknown.
- `cd`, wrappers (`timeout`, `env`, `nice`, `xargs` …, each looked up on
  `PATH` like any program), and interpreters given a script file.
- `time` and `time -p` before a command, which bash reads as a reserved
  word: the command after it is read as if `time` were not there (`time
  make lint`, `time { …; }`). A quoted `"time"`, `\time` or `command time`
  is the `time` program, a wrapper.
- `coproc` with a simple command, `{ …; }` or `( … )`, read as a subshell:
  what it sets and where it changes to stay inside it.
- Known formatters, linters and runners (`npx`, `pnpm`, `uv run`, `bunx` …).
  For a runner, only the first plain word after it and its options is
  treated as the program.
- `git` with read-only `-c` keys and its common built-in subcommands
  (`diff`, `status`, `add`, `commit`, `stash`, `rev-parse`, `log`, `fetch`,
  `push` …), run at the top of the workspace, and `git config` reading a
  key (`git config user.email`, `git config --get core.hooksPath`).
- Arithmetic on numbers and numeric variables.

These constructs are refused:

- Aliases, functions, `trap`, `eval`, and brace expansion.
- Arrays, and `read`, `mapfile`, `printf -v` or `declare` that set
  something later used.
- Assignments inside `${…}`.
- Arithmetic or `[[ -v` on text.
- Prompt expansion (`${x@P}`, `PS4`), `hash -p` and `enable -f`.
- `shopt` and `set` options other than the common safe ones.
- Options that make a program run code it is given (`rg --pre`,
  `git -c core.pager=…`, `awk 'BEGIN{system(…)}'`, `sed 'e …'`,
  `eslint --rulesdir`).
- An agent-controlled `OXGRAFT_*` value handed to a program Oxgraft
  doesn't know.
- A directory given to an interpreter as its script, or to a program
  Oxgraft doesn't know (`run-parts ./hooks`, `go run ./cmd`, `npx ./pkg`,
  `make -C sub`, and `.`, `..` or `./...` too: `go run .`, `npx .`); test
  runners that only collect tests from it (`pytest tests/`, `go test
  ./...`, `jest`, `vitest`, `mocha`) are fine, but not a runner's own
  options before them (`npx -p ./pkg jest`, `uv run --directory ./x
  pytest`). Go analyzers given packages are fine too (`golangci-lint run
  ./...`, `staticcheck ./...`, `govulncheck ./...`), though
  `golangci-lint` reads its configuration from the workspace and a custom
  linter plugin it names is not pinned; `go run ./...` and `go generate
  ./...` are refused, and so is `make -C sub lint` (the `Makefile` then
  comes from `sub`). Package and spec names are not paths: `pnpm --filter web`,
  `pnpm -F web`, `turbo --filter web`, `npm -w web`, `cargo test -p api`
  and `cypress run --spec e2e` run. Options that move where scripts come
  from (`npm --prefix web`, `yarn --cwd web`, `pnpm --dir web`) are refused
  when they name a workspace directory.
- `HOME`, `XDG_CONFIG_HOME` or another `XDG_*` variable set by the hook
  to anything but the value it inherits: git, Python and others read
  their configuration and start-up code there.
- An assignment or an option other than `-p` after `time` (`time HOME=.
  git status`, `time -f %e make`): bash makes the assignment in the shell
  and runs the command, while dash runs a `time` program that reads them
  as a program's name or its own options.
- A bare program after `.` or `source`, which may have changed `PATH`:
  `. .venv/bin/activate && pytest` is refused, since a virtualenv's
  `activate` puts its `bin`, which the agent can write, first. Call the
  program by its path (`.venv/bin/pytest` still runs agent-writable code,
  so prefer a script file or a trusted workspace), or set `PATH` again
  after the `.`.
- Variables that make an interpreter load code from a directory or a
  module they name, set to anything but empty, `.` included:
  `PYTHONPATH`, `PYTHONUSERBASE` (Python imports `usercustomize.py` below
  it), `PYTHONPLATLIBDIR`, `PYTHONBREAKPOINT`, `NODE_OPTIONS`,
  `NODE_PATH`, `PERL5OPT`, `PERL5LIB`, `PERL5DB`, `RUBYOPT`, `RUBYLIB`,
  `GEM_PATH`, `GEM_HOME`, `LUA_PATH`, `LUA_CPATH`, `LUA_INIT` (and their
  versioned names), `CLASSPATH`, `R_PROFILE_USER`, `R_LIBS`, `PHPRC`,
  `JULIA_LOAD_PATH`, `ERL_LIBS`, `GIT_EXEC_PATH` and the like.
- `coproc` with another compound command (`coproc while …`).
- `xargs -I {}` (or `-i`, `--replace`) where `{}` names the program, a
  script or code, or is given to a program Oxgraft doesn't know.
- `git` subcommands outside the common built-in ones (`git lfs`,
  `difftool`, `submodule`, …), options that run a program (`grep -O`,
  `--upload-pack`, `--receive-pack`, `--exec`, `archive --remote`,
  `--template`, an unknown merge strategy, a `x::url` remote helper),
  `--git-dir`, `--work-tree`, `--bare`, `GIT_*` variables (other than
  author, committer and the like), `EDITOR`, `VISUAL` or `PAGER` set by the
  hook, and `git` run below the top of the workspace (`git -C sub`, `cd sub
  && git …`), where a `.git` the agent makes would be used. git takes any
  unique prefix of a long option (`--upload=./x`, `--conf=…`) and short
  options in a cluster (`clone -qnu./x`), so these count too, a prefix of
  `--strategy` included (`merge --strat=x`). `git config`
  that sets a key is refused (an option after the key is its value:
  `git config core.fsmonitor ./x --get` sets it). Only the `-c` keys that
  change output or identity are allowed (`color.*`, `user.*`,
  `core.quotepath`, `core.autocrlf`, `core.pager=cat`,
  `safe.directory`, even as an unquoted `safe.directory=*`, …).
- `git` given its subcommand or options from `xargs` input (`xargs git <
  ./args`), and `git fetch`, `push`, `remote`, `config` and the other
  subcommands that take options that run a program, given any words from
  it. `ls-files -z | xargs -0 git add --` is fine.
- `git` with a `PATH` holding a directory the agent can write
  (`PATH=./bin:$PATH git commit`): git runs `gpg`, `ssh`, credential
  helpers, editors and what its configuration names (`git-lfs`) from
  `PATH`.
- `..` that climbs out of a writable directory (`sh sub/../../x.sh`).
- A program or script that comes out empty (`sh "$NOPE"`).
- Quoting that `sh` and bash read differently: `$'…'`, `$"…"`, and a `'`
  inside a double-quoted `${…}`.
- Variables the shell sets itself (`$_`, `$OLDPWD`, `$RANDOM`,
  `$BASH_REMATCH`, `$REPLY`, …), `wait -p` (or `wait` given text that
  could be `-p`; `wait $!` and `wait $pid` after `pid=$!` are fine), and
  bash's `{fd}<file`.
- A here-document line ending in `\` (unless the delimiter is quoted).
- `jobs -x`, `complete`, and a builtin named by a quoted or expanded word
  (`"eval"`, `\cd`).
- Expansions nested more than 32 deep, a `cd` that may lead to more than
  16 directories, a value longer than 64 KiB, more than 1024 variables,
  and loops whose state changes more than Oxgraft follows.

git itself still runs what the repository's protected configuration and
hooks name, and that configuration can name files the agent can edit:
husky v9's `core.hooksPath=.husky/_` runs the agent-editable
`.husky/pre-commit`, and a `filter.x.clean=./tools/clean.sh` runs that
script on `git add`. Oxgraft does not pin those files or refuse such hooks,
so in strict mode a `git` hook in a repository configured like this runs
workspace code the agent may have changed.

A bare word given to a program Oxgraft doesn't know (`mytool hook`) that
names a workspace file is refused; one that names nothing yet, or a
directory, runs, and the hook is refused later if a file appears there.
A word the command declares as what the program writes, the value of an
output option (`go build -o app`, `--output=app`, `-O`) or a `make` target
(`make tags`), may become a file while the hook runs: that file is taken as
the hook's output and checked, on later runs, to hold what the hook left.
Any other word that becomes a file while the hook runs is reported when
the hook ends, as the agent may have put it there for the program to run,
and the hook is refused while the file is there.
Option values glued on (`-s./x.sh`) and response files (`@./list`) count
as paths. After `unset PATH` a bare program is looked up in the current
directory, as the shell does, and pinned there.

To keep a hook runnable in strict mode, put its logic in a script file and
call it as `sh ./script.sh` (or `sh "$OXGRAFT_WORKSPACE/script.sh"`).
Oxgraft pins the script's content, and the script can use any shell
feature. Name files with literal paths or `$OXGRAFT_WORKSPACE`. A program
Oxgraft doesn't know that is given a workspace file (`uv run ./x.py`,
`npx ./x.js`) is not run either, since it may run that file, so call the
interpreter (`python3 ./x.py`) instead. These hooks still run:

- Formatters and linters given `.`, a directory or a glob (`cargo fmt`,
  `prettier --write .`, `ruff check src/`, `npx @biomejs/biome check .`).
- `just`, `make`, `pre-commit run`, `go vet ./...` and `tsc -p
  tsconfig.json`.
- Package scripts run through npm, pnpm, yarn, deno or bun.

On Windows, a program named by path (`./tools/lint`) also has its `.exe`,
`.com`, `.bat` and `.cmd` versions pinned.

In a trusted workspace without a sandbox, all of these hooks still run.
Those that can't be read run with the warning.

Strict mode pins the files the hook's own shell runs, not what the
programs it starts run in turn. A known gap: a program that starts
another program through a `PATH` entry the agent can write, such as
`PATH="$OXGRAFT_WORKSPACE/node_modules/.bin:$PATH" make lint` (make runs
`eslint` from `node_modules/.bin`), runs that file unpinned. Only `git` is
checked for this (a writable `PATH` makes a `git` hook unreadable).

The check and the shell opening the file are two steps, so a sandboxed
background command racing the hook could still swap the file in between.
Oxgraft checks the file again when the hook ends: if it was written,
replaced or renamed while the hook ran (even back to what it held), the
hook counts as failed with a warning that it may have run a changed file,
and a `pre_tool` hook blocks its call. That reports a swap; it doesn't stop
one. A directory above the script swapped and put back is not seen, nor
(on Linux before 6.13) a write in the same clock tick as the check.

A writing subagent's hooks start in your workspace, not in its worktree,
get your workspace in `OXGRAFT_WORKSPACE`, and see no secret-looking
environment variables (as checks don't); `session_end` hooks run once, when
the session ends, not when a subagent does.

On Linux and macOS a hook runs in its own process group: when it times out,
when you press Ctrl-C while it runs, or when a process it started still holds
its output open past its timeout, the hook and everything it started are
stopped. A background command whose output the hook redirected
(`my-server >/dev/null 2>&1 &`) keeps running after the hook exits on time,
so a `session_start` hook can start a service. On Windows the process tree is
ended only at a timeout or Ctrl-C.

```sh
#!/bin/sh
# Ask before any command that mentions production.
case "$OXGRAFT_TOOL_INPUT" in
  *prod*) echo '{"decision":"ask","reason":"this command mentions prod"}' ;;
esac
```

### Custom tools

Give the model a named, typed shortcut for a command you run often. The model
sees it as an ordinary tool with a JSON schema:

```toml
[[tools]]
name = "run_migrations"
description = "Apply database migrations"
command = "make migrate DB={db} STEPS={steps}"
timeout_secs = 300                 # optional; default and maximum as for bash (120 / 600)

[tools.params]
db = { type = "string", description = "Target database", enum = ["dev", "test"] }
steps = { type = "integer", default = 1 }   # with a default the parameter is optional
```

- Types are `string` (the default), `integer`, `number` and `boolean`. A call
  with a wrong type, a value outside `enum`, a missing parameter without a
  default or an unknown parameter is refused before anything runs. Free-text
  strings may not contain control characters or start with `-` (use an
  `enum` for flags).
- Each `{param}` is replaced by the value, shell-quoted (`'a b; c'`); plain
  values like `dev` or `src/main.rs` are left bare. Values are data, never
  code. Write placeholders unquoted, on their own: `"{x}"`, `'{x}'`,
  `` `{x}` `` and `a'b'{x}` are refused when the config loads. Other braces
  (`${HOME}`, `{}`, `'{a,b}'`) stay as they are.
- A call runs exactly like a `bash` call: same shell, sandbox, timeout,
  output cap and secret-free environment, and it is approved as **`bash` on
  the expanded command** (`make migrate DB=dev STEPS=1`). Your `bash` rules,
  `--deny-tool 'bash:make *'`, risk rails and `--yes` limits all see what will
  actually run; the prompt says `allow run_migrations: make migrate …`.
  "Always" for a custom tool covers that tool for the session (risky
  expansions are still asked every time). `--deny-tool run_migrations` (or a
  deny rule on the name) removes the tool.
- A name that clashes with a built-in tool (`bash`, `read`, …) or another
  custom tool is ignored with a warning; `oxgraft config` lists the tools
  that loaded. Custom tools are not given to the read-only `task` subagent.
- Tools in a workspace's `.oxgraft/config.toml` load only when the workspace
  is trusted, and scripts they name (`sh ./scripts/migrate.sh {db}`) are part
  of its trust fingerprint.

Placeholders are quoted into the command rather than passed as environment
variables so that the approval prompt, your rules and the risk rails judge the
exact text the shell runs: with `$db` in the command they could not see the value.

### Language-server diagnostics

With a language server in your **user** config, the model gets a
`diagnostics` tool: errors and warnings for one file, as a summary line and
then `path:line:col severity message [code]` lines (at most 100, one line each).
It is a quick check after an edit that doesn't need a full build.

```toml
[lsp_servers.rust]
command = "rust-analyzer"          # absolute path, or a name found on PATH
extensions = ["rs"]
timeout_secs = 60                   # per call, start-up and indexing included (default 30, max 120)

[lsp_servers.python]
command = "/usr/local/bin/pyright-langserver"
args = ["--stdio"]
extensions = ["py", "pyi"]
language_id = "python"              # optional; derived from the extension
env_vars = ["VIRTUAL_ENV"]          # same environment rules as MCP servers
```

- The tool appears only when a configured server handles a file type present
  in the workspace. A server starts on the first call and stays up for the
  session; the file's current text is sent each time.
- Language servers are read **only** from your user config. A workspace's
  `.oxgraft/config.toml` can't name one, trusted or not, and the program must
  live outside the workspace: relative paths, relative `PATH` entries and
  anything under the workspace (such as `node_modules/.bin`) are refused. Install
  servers globally.
- The server runs with the same confinement as shell commands: in the
  `sandboxed` profile it is inside the OS sandbox (writes only in the workspace,
  no network), because language servers run project code (build scripts, proc
  macros, plugins); where the sandbox isn't available the call fails instead of
  running unconfined. Under the sandbox, a server that needs the network (to
  fetch dependencies) or a writable cache in your home directory may fail.
- Servers start only in a trusted workspace. In an untrusted one no server
  starts (so there is no `diagnostics` tool and `diagnostics_after_edit` is
  off) and one warning says why: a language server may run the repository's
  build scripts or plugins. Add the workspace to `trusted_workspaces`, then
  run `oxgraft trust`.
- When the session ends, the server and everything it started are stopped.
- Like any tool that isn't read-only, `diagnostics` asks before each call in
  `suggest` mode; allow it with a rule (`tool = "diagnostics"`, `resource = "*"`,
  `decision = "allow"`) if you trust your servers. `oxgraft doctor` shows which
  program each server resolves to.

#### Errors after each edit (trial)

With `diagnostics_after_edit = true`, every successful `edit` or `write` of a
file one of your language servers handles is followed by that file's errors,
so the model sees a type error the moment it makes one:

```toml
diagnostics_after_edit = true
diagnostics_after_edit_ms = 2000    # how long an edit waits for them (default 2000, 100-10000)
```

```
Edited src/main.rs.

[diagnostics after edit: 1 error]
src/main.rs:12:17 error mismatched types [E0308]
```

- Only errors are added (no warnings or hints), at most 10 lines and about
  2,000 characters. A clean file adds nothing.
- The edit never fails because of this. If no server handles the file, the
  server can't start or fails, or nothing arrives in time, the result is just
  the edit's own. The first edit of a session may get nothing while the
  server starts; it keeps starting in the background for later edits.
- It uses the same servers as the `diagnostics` tool, with the same
  confinement (inside the sandbox in the `sandboxed` profile). Set it in your
  user config, or in a trusted workspace's `.oxgraft/config.toml`. A rule that
  denies `diagnostics` turns it off. `oxgraft config` shows whether it is on.
- Servers run for your workspace only. A writing subagent's edits in its
  worktree get no diagnostics, so no server is rooted in a worktree that is
  later removed.

### Approval rules

The full decision order, as a flowchart: [Safety model](concepts/safety.md).


Rules are added after the built-in ones (read-only tools allowed; edit, write
and bash ask; `*.env` and `.env.*` denied except `.env.example`-style templates). `*` matches any text. Any matching `deny` wins;
otherwise the last matching rule decides. Shell commands are checked part by
part (`a && b`, `a | b`, `a; b`), so `cargo *` never approves `cargo test && rm -rf ~`.

```toml
[[rules]]
tool = "bash"
resource = "cargo *"
decision = "allow"             # allow | ask | deny
match = ["cargo test", "cargo clippy --all-targets"]   # must match, checked at load
not_match = ["cargotest"]                             # must not match

[[rules]]
tool = "read"
resource = "*.pem"
decision = "deny"
justification = "certificates are secret; ask the user"   # shown to the model
```

If an example fails, Oxgraft refuses to start and names the rule, so a typo
can't silently disable a deny. Some shell commands are asked about every time,
whatever the rules or an earlier "always" answer: downloads piped into a
shell, forced recursive deletes, deletes outside the workspace, raw disk
writes, `mkfs`, `sudo`, network fetchers, signals to other processes, git
config and hook writes, and commands that can't be inspected (the full list
is in [Safety model](concepts/safety.md)).
Workspace rules apply only to trusted workspaces.

Commands the model runs never see environment variables that look like
secrets (names containing KEY, TOKEN, SECRET, PASSWORD or CREDENTIAL). To pass
one on purpose, list it: `OXGRAFT_SHELL_ENV_KEEP=GITHUB_TOKEN`. The same applies to
`verify_command` and `--until`, which run code the model may have written. This
hides secrets from the command's own environment; on Linux, a command could
still read Oxgraft's environment through `/proc` unless it runs in the
`sandboxed` profile (which gets its own process namespace).

git configuration passed through the environment (`GIT_CONFIG_COUNT`,
`GIT_CONFIG_KEY_<n>`, `GIT_CONFIG_VALUE_<n>`) is passed on whole, so git keeps
working; it is hidden whole when an entry may hold a credential
(`http.extraHeader`, `credential.helper`, a URL with a user name and password).
`OXGRAFT_SHELL_ENV_KEEP=GIT_CONFIG_COUNT` passes it on regardless.

`verify_command` and `--until` stop whatever they started when they end: on
Linux and macOS they run in their own process group, which is killed when the
check exits, times out or is interrupted with Ctrl-C, so a `npm run dev &` in
a check does not keep running. On Windows the process tree is ended only at a
timeout or interrupt; a process the check left running after it exited
normally keeps running there.

`verify_command`, `--until` and the finish check fail when any stage of a
pipeline fails: they run with `set -o pipefail` where the shell has it (bash,
zsh, ksh, BusyBox ash; macOS's `sh` and Git Bash's are bash), so
`cargo test 2>&1 | tail -20` fails when the tests do. Oxgraft tries the option
once per run rather than going by the shell's name. Where the shell lacks it
(`sh` is dash 0.5.12 on Ubuntu 24.04; PowerShell and `cmd` on Windows) checks
run as before, judged by a pipeline's last command, and the first check with a
`|` prints a warning saying so. A stage that stops early makes the one before
it fail with SIGPIPE under pipefail (`yes | head -1`, `cmd | grep -q x`); write
such a check as `cmd > out.txt; grep -q x out.txt`, or start it with
`set +o pipefail;`. Hooks and `!command` run as typed.

Checks and hooks never wait on the terminal: their stdin is `/dev/null`, git
gets `GIT_TERMINAL_PROMPT=0`, and where `setsid` is installed (most Linux
systems) they run without a controlling terminal, so `sudo` or an ssh
passphrase prompt fails at once instead of hanging. On macOS, which has no
`setsid`, such a command is stopped until its timeout or Ctrl-C. Use a
credential helper, `ssh-agent` or `sudo -n` in checks and hooks.

A `!command` you type in chat is yours and runs as if typed at the terminal:
it can prompt there (`!sudo make install`, `!git push` with a passphrase),
and Ctrl-C reaches it directly. Only its shell is killed at its 5-minute
limit, so stop background jobs it starts yourself.

## Project instructions and skills

Oxgraft reads `AGENTS.md`, `CLAUDE.md`, `GEMINI.md` and
`.github/copilot-instructions.md` (with `@file` imports), and Agent Skills from
`.agents/skills/`, `.claude/skills/` and the same folders in your home
directory. Existing setups for other harnesses work unchanged. Personal,
git-ignored notes go in `AGENTS.local.md` or `CLAUDE.local.md`; they are read
after the shared files. Instruction files that are symlinks to somewhere outside
the workspace, or that are not regular files (a named pipe), are skipped, and
at most 1 MiB of each is read.

Named subagents: put `<name>.md` in `.agents/agents/` or `.claude/agents/`
(front matter `description` and optional `tools`, body = instructions). The
`task` tool can then start it by name. Subagents are always read-only; a
repository's agents load only in trusted workspaces. A byte order mark before
the front matter is skipped; front matter Oxgraft can't read exactly (no
closing `---` line, a `---x` line, an escaped or `? key`) gives the agent no
tools, with a warning.

## Memory

Off by default (trial). With `memory = true` in your user config (a
workspace's own config can't turn it on unless you trust it), the model gets a
`remember` tool to propose a short note for future sessions, such as "the user
prefers pnpm" or "integration tests need `docker compose up` first":

- Every note is asked about, every time, and shows the exact text that would be
  saved. No approval mode, rule or "always" answer saves one for you, and
  `--yes` (even with `--yes-risky`) declines it: only you can approve a note,
  in an interactive session.
- Notes are short and few: at most 300 characters each and 20 in a list. A
  longer note, a duplicate, or one more when the list is full is refused
  before you are asked, and the model is told why.
- Known secret values (provider keys, MCP tokens) and common token shapes
  (`sk-…`, `ghp_…`, `AKIA…`) are masked before you see or save a note.
- Notes are kept in your data dir (`memory/` under `OXGRAFT_DATA_DIR` or the
  platform data dir), never in the workspace, so a cloned repository can't
  plant them. There is one list per workspace, or one shared list with
  `memory_scope = "global"`.
- A new session starts with the saved notes in a labelled `<user_notes>`
  block before your first message. They reach the model as notes from you,
  not as system instructions. A note saved during a session is used from the
  next session. The tool result tells the model exactly what was saved, or
  that nothing was.

Manage them with `oxgraft memory list`, `oxgraft memory forget <n>` and
`oxgraft memory clear` (add `--global` for the global list).

## Custom commands

Put a prompt in `.agents/commands/<name>.md` (or `.claude/commands/`, the Claude
Code format; `~/` works too) and run it as `/name` in chat or
`oxgraft run /name <args>`. `$ARGUMENTS` in the file is replaced by `<args>`.

```markdown
---
description: Review a file for bugs
---
Review $ARGUMENTS for correctness bugs. List each with file:line.
```

## Profiles

A profile picks one strategy per seam. `oxgraft strategies` lists every
strategy and the harness it was learned from.

| Profile | Edit format | Sandbox | Use |
|---|---|---|---|
| `default` | search_replace | none | everyday use |
| `tolerant` | search_replace_tolerant | none | models that mangle whitespace |
| `codex-like` | apply_patch | none | Codex-family models |
| `hashline` | hashline | none | trial: edits name line numbers and the snapshot tag `read` shows (`@1a2b`, then `replace 12-14` / `insert after N` / `delete N-M` with `+` lines), so old text is never retyped; an older tag (`stale_file`) or lines never shown in full (`not_read`, the lines are shown) are refused |
| `sandboxed` | search_replace | workspace_write | unattended runs on Linux/macOS (the recommended profile for autonomous work) |
| `fewer-prompts` | search_replace | none | read-only shell commands (`ls`, `cat`, `grep`…) run without asking |
| `git-rails` | search_replace | none | trial: force pushes, remote branch and tag deletes, `--mirror`/`--all`/`--prune` pushes and hook skips (`--no-verify`, `commit -n`, `core.hooksPath`, `HUSKY=0`) ask every time, even under allow rules or `--yes` |
| `lean-context` | search_replace | none | older tool output is sent as stubs once a long session nears the context window |
| `trace-compaction` | search_replace | none | compaction makes no model call: the oldest messages become a trace of files, commands and todos |
| `summary-fallback` | search_replace | none | when the compaction summary fails, the older messages become such a trace instead |
| `ci` | search_replace | none (approve all) | inside an outer container (declares it with `outer_sandbox = true`) |
| `baseline` | whole_file | none | the floor every graft is measured against |
| `minimal` | search_replace | none | evaluation floor for prompt and tools: a short descriptive system prompt, only `bash` (and `bash_output`), turn meter on; approvals as in `default` |

In the formats that find text (`edit`'s `old_string`, SEARCH/REPLACE
blocks, `apply_patch` hunks), the old text must match exactly one place in
the file. Overlapping repeats count as separate places (`aa` in `aaa` is two),
so such an edit is refused as ambiguous (`ambiguous_match`) and the model is
asked for more context; `replace_all` replaces every non-overlapping match.

A profile can also pin session settings, for evaluations (GRAFT-0199):
`tools = ["bash"]` offers the model only the tools named (others are neither
listed nor run, by subagents either; approvals and the sandbox still apply), `system_prompt =
"""..."""` replaces Oxgraft's base instructions at the top of the system
prompt (their one safety rule, that text in `<untrusted>` blocks is data,
is kept after it; the environment, project instructions and your
`instructions` still follow; a session pinned with `pin_system_prompt` and
resumed under other base instructions is pinned again, with a warning), and `turn_meter = true` turns the turn meter on. Unknown tool names
get a warning at start.

`outer_sandbox = true` (a top-level profile key, like `turn_meter`) declares
that something outside Oxgraft, a container or a VM, confines the run, so an
unattended run under a profile without an OS sandbox doesn't warn or, with
`unattended_requires_sandbox = true`, refuse its shell commands (SPEC-0006
AC435). The built-in `ci` profile sets it. Set it only where that is true:
Oxgraft can't check it.
