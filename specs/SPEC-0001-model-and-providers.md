---
id: SPEC-0001
title: Conversation model and providers
status: implemented
grafts: [GRAFT-0045, GRAFT-0146, GRAFT-0156, GRAFT-0177, GRAFT-0182, GRAFT-0183, GRAFT-0188]
---

# SPEC-0001: Conversation model and providers

## Goal

Oxgraft works with any AI model that supports tool calling, through one
provider-neutral conversation model and a small `Provider` trait.

## Design

- `oxgraft-seams::model` holds the neutral types: `Message`, `Block`
  (`Text`, `Image`, `ToolUse`, `ToolResult`, `Opaque`), `ToolSpec`, `Completion`,
  `StopReason`, `Usage`, `ProviderError`.
- `Block::Opaque { provider, raw }` carries provider-specific blocks that must
  be sent back unchanged (e.g. Anthropic `thinking` blocks). A provider
  re-emits only its own opaque blocks and silently drops others.
- History is **append-only**: the loop never edits or removes earlier blocks.
  (Required by Anthropic's preserved-thinking check; also simplest to reason about.)
- `oxgraft-providers` implements:
  - `anthropic`: native Messages API (`anthropic-version: 2026-10-21`), raw
    HTTP; default model `claude-opus-5-5`; `thinking` omitted (adaptive by default).
  - `openai`-compatible Chat Completions, with presets for OpenAI,
    OpenRouter, DeepSeek, Groq, Gemini (OpenAI endpoint), xAI, Ollama,
    LM Studio, and any custom base URL.
  - `bedrock`: Claude through Amazon Bedrock Runtime (`InvokeModel`,
    `InvokeModelWithResponseStream`), the Anthropic body with
    `anthropic_version: "bedrock-2023-05-31"`, SigV4-signed in-crate.
  - `vertex`: Claude through Google Cloud Vertex AI (`rawPredict`,
    `streamRawPredict`), the Anthropic body with
    `anthropic_version: "vertex-2023-10-16"` and an OAuth bearer token.
  - `mock`: scripted responses from a JSON file, for deterministic tests.
- Model strings are `provider/model` (e.g. `anthropic/claude-opus-5-5`,
  `ollama/qwen3`), or `mock:<path>`.

## Acceptance criteria

- **AC1** Model strings parse into provider + model; unknown providers give an
  error listing the known ones.
- **AC2** Anthropic requests serialise system, tools and messages in API shape;
  tool results from one turn go back in a single user message.
- **AC3** Anthropic responses parse text, tool_use and stop reasons
  (`end_turn`, `tool_use`, `max_tokens`, `refusal`); thinking and unknown
  block types round-trip unchanged as `Opaque`.
- **AC4** OpenAI-compatible requests map tools to `function` tools, tool calls
  to `tool_calls` with string `arguments`, tool results to `role: tool`;
  responses map back, including malformed `arguments` (kept as a string error
  input rather than a crash).
- **AC5** Retries: 408/409/429/5xx and transport errors retry with exponential
  backoff (honouring `retry-after`), up to a limit; 400/401/403/404 do not.
  Errors say which provider, status and message.
- **AC6** Missing API keys produce an actionable error naming the env var.
- **AC7** The mock provider replays turns in order and errors clearly when the
  script runs out.
- **AC8** With streaming on (default), Anthropic and OpenAI-compatible providers
  request server-sent events and report text as it arrives; the completion they
  return equals the non-streaming one (same parser). A stream that ends early or
  sends an error event is a classified error (overloaded = transient). An
  OpenAI-compatible server that rejects the streaming request with a 4xx gets a
  plain request instead.
- **AC9** The model may be given as a short alias (`opus`, `sonnet`, `haiku`,
  `fable`, any case), resolving to the current Anthropic model id.
- **AC10** Requests to Anthropic Opus/Sonnet 4.6+ and Fable models include
  `thinking: {type: "adaptive"}` unless `thinking = false`; other models get no
  `thinking` field.
- **AC11** Requests carry the session id: the OpenAI preset sends it as
  `prompt_cache_key`, OpenRouter as `session_id`, other presets not at all.
  `Usage.cached_input_tokens` reports the cached part of `input_tokens`
  (OpenAI `prompt_tokens_details.cached_tokens`, Anthropic
  `cache_read_input_tokens`); `session_finished` carries it when non-zero.
- **AC12** `Retry-After` is read as seconds or as an HTTP date. A rate-limit
  response that is about quota or billing (OpenAI `insufficient_quota`, or
  billing wording from any provider) is not retried and says so. When the
  server asks to wait longer than the retry policy's longest wait, the error
  is returned at once, naming the requested wait, instead of retrying early.
- **AC40** A retry hint (`Retry-After`, or a `retryDelay` in the body) makes
  only quota wording ("exceeded your current quota", "billing details") a
  rate limit; billing wording ("credit balance is too low", "out of
  credits", "payment required") and OpenAI's `insufficient_quota` are still
  not retried, whatever hint comes with them.
- **AC41** User messages may carry images (`Block::Image`, ADR 0014): media
  type plus base64 data, saved with the session and sent again on resume.
  Anthropic gets native `image` blocks with a base64 source; OpenAI-compatible
  servers get content parts with an `image_url` `data:` URI, in block order (a
  message without images stays a plain string).
- **AC42** `oxgraft run --image PATH` (`-i`, repeatable) attaches images to the
  task's message. A path outside the workspace, one the `read` approval rules
  deny (e.g. `.env`), a missing file or non-regular file, a file over 3.75 MiB
  (5 MiB base64-encoded, AC82), over 8000 px on a side or of unreadable size,
  more than 20 images, or bytes that are not PNG, JPEG, GIF or WebP (sniffed,
  whatever the extension) is refused with an error naming the path (exit 2)
  before any request is sent.
- **AC43** A provider takes images only if it says so (`accepts_images`, default
  no): images for a model that can't take them fail the run with an error
  naming the provider and model (exit 1), whether they are new or in a resumed
  history; they are never dropped from a request. Anthropic `claude-*` models
  and every OpenAI-compatible preset but DeepSeek say yes; the mock says yes
  unless its script sets `"images": false`, and `{images}` in a scripted reply
  lists the images it was sent.
- **AC44** In `run` and chat, `@path` mentions of `.png`, `.jpg`, `.jpeg`, `.gif`
  and `.webp` files attach the image under the same rules instead of inlining
  text; a mention of a missing file is ignored, one that is refused gives a
  warning and is not attached.
- **AC45** One request carries at most 20 MiB of images (decoded bytes),
  counting every image in the history as well as the new message's: `run
  --image` paths totalling more are refused before any request is sent (exit
  2), and a run whose history plus new images is over the cap fails before
  sending with an error that names the cap and how to drop images
  (`/compact`, `/clear`), never a 413 from the server.
- **AC46** `--image` and `@` mentions share the caps (20 images per message,
  AC42; 20 MiB per request, AC45): images given with `--image` count first,
  and a mention past either cap gets a warning and is skipped; the run goes on.
- **AC50** With `read_images = true` (config; off by default, GRAFT-0181), the
  `read` tool returns a file whose bytes are PNG, JPEG, GIF or WebP (sniffed,
  whatever its name) as an image (`ToolResult.images`, ADR 0016) with a line
  naming its path, media type and size; `offset` and `limit` don't apply, and
  one over 3.75 MiB (5 MiB base64-encoded, AC82) is an error naming the limit. Off, such a file is refused as
  binary as before, and other files read the same either way. The workspace
  and `read` approval rules apply unchanged. When it is on and the model takes
  images, the system prompt says `read` shows images; otherwise it is unchanged.
- **AC51** Anthropic gets a tool's images inside its `tool_result`, whose
  `content` becomes a text block then `image` blocks (a result without images
  keeps a string). OpenAI-compatible tool messages carry text only, so the
  images follow the turn's tool messages in one user message, each group
  labelled with its tool call id, before the turn's other text.
- **AC52** Core keeps a tool's image only if `read_images` is on, the model
  takes images, and its bytes are the media type the tool named; each kept
  image adds `[image attached: TYPE, N bytes]` to the result's text.
- **AC53** For a model without image support, the image is replaced by
  `[image not attached (TYPE, N bytes): PROVIDER/MODEL does not accept image
  input]` in the result's text; the call still succeeds and the run goes on.
- **AC54** Images from tools count toward the 20 MiB per request (AC45) with
  every image in the history, user-attached or read, and those earlier in the
  same tool-results message; one past it becomes a note naming the cap and
  `/compact`/`/clear`, never a failed run or a 413.
- **AC55** At most 20 images go in one tool-results message, and core checks
  the per-image size again (AC82); one past either becomes a note.
- **AC56** Images from tools already in the history, sent to a model that
  can't take them (after `/model`, or a resume on another model), are named in
  the request as a line in their result's text (type, size); the session keeps
  them, and the run goes on (unlike user-attached images, AC43). Compaction
  summaries for such a model name them the same way.
- **AC57** Token estimates count about 1,600 tokens per image in a tool result;
  a tool result that context pruning elides drops its images with its text.
- **AC58** The mock's `{tool_images}` lists the media types and decoded sizes
  of the images inside tool results in the request, or `none`.
- **AC59** Sessions save a tool result's images (the field is left out when
  empty, so sessions saved earlier load unchanged), and a resumed session sends
  them again.
- **AC60** `bedrock/<model id>` (or `bedrock:<model id>`) selects Claude on
  Amazon Bedrock (GRAFT-0182); the id is a Bedrock model id
  (`anthropic.claude-…-v1:0`), a cross-region inference profile
  (`us.anthropic.…`, `global.anthropic.…`) or an inference profile ARN, and
  goes in the URL path encoded once (`:` → `%3A`, `/` → `%2F`). Model checks
  (adaptive thinking, images) use the Claude name inside the id
  (`claude-sonnet-4-5`); an id without one (an application inference profile)
  gets neither. Bedrock is never the default model.
- **AC61** Requests are signed with AWS Signature Version 4 (service
  `bedrock`) from `AWS_ACCESS_KEY_ID`, `AWS_SECRET_ACCESS_KEY` and, if set,
  `AWS_SESSION_TOKEN` (sent as `x-amz-security-token`), in the region from
  `AWS_REGION`, else `AWS_DEFAULT_REGION`; the signature covers
  `content-type`, `host`, `x-amz-date` (and the token) and the exact body
  bytes sent, and the signer reproduces AWS's published examples.
- **AC62** The body is the Anthropic Messages body without `model` or
  `stream`, with `anthropic_version: "bedrock-2023-05-31"`; prompt caching
  uses explicit `cache_control` breakpoints (system prompt, or the last tool
  when there is none, and the last message's last block); adaptive thinking,
  `effort` and images pass through as for Anthropic; server-side fallbacks are
  never sent. Thinking blocks are tagged `bedrock` and go back only to Bedrock.
- **AC63** Streaming reads AWS event-stream framing (prelude and message
  CRC-32 checked, string headers parsed, others skipped); each `chunk` event's
  base64 `bytes` is an Anthropic stream event, so the completion equals the
  blocking one. A stream cut inside a frame, or ending before `message_stop`,
  is a transient error; a CRC mismatch is a protocol error.
- **AC64** Errors keep the shared mapping: 401/403 (bad signature, expired
  token, no model access) are auth errors and not retried; 408, 429
  (throttling) and 5xx are retried, honouring `Retry-After`; other 400s
  (validation, service quota) fail fast. Exceptions inside the stream map the
  same way (`throttlingException`, `modelStreamErrorException`,
  `serviceUnavailableException`, `internalServerException`,
  `modelTimeoutException` retried; `accessDeniedException` auth; others fail).
- **AC65** `AWS_BEARER_TOKEN_BEDROCK` (a Bedrock API key), when set, is used
  instead of SigV4 and sent as `Authorization: Bearer`.
- **AC66** Missing credentials or region are a configuration error naming the
  variables and the shared files (AC87); SSO, `credential_process`, assumed
  roles and instance roles are not read, and the error says to export them
  with `aws configure export-credentials --format env`. An auth
  failure says what to check (keys, session token expiry, region, clock, model
  access). No error message or `Debug` output contains a secret.
- **AC67** Tool-output secret masking (GRAFT-0145) covers
  `AWS_SECRET_ACCESS_KEY`, `AWS_SESSION_TOKEN` and `AWS_BEARER_TOKEN_BEDROCK`;
  the access key id and region are not treated as secrets.
- **AC68** `ANTHROPIC_BEDROCK_BASE_URL` or `AWS_ENDPOINT_URL_BEDROCK_RUNTIME`
  replaces the endpoint (`https://bedrock-runtime.<region>.amazonaws.com`);
  it must be http(s), and a path prefix is kept and signed. A region that is
  not a region name (letters, digits, `-`) is refused before any request.
- **AC69** `oxgraft models` lists `bedrock` with its variables, and
  `oxgraft doctor` checks its credentials like any provider's.
- **AC70** `vertex/<model id>` (or `vertex:<model id>`) selects Claude on
  Vertex AI (GRAFT-0183): requests go to
  `{endpoint}/v1/projects/{project}/locations/{region}/publishers/anthropic/models/{model}:rawPredict`
  (`:streamRawPredict` when streaming), the endpoint being
  `https://aiplatform.googleapis.com` for region `global` and
  `https://{region}-aiplatform.googleapis.com` otherwise. The model id
  (`claude-sonnet-4-5@20250929`) is percent-encoded except `@`, so it can't
  leave its path segment. Vertex is never the default model.
- **AC71** The body is the one Bedrock sends (AC62) with
  `anthropic_version: "vertex-2023-10-16"`; thinking blocks are tagged
  `vertex`.
- **AC72** Streaming sends `"stream": true` and reads the same server-sent
  events as the Anthropic API, through the same parser (AC8).
- **AC73** The access token is `GOOGLE_OAUTH_ACCESS_TOKEN`, else
  `VERTEX_ACCESS_TOKEN`, else the output of `gcloud auth print-access-token`,
  run at the first request (not when the provider is built, so `oxgraft doctor`
  stays fast), killed after 30 s, and cached for 45 minutes. Its output must be
  one printable line. A command that hangs, fails (its stderr is shown), prints
  nothing or can't be started is an error saying what to run, and no request
  is sent. With neither a token variable nor a trusted `gcloud` (AC80),
  building the provider is a configuration error. After a 401, a fetched token is fetched
  again and the request retried once; a token from the environment is not.
  Application Default Credentials come between the token variables and
  gcloud (AC93-AC96); service-account key files are not read.
- **AC74** Errors keep the shared mapping: 429 (`RESOURCE_EXHAUSTED`) and 5xx
  are retried, honouring Google's `RetryInfo.retryDelay`; 401/403 are auth
  errors that say to check the token, the Vertex AI API and the model's Model
  Garden enablement; a 404 says to check the model id and that it is offered
  in the region.
- **AC75** The project is `ANTHROPIC_VERTEX_PROJECT_ID`, else
  `GOOGLE_CLOUD_PROJECT`; the region is `CLOUD_ML_REGION` (required, no
  default); `ANTHROPIC_VERTEX_BASE_URL` replaces the endpoint (http(s) only).
  A project id or region outside its alphabet (lowercase letters, digits,
  `-`; `.` and `:` for domain-scoped projects) is refused before any request.
- **AC76** Token variables are masked in tool output (their names end in
  `_TOKEN`, GRAFT-0145), and so is a token fetched with the command, which
  joins the masked set when fetched. No error message or `Debug` output
  contains a token.
- **AC77** `oxgraft models` lists `vertex` with its variables, and
  `oxgraft doctor` checks its configuration like any provider's.
- **AC78** On both platforms, image input and adaptive thinking follow the
  Claude model named inside the platform id (`base_model_id`): images are
  accepted for any `claude-` model, thinking as for Anthropic (AC10).
- **AC79** Opaque blocks are tagged with the platform that produced them
  (`anthropic`, `bedrock`, `vertex`) and sent back only to it: after `/model`
  moves a session between platforms, the other platform's thinking blocks stay
  in the history but are not sent.
- **AC80** `gcloud` is run only from a trusted location (review fix S1,
  iteration 335; as `bwrap` is, GRAFT-0134): the system directories, then each
  `PATH` entry, taking the first that is an absolute path, not inside the
  workspace or the current directory (checked through symlinks, the link's own
  directory too), with the file and every directory above it owned by root or
  the current user and not group- or world-writable. Empty and relative `PATH`
  entries are skipped. When every gcloud found fails, building the provider is
  a configuration error naming each one and why, and suggesting
  `GOOGLE_OAUTH_ACCESS_TOKEN`. The check is repeated before every run.
- **AC81** The token command runs in the home directory (never the
  workspace) with only the environment gcloud needs: `HOME`, user and locale
  variables, `CLOUDSDK_*`, proxy and CA-bundle variables (and on Windows the
  system variables a `.cmd` needs). API keys, cloud credentials and tokens are
  not passed. Its `PATH` holds only the trusted system directories and
  gcloud's own (where it finds its Python).
- **AC82** Images follow the API's per-image limits for every provider
  (review fix C2, iteration 337): at most 5 MiB of base64 data (the APIs
  measure the encoded size: 5 MB on Bedrock and Vertex, 10 MB on Anthropic's
  API, so 3.75 MiB decoded), and at most 8000 px on each side, read from the
  PNG, JPEG, GIF or WebP header. An image whose size in pixels can't be read
  is refused. Attached images past a limit are refused (AC42).
- **AC83** A request carries at most 100 images, counting every image the
  history sends (elided tool results don't), and once it holds more than 20,
  each must be at most 2000 px on each side. A tool's image past either
  becomes a note (AC52-AC55); new attached images over 2000 px that would
  take the request past 20 fail the run before sending (exit 1), naming the
  limit.
- **AC84** Before each request, images in the history that would break it
  (over 5 MiB encoded or 8000 px, saved before these checks; the oldest past
  100; while more than 20 remain, the oldest over 2000 px) are named in text
  in that request instead of sent, with one warning per run. The history keeps
  them (append-only), so `/model` or a later compaction still sees them.
- **AC85** (review fix 345, amends AC80) A trusted gcloud reached through a
  link is checked by its canonical file and the link's directory, and that
  canonical file is what runs, but on Unix it is started under the path it
  was found by (`argv[0]`): snap's `/snap/bin/gcloud` links to
  `/usr/bin/snap`, which picks the app to run from its name. The check is
  repeated on the found path before every run.
- **AC86** (review fix 348, documents a limit of AC80) On Windows only the
  location checks of AC80 apply (absolute path, outside the workspace and
  the current directory, through links): owner and permission bits aren't
  read there, so a `gcloud.cmd` in a directory other users can write to is
  not refused. Set `GOOGLE_OAUTH_ACCESS_TOKEN` where that matters.
- **AC87** (GRAFT-0186, amends AC66) With neither `AWS_BEARER_TOKEN_BEDROCK`
  nor `AWS_ACCESS_KEY_ID`/`AWS_SECRET_ACCESS_KEY` set, Bedrock reads the
  static keys `aws_access_key_id`, `aws_secret_access_key` and
  `aws_session_token` of profile `AWS_PROFILE` (else `default`) from the
  credentials file (`AWS_SHARED_CREDENTIALS_FILE`, else `~/.aws/credentials`,
  sections `[NAME]`) and the config file (`AWS_CONFIG_FILE`, else
  `~/.aws/config`, sections `[profile NAME]` or `[default]`; a bare
  `[NAME]` there is not the profile). For the same setting the credentials
  file wins over the config file; environment keys win over both. Files are
  read only when the environment has no keys.
- **AC88** (amended by AC100) The files are parsed strictly, refusing what
  the AWS tools' parser would read differently: `[section]` headers,
  `key = value` lines and whole-line comments starting with `#` or `;`;
  keys are case-insensitive, values trimmed; an indented line under a
  property with an empty value is a nested setting and is skipped. A property
  before any section, a line without `=`, an unclosed or empty header or an
  unreadable file is a configuration error naming the file and line number,
  never the line's text. A missing file is no profile.
- **AC89** (amended by AC97) A profile that sets `role_arn`,
  `web_identity_token_file`, `sso_session`, `sso_start_url`,
  `sso_account_id`, `sso_role_name`, `sso_region` or `login_session` (which
  the AWS tools use instead of static keys) is refused even with keys; one
  that sets `credential_process` is refused unless its keys come from the
  credentials file. The configuration error names the profile and the setting
  and says to export the credentials with
  `aws configure export-credentials --profile NAME --format env`.
  `credential_process` is never run.
- **AC90** An `AWS_PROFILE` in neither file is a configuration error naming
  it and the files looked in. A missing `default` profile, or one with
  neither keys nor an unsupported setting, gives AC66's "no AWS
  credentials" error; half a key pair names the missing key.
- **AC91** The region is `AWS_REGION`, else `AWS_DEFAULT_REGION`, else the
  profile's `region` in the config file (also when the keys come from the
  environment); it is checked as in AC68.
- **AC92** A secret access key and session token read from the files join
  the masked secrets (AC67) when read; the access key id does not. No error
  message, auth hint or `Debug` output contains a value from the files; the
  auth hint names the profile the keys came from.
- **AC93** (GRAFT-0187) With no token variable (AC73), Vertex uses
  Application Default Credentials of type `authorized_user` (as
  `gcloud auth application-default login` writes): the file named by
  `GOOGLE_APPLICATION_CREDENTIALS`, else gcloud's well-known file,
  `$CLOUDSDK_CONFIG/application_default_credentials.json`, else
  `~/.config/gcloud/application_default_credentials.json` (Unix) or
  `%APPDATA%\gcloud\application_default_credentials.json` (Windows); a
  relative directory is not used. Only when neither gives such credentials is
  the trusted gcloud (AC80) run. Files are read when the provider is built;
  nothing is fetched until the first request.
- **AC94** A `GOOGLE_APPLICATION_CREDENTIALS` file that is missing,
  unreadable, not JSON, an `authorized_user` file without `client_id`,
  `client_secret` or `refresh_token`, or of another type
  (`service_account`, `external_account`, `impersonated_service_account`,
  ...) is a configuration error when the provider is built, naming the file
  and the type and suggesting `GOOGLE_OAUTH_ACCESS_TOKEN` or gcloud; it never
  falls back to another identity. A well-known file that is missing, invalid
  or of another type is skipped and gcloud is tried.
- **AC95** The refresh token is exchanged at
  `https://oauth2.googleapis.com/token` (form-encoded
  `grant_type=refresh_token`, `client_id`, `client_secret`,
  `refresh_token`; 30 s timeout) at the first request. The access token is
  cached until five minutes (half its lifetime, if shorter) before
  `expires_in` (3600 s if absent) runs out, then fetched again; after a 401
  from Vertex it is fetched again and the request retried once, as for gcloud
  (AC73). A refused exchange (e.g. `invalid_grant`) is an auth error saying
  to run `gcloud auth application-default login` again; network errors and
  5xx stay retryable; a response without a printable `access_token` is an
  auth error.
- **AC96** The credentials file's refresh token and client secret join the
  masked set when the file is read, and every access token fetched with them
  when fetched (as AC76). No error message or `Debug` output contains them.
- **AC97** (review fix 352, amends AC87 and AC89) A profile resolves to the
  identity the AWS tools would use, in botocore's order within a profile:
  assumed role, web identity, SSO, keys from the credentials file,
  `credential_process`, keys from the config file. So SSO settings in the
  config file are refused even when the credentials file has keys for the
  profile, and `credential_process` beside keys from the config file is
  refused. The access key id, secret and session token come from one file:
  the credentials file when its section has a key, else the config file;
  they are never mixed across the files.
- **AC98** (review fix 353, amends AC87 and AC90) The profile is
  `AWS_PROFILE`, else `AWS_DEFAULT_PROFILE`, else `default`. Both set to
  different profiles is a configuration error naming both (the AWS tools
  disagree on which wins). A named profile in neither file is AC90's error,
  naming the variable that named it.
- **AC99** (review fix 354, amends AC95) An `expires_in` over 3600 s counts
  as 3600 s, so a huge value (up to `u64::MAX`) neither panics on the clock
  nor keeps a token past an hour.
- **AC100** (review fix 356, amends AC88) As in botocore, `#` or `;` after
  a value is part of the value (no inline comments). A repeated section, a
  key set twice in one section (case-insensitively), `key: value`, an
  indented line continuing a non-empty value (a multi-line value) and a
  `[DEFAULT]` section are configuration errors naming the file and line. Two
  config-file sections naming the same profile (`[default]` and
  `[profile default]`) are refused as ambiguous.
- **AC101** (review fix 357, amends AC92) The masked set of secrets read
  from the AWS files holds up to 64 values (it held 8), far more than the
  profiles one process reads, so a secret still in use is never dropped from
  it by reading others.
- **AC102** (review fix 363, amends AC97) As in botocore, the legacy
  `aws_security_token` is a profile's session token when `aws_session_token`
  is absent from the file its keys come from; it is masked like the other
  secrets. When both are set, AC104 applies.
- **AC103** (review fix 363, amends AC100) A section header with spaces
  inside its brackets around the name (`[ default ]`, `[profile dev ]`) is a
  configuration error naming the file and line: botocore does not trim
  section names, so to the AWS tools it is not the profile it looks like.
  Spaces between `profile` and the name are still allowed.
- **AC104** (review fix 367, amends AC102) When the file a profile's keys
  come from sets both `aws_security_token` and `aws_session_token` with
  different values (one of them empty included), it is a configuration error
  naming both keys but neither value: botocore reads `aws_security_token`
  first while the other AWS SDKs read only `aws_session_token`, so which
  token is meant is ambiguous. The same value under both names is used.
- **AC105** (GRAFT-0188) After each top-level request the loop compares a
  signature of what providers cache by prefix (provider and model, system
  prompt, tool definitions, one hash per message as sent) with the previous
  request's. When the provider read from its cache short of the previous
  request's `input_tokens` by more than a floor (1,024 tokens for Anthropic,
  Bedrock and Vertex; 3,072 for Gemini; 2,048 for other OpenAI-compatible
  providers), a `cache_miss` event is emitted. Nothing about the request
  changes. A provider that has reported no cache read in the session, a
  previous request smaller than the floor, and subagent requests are never
  flagged; appends that read the cache are no miss.
- **AC106** The event names one `reason`, the first that applies of
  `model_switch`, `expired` (over 5 minutes between the two requests),
  `compaction`, `system_changed`, `tools_changed` (`mcp_tools_changed` when
  only `mcp__` tools or `tool_search` were added, removed or changed),
  `context_pruned` (more tool outputs elided), `history_edited` (a message the
  previous request sent differs or is gone) and `unknown`; `detail` lists
  the specifics and the other causes that also apply. `harness_caused` is
  true only for `system_changed`, `tools_changed` and `history_edited`.
- **AC107** The session counts its misses (`cache_misses`,
  `harness_cache_misses`; saved, shown by `/cost` and `sessions --json`).
  On a terminal a run's misses are one line after its summary (count,
  reasons, how many Oxgraft caused); none is printed when there was none.
- **AC108** (review fix 386, amends AC105) The signature hashes in full only
  the messages that are new since the previous top-level request, or whose
  cheap fingerprint (shape, string lengths, first and last 64 bytes of each
  string) changed; the others reuse their hash by index, since the history is
  append-only. A compaction, an elision or another provider or model drops
  the kept hashes. So a long session with images doesn't re-serialize its
  whole history per request.
- **AC109** (GRAFT-0200) `[provider] fallback = ["provider/model", …]`
  (empty by default) puts the configured model at the head of a chain,
  wrapped as one provider in `oxgraft-providers`. A request goes to the
  first model of the chain that is not resting; when it fails as AC110
  says, the failed model rests (AC111) and the same request goes at once to
  the next model that is awake, with that model's name in it. An entry that
  is not a model string is a configuration error; one that can't be built
  (no key) or repeats an earlier model is left out with a warning.
- **AC110** Errors are classified by their typed kind and HTTP status, never
  by message text: a retryable 429 is `rate_limit`, a retryable 503 or 529
  `overloaded`, another retryable 5xx `server_error`, a retryable error with
  no status (network, stalled or broken stream) `unavailable`, a
  non-retryable 402 or 429 (out of quota or credit, GRAFT-0156) `quota`, and
  a refused key (401, 403) `auth`. Nothing else moves a request.
- **AC111** A model rests, by cause: `rate_limit` and `overloaded` for the
  server's `Retry-After` or 60 s; `unavailable` 60 s; `server_error` for
  `Retry-After` or 5 minutes; `quota` for `Retry-After` or until 00:00 UTC;
  `auth` 6 hours, and every model using the same key rests with it (the
  same provider; each mock script is its own key). Hints are capped at a
  day. Rests are kept in memory for the process.
- **AC112** Each switch emits `provider_fallback {from, to, reason,
  rest_secs}` (an append-only protocol addition) before any event of the
  next model's answer; `reason` is the cause of AC110. On a terminal it is
  one line naming both models and the rest. No event is sent when no model
  is left to switch to.
- **AC113** A request never moves to another model after a refusal (a
  completed answer with stop reason `refusal`), a client error (400, 404,
  413 and the other 4xx not named in AC110), a context overflow (compacted
  by the loop, GRAFT-0131), a protocol or configuration error, a 408, 409
  or 425 (retried in place, AC5), or once the user interrupted the run.
- **AC114** When no model can take the request, the error is the latest
  failure's (or, with none in this call, that of the model that wakes
  first), naming the wait; a retryable one carries the time until the first
  model wakes as its retry hint, so AC5 waits for it or, past its longest
  wait, stops (GRAFT-0156). A non-retryable one stays non-retryable.
- **AC115** A provider call never runs a tool, so an answer that broke off
  midway is retried whole on the next model: nothing of it is kept, and the
  `text_delta`s it streamed are superseded by `provider_fallback`. A
  request that continues a tool loop (its last message carries tool
  results) goes first to the model that answered the previous request; a
  new user message starts again at the head of the chain.
- **AC116** With no fallback configured, or none left after AC109, the
  provider is not wrapped: requests, errors, retries and events are exactly
  as before.
- **AC117** Like `model`, `[provider] fallback` is read from the user config
  and from trusted workspaces only; an untrusted workspace's setting is
  ignored with a warning. `oxgraft config` shows the chain as
  `provider.fallback`.
- **AC118** Provider-specific blocks (thinking) go back only to the model
  that wrote them: a fallback model's are marked with its model string in
  the block's provider id, and each request is given only its own (the
  history is not changed). A model that can't take images is skipped for a
  request that has them.
- **AC119** (review fix 430, amends AC113) AC113 holds for the configured
  model (the head of the chain): its own client error, context overflow or
  other error AC110 doesn't name is returned as it is. A fallback model that
  fails that way can't take the request: it rests 5 minutes with reason
  `rejected` and the request moves on, so a fallback model never turns the
  configured model's error into another one.
- **AC120** (review fix 430, amends AC114) When no model can take the
  request and one of them rests on a retryable error, the error is that of
  the retryable one that wakes first, so the run is retried as it would be
  without a chain. Otherwise it is the configured model's failure in this
  call, else the latest one.
- **AC121** (review fix 431, amends AC111, AC114) A rest the chain chose
  itself after a retryable error (a 5xx, a network error, a 429 or 529 with
  no `Retry-After`) only orders the models: when no model is awake, such a
  model is asked anyway, and the error that reaches the loop then carries no
  retry hint, so AC5 retries on its usual backoff (as without a chain). Only
  a server's `Retry-After` becomes a retry hint, so a wait past AC5's
  longest is never reported as one the server asked for when it didn't.
- **AC122** (review fix 432, amends AC115) A restarted answer streams
  afresh: when the chain moves a request to the next model, or the loop
  retries a stream that broke off (AC5), the text the secret masker
  (GRAFT-0145) still held of the failed attempt is dropped, never joined to
  the new answer's first `text_delta`. With no chain, streaming is as before
  apart from that dropped tail.
- **AC123** (review fix 433) Chat shows each switch as `oxgraft run`
  does (AC112), and its queue of switch notices never grows past the next
  event. `/model` puts the new model at the head of the configured chain
  (a fallback equal to it is left out with a warning, as in AC109); with no
  chain configured, `/model` is as before.
- **AC124** (review fix 434, amends AC115) "The model that answered the
  previous request" is kept per conversation (the request's session id): a
  subagent's requests never move its parent's tool loop to another model,
  nor the parent's a subagent's.
- **AC125** (review fix 435, documents a limit) The chain answers as the
  configured model: its provider id and whether it takes images (when it
  doesn't, images go as text or are refused as without a chain, so a
  fallback model never gets one). The provider seam can't say which model
  served a completion, so a fallback model's tokens are counted under the
  configured model in `usage_by_model`, and the turn meter's cost (`price`)
  and the compaction window stay the configured model's. Attributing them
  to the serving model needs a seam change (an ADR), not done.
- **AC126** (review fix 448, amends AC119) A fallback model's rest for
  rejecting a request (`rejected`, 5 minutes) holds only for that
  conversation (the request's session id): a subagent's context overflow
  doesn't rest the model for its parent or other subagents.
- **AC127** (review fix 448, amends AC124) The chain remembers the serving
  model of at most 256 conversations; past that it forgets the one used
  longest ago (a tool loop's request counts as a use), never all of them at
  once, so a live tool loop isn't moved back to the configured model
  mid-loop.
- **AC128** (review fix, iteration 555, amends AC8) A server-sent-event
  stream whose connection ends in the middle of a line (no newline after
  the last bytes) is an interrupted stream: a transient error, retried and
  moved down a fallback chain like a stream cut between events, never half
  an event passed to the parser (a protocol error, not retried). A last
  event whose lines are whole but which lacks the closing blank line is
  still read.
- **AC129** (review fix, iteration 556, amends AC8) A server-sent event
  with no data (a keep-alive such as `event: ping`, or an empty `data:`) is
  skipped, so the reply goes on.
- **AC130** (review fix, iteration 557, amends AC72) An OpenAI-compatible
  stream's tool-call chunk that carries a new `id` at an `index` already
  holding a call with another id starts a new call (some servers send every
  parallel call at index 0), so two parallel calls are never merged into
  one; a chunk with no id, or the same id again, continues the call at its
  index.
- **AC131** (review fix, iteration 615, amends AC3) An Anthropic-format
  reply (Anthropic, Vertex, Bedrock) that stops with
  `model_context_window_exceeded` (the context window, not `max_tokens`,
  cut it off) has the stop reason `max_tokens`: core refuses its tool calls
  and asks for a continuation, as for any cut-off reply.
- **AC132** (review fix, iteration 615, amends AC4) An OpenAI-compatible
  reply (blocking or streamed) with `finish_reason` `length` has the stop
  reason `max_tokens`, and one with `content_filter` the stop reason
  `refusal`, even when it carries tool calls; with any other finish reason,
  tool calls make it tool use. So core runs no call of a cut-off reply
  (they are refused as possibly incomplete) and does not re-ask the model
  about a cut-off call as malformed.
- **AC133** (review fix, iteration 615, amends AC8) An error event inside
  an Anthropic-format stream (Anthropic, Vertex, Bedrock) is classified by
  the HTTP status Anthropic documents for its error type, and carries that
  status: `timeout_error` (504), `api_error` (500), `rate_limit_error`
  (429) and `overloaded_error` (529) are retried and move a fallback chain;
  `billing_error` (402) is a quota error (not retried; the chain's quota
  rule applies); authentication and permission errors are auth errors. An
  unknown type stays a client error with no status.
- **AC134** (review fix, iteration 615, amends AC8) An `error` chunk inside
  an OpenAI-compatible stream is classified by its `code`: a numeric code
  (or a numeric string) is treated as that HTTP status and carried as the
  error's status (400 and context-length errors are client errors, not
  retried; 429 and 5xx are transient and move a fallback chain), a code or
  type naming a client error (`invalid_request_error`,
  `context_length_exceeded`) is a client error, billing wording is a quota
  error, and anything else stays transient. Such an error never makes the
  provider re-send the request without streaming.
- **AC135** (review fix, iteration 615, amends AC8) A server-sent-event
  stream's lifetime limit (`OXGRAFT_STREAM_MAX_SECS`) is checked for every
  chunk read, also inside a line that has no newline yet, and every read
  keeps the idle timeout. A single line longer than 16 MiB fails the
  stream with a protocol error that says so, before more is read.
- **AC136** (review fix, iteration 615, amends AC8) A byte order mark
  (U+FEFF) at the very start of a server-sent-event stream is dropped, so
  the first event is read; one anywhere else is data.
- **AC137** (review fix, iteration 615, amends AC4 and AC8) A streamed
  OpenAI-compatible tool call whose `arguments` is a JSON object (or array)
  rather than a string keeps those arguments, as a blocking reply does; it
  is never replaced with `{}`.
- **AC138** (review fix, iteration 615, amends AC5) Error text a server
  sends is cut to its first 500 characters (never inside a character)
  whatever its shape: a JSON error body's message as well as a plain body,
  and the message of an error event inside a stream.
- **AC139** (iteration 715; GRAFT-0131, after oh-my-pi v19.4.10) An HTTP
  400 whose message says `read body failed` (a gateway that could not take
  in a request body that large) counts as a context overflow, so the run
  compacts and retries once instead of failing; the same words with any
  other status do not. An HTTP 429 or 402 is never a context overflow,
  whatever its message says (a rate or billing limit). Amended by AC140:
  only for a request that fills half the context window or more.
- **AC140** (review fix, iteration 754; amends AC139) A `400 … read body
  failed` counts as a context overflow only when the request that failed
  is estimated at 50% or more of the configured context window (its body:
  system prompt, tool definitions and messages at about four bytes per
  token, images by their encoded size); a smaller request, or any request
  when no window is configured, gets the error as it is (the run fails
  with it, no compaction). Half the window because the context management
  keeps requests well below it (pruning starts at 60% and aims at 40%), so
  a smaller request failing that way is far more likely an upload the
  network cut than a body too large, and compacting would lose history
  for nothing; above it, a gateway's size limit is plausible and
  compaction is the one cure that can work. Overflow wording and HTTP 413
  count whatever the size, as before.
- **AC141** (iteration 776; after OpenCode v2.5.1) An OpenAI-compatible
  reply with a structured refusal (`message.refusal`, or `delta.refusal`
  pieces in a stream, non-empty) ends the step as a refusal, whatever its
  `finish_reason` (OpenAI sends `stop`): the refusal text is the reply's
  text (shown as it streams), and the run stops with "the model refused"
  instead of ending as an empty, successful turn. A null or empty
  `refusal` field changes nothing.
- **AC142** (review fix, iteration 822; amends AC141) A structured refusal
  wins over every `finish_reason`, `length` included: the step is a
  refusal, not a cut-off reply to continue. When the reply also has text,
  the text comes first and the refusal after a blank line, in the reply's
  one text block and on screen while it streams (whichever streams
  first). Tool calls in a refused reply (any provider's refusal stop) never
  run: core answers each with an error result ("Not executed: the reply
  that made this call was a refusal.") right after the reply, before the
  session is saved, so the history never ends in an unanswered call and a
  resumed session sends a valid request.
- **AC143** (review fix, iteration 842; amends AC142) A streamed reply's
  saved text is exactly what was shown. Text and refusal each stay whole,
  in the order they began (a refusal that begins before any text comes
  first, then a blank line and the text): the part that begins first
  streams live, and the other is held and shown when the stream finishes,
  so chunks a server interleaves are never shown in one order and saved
  in another. A non-streamed reply with both keeps text first (AC142).
- **AC144** (iteration 870; GRAFT-0214, clean room from Claude Code's
  `customHeadersHelper` changelog entry) With `[provider] headers_command`
  (a program and its arguments) and `headers_providers` in the user config,
  every request to a listed provider (Anthropic or an OpenAI-compatible
  preset) carries the headers the helper prints. A listed provider needs no
  key in the environment (the helper supplies it); a provider that is not
  listed never gets the headers, whether it is the configured model, a
  fallback (AC109), the subagent model or one picked with `/model`.
  Building a provider (including `oxgraft doctor`) does not run the helper.
  Without the setting nothing changes.
- **AC145** (iteration 870; GRAFT-0214) The setting is checked when the
  config is read, and a bad one is an error: `headers_command` must be a
  list (a string is refused, without echoing it, since it would need a
  shell: write `["sh", "-c", "…"]` for one), with a non-empty program;
  `headers_providers` is required and may only name `anthropic` or
  OpenAI-compatible presets (`bedrock` and `vertex` sign their requests or
  fetch their own token and are refused); `headers_providers` or
  `headers_ttl_secs` without `headers_command` are refused. The helper runs
  without a shell, with no input, its stderr discarded, in the home
  directory. Its program is an absolute path, `~/…`, or a name found in an
  absolute `PATH` directory, and is never run from inside the workspace or
  the current directory (a relative path or a path inside them is refused
  with an error; relative `PATH` entries and `PATH` entries inside them are
  skipped).
- **AC146** (iteration 870; GRAFT-0214) The helper prints one `Name: value`
  header per line; blank lines are ignored. Output that is not UTF-8, a
  line without `:`, a name that is not an HTTP token, an empty value, a
  value with control or non-ASCII characters, a repeated name, a header
  that describes the message itself (`Host`, `Content-Length`,
  `Content-Type`, `Transfer-Encoding`, `Connection` and the other
  hop-by-hop headers), more than 32 headers, more than 64 KiB, or no header
  at all is an error naming the line number, never its content.
- **AC147** (iteration 870; GRAFT-0214) A helper header replaces a built-in
  header of the same name, compared without case (its `Authorization` or
  `x-api-key` wins over the key from the environment); other built-in
  headers (`anthropic-version`) stay.
- **AC148** (iteration 871; GRAFT-0214) A 401 or 403 answer drops the
  cached headers, runs the helper again and repeats the request once with
  its new headers: a session outlives its token with exactly one helper run
  and one repeated request per expiry, and no error is shown. A streamed
  request is repeated only when nothing of its answer arrived yet. Refused
  again, the request fails with the server's error plus a note that the
  headers were fetched again and still refused, and the next request runs
  the helper afresh.
- **AC149** (iteration 871; GRAFT-0214) Headers are reused for
  `headers_ttl_secs` seconds (default 300) from the run that fetched them,
  then fetched again before the next request; `0` runs the helper for every
  request. One helper is shared by every provider of the run.
- **AC150** (iteration 871; GRAFT-0214) Fail closed: a helper that can't
  start, exits non-zero, does not finish in 30 s (it is killed), or prints
  malformed output (AC146) fails the request with an authentication error
  that names the setting and the program, and no request is sent. Header
  values and the helper's arguments never appear in errors, events, logs,
  `oxgraft config`, `oxgraft doctor` or `Debug` output, and every value it
  printed (and the token after a scheme word such as `Bearer`) is masked in
  tool output like a key from the environment (GRAFT-0145).
- **AC151** (iteration 872; GRAFT-0214) A workspace `.oxgraft/config.toml`,
  trusted or not, cannot set `headers_command`, `headers_providers` or
  `headers_ttl_secs`: they are ignored with a warning naming the file (the
  helper runs before any request and prints a secret). Its other
  `[provider]` keys are treated as before.
- **AC152** (iteration 877; GRAFT-0214) A helper that exits 0 is not waited
  on for processes it left running: its output is taken at end of file or
  at most 250 ms after it exited, whichever comes first, and parsed as in
  AC146 (still at most 64 KiB). A helper that prints its headers, starts a
  background process holding its output open and exits 0 succeeds at once;
  headers only that process prints later are not waited for, and the
  request fails closed (AC150).
- **AC153** (iteration 878; GRAFT-0214) The helper runs in its own process
  group (Windows: a new process group, ended as a process tree). When it
  does not finish in time (AC150), the whole group is killed before the
  helper is reaped, so nothing it started survives the timeout.
- **AC154** (iteration 879; GRAFT-0214) A provider error from a request
  sent with helper headers never carries a value the helper printed: a
  server that echoes the token (a gateway quoting it in a 401 body) gets it
  masked as `<secret-hidden>` in the error message, as in tool output
  (AC150), also when the error text was cut to its length limit in the
  middle of a token (at least 8 of its characters shown are masked).
- **AC155** (iteration 890; GRAFT-0214) Masking a helper's values (AC154)
  also finds them encoded or changed. The text is searched as given,
  JSON-unescaped (`\/`, `\uXXXX`) and percent-decoded (`%2F`), ignoring
  ASCII case, and the original span is masked. Each word of 8 or more
  characters of a value (every word of a spaced value such as
  `k1=…; k2=…`, not only the last) and the standard and URL-safe base64 of
  each value and word (also inside a longer encoded string, such as
  `user:token` in a `Basic` credential) count as tokens: any 8 characters of
  a token in a row (a prefix, a suffix, a middle) are masked as far as the
  text keeps matching it, and then to the end of the run of token
  characters (letters, digits, `-._~+/=`). A spaced value is also masked
  whole. Fewer than 8 characters of a value, and ordinary text, are left
  alone. Tool-output masking (GRAFT-0145), which matches exactly, is given
  each value, its words, their base64, JSON-escaped and percent-encoded
  forms.
- **AC156** (iteration 891; GRAFT-0214) A helper that exits non-zero has
  its process group killed, as on a timeout (AC153), and one that prints
  more than the output limit (AC146) is killed with its group at once
  instead of at its timeout. A process left behind by a helper that exited
  0 is still neither killed nor waited for (AC152), and costs no thread:
  on Unix the helper's standard output is a socket read with a timeout by
  the calling thread (Windows keeps a reader thread that ends when the pipe
  closes), so running such a helper for every request (TTL 0) does not grow
  the thread count. After a helper exits 0, its output is taken at end of
  file, as soon as it ends in a newline with nothing more waiting (Unix), or
  after the 250 ms grace, so a loaded machine can't cut what it printed
  before exiting.
- **AC157** (iteration 901; GRAFT-0214) Only credential headers are
  remembered for masking, in provider errors (AC154, AC155) and in tool
  output (AC150): `Authorization`, `Proxy-Authorization`, `Cookie`, and any
  name containing `key`, `token`, `secret`, `auth`, `session`, `signature`,
  `credential` or `password` (without case); for a value that starts with
  a scheme word (`Bearer`, `Basic`, `Token`, `Negotiate`, …), the
  credential after it as well as the whole value (the scheme word itself
  is never masked). Failing closed, a header under any other name whose
  value looks like a secret is remembered too: a run of 20 or more base64
  or hex characters (letters, digits, `+/=-_`) with a part between `-` or
  `_` that mixes letters and digits over 8 or more characters, or mixes
  cases (at least a quarter upper case) over 16 or more (random tokens, hex
  digests, UUIDs, JWTs). Other headers (`X-Org: platform-engineering`,
  `anthropic-version: 2023-06-01`, `anthropic-beta:
  prompt-caching-2024-07-31`) are sent but not masked, so their words,
  dates and URLs containing them stay readable in errors and tool output.
- **AC158** (iteration 902; GRAFT-0214) Masking (AC155) takes time linear
  in the length of the text, also when one run of token characters repeats
  a token many times: where each run ends is computed once per searched
  form, and a match that starts inside a part already masked through its
  run's end is skipped. 380 KB of one repeated token is masked in well
  under a second (it took 47 s).
- **AC159** (iteration 917; GRAFT-0214) Masking fails closed: every helper
  header value of 8 or more characters is remembered for masking (AC154,
  AC155, AC150), whatever its name, so a credential under a neutral name
  (`X-Pwd: hunter2hunter2`, `X-Gateway-Pass: CorrectHorseBatteryStaple`,
  `X-Passphrase: zebra-violin-orbit-carpet`, `X-Access-Code: 7Hq2pLx9Wz`,
  or a long value of only lower case, only upper case or only digits) is
  masked. Only headers with a known non-secret name are left readable:
  `anthropic-version`, `anthropic-beta`, `openai-beta`, any name ending in
  `-version`, `user-agent`, `accept`, `content-type`, `x-org`,
  `x-organization`, `openai-organization`, `openai-project`, `x-request-id`
  and `x-client-request-id` (without case); even these are masked when
  their value looks like a secret (AC157), and a credential name (AC157)
  is masked under any value. This replaces AC157's rule that a header
  under another name is masked only when its value looks like a secret.
  Within a value, the scheme word is still never masked and words under 8
  characters are not masked on their own. A `Basic` credential is also
  remembered decoded: `user:pass` and each of its parts of 8 or more
  characters.
- **AC160** (GRAFT-0223) An HTTP 401 or 403 error message names the
  provider's own error type when the body gives one and the message does
  not already hold it: `HTTP 403: <message> (error type: <type>)`, from
  `error.type` (Anthropic `permission_error`), `error.status` (Google
  `PERMISSION_DENIED`) or a string `error.code` (`invalid_api_key`); numbers
  and the bare word `error` are not types. An Anthropic stream error event
  of type `authentication_error` or `permission_error` carries it the same
  way. The error kind stays `Auth` for both statuses, so retries and the
  fallback chain (AC110) decide as before.
- **AC161** (GRAFT-0223) The hint after a failed run tells a rejected key
  from a refused request. HTTP 401, or, without a status, key wording
  (`invalid x-api-key`, `incorrect api key`, `api key not valid`,
  `authentication_error`, `unauthorized`, …) gets "the API key was
  rejected". HTTP 403, or, without a status, `permission_error`,
  `PERMISSION_DENIED`, `AccessDenied` or `forbidden`, gets "the provider
  refused this request (HTTP 403, <type>)", naming the type (AC160), and
  says that a rejected key is answered with 401 and what else refuses a
  request (model access, a region or IP block, a gateway or account
  policy); it never says the key was rejected, unless the 403's own text
  names the key.
- **AC162** (GRAFT-0223) A provider that sends no API key (`ollama`,
  `lmstudio`) is never told its key was rejected: a 403 gets a refusal hint
  saying it sends no key and to look for a proxy, firewall, gateway policy
  or a region or IP block; a 401 says the server asked for credentials this
  provider doesn't send, and that `headers_command` can supply them for a
  proxy or gateway.
- **AC163** A model request (every provider, streamed or not, including
  signed Bedrock requests and requests carrying `[provider] headers_command`
  or extra headers, and the Vertex `authorized_user` token refresh) never
  follows an HTTP redirect, to any host: the
  credentials sent (`Authorization`, `x-api-key`, `api-key`,
  `x-goog-api-key`, `x-amz-security-token`, helper headers) stay with the
  configured host. A 3xx answer is an error that is not retried, carries the
  status, and reads "the provider answered <status> redirect to <host>;
  redirects are not followed so credentials stay with the configured host:
  set base_url to the final URL". It names only the `Location` host and
  port (no user info, path or query; a relative `Location` reads "another
  path on the same host") and never a header value.
