---
id: GRAFT-0183
title: Run Claude through Google Vertex AI
kind: adopt
status: trial
seam: provider
donor: claude-code
donor_version: "v2.1.339"
license: proprietary
origin: clean-room
strategy: ""
opened: 2026-12-08
decided: ""
---

## Observation

Claude Code runs on Google Vertex AI as well as the Anthropic API: its docs
([Claude Code on Google Vertex AI](https://code.claude.com/docs/en/google-vertex-ai))
switch it with an environment variable, take the project from
`ANTHROPIC_VERTEX_PROJECT_ID` and the region from `CLOUD_ML_REGION` (`global`
or a region), authenticate with the user's gcloud credentials, and let a
gateway replace the endpoint (`ANTHROPIC_VERTEX_BASE_URL`). Codex 0.174 added
guided Vertex AI setup and Gemini CLI and ForgeCode use Vertex as well
(`learning/harnesses/*.md`, provider rows); aider reaches it through litellm.

The wire format is Google's public reference for Anthropic models on Vertex
AI: `rawPredict` and `streamRawPredict` on
`projects/{project}/locations/{region}/publishers/anthropic/models/{model}`,
the Anthropic Messages body with `anthropic_version: "vertex-2023-10-16"` and
the model in the URL, an OAuth bearer token, and the Anthropic server-sent
events for the stream.

Claude Code's policy is `reference`: only its public docs were used, so the
origin is clean-room. No other harness's code was read for this graft.

## Why it matters

Teams whose models must go through their Google Cloud project (billing,
quotas, data residency, VPC Service Controls) cannot use an Anthropic API
key. Without Vertex, Oxgraft is unusable for them while Claude Code works.
Calling Claude through Vertex's OpenAI-compatible endpoint instead would lose
thinking blocks, prompt caching and the native tool format.

## Hypothesis

With a project that has a Claude model enabled, `oxgraft run --model
vertex/<id>` completes the eval tasks at the same pass rate as
`anthropic/<same model>` (same body and parser), with cache reads reported
from the second turn on, and no run fails because the gcloud token expired
mid-session (the 45-minute cache plus one re-fetch after a 401). Measure: the
eval set on one Vertex model and its first-party equivalent, including one
session longer than an hour; count runs failing with `provider: vertex` auth
errors (target 0).

## Implementation

Provider `vertex` in `crates/oxgraft-providers/src/vertex.rs` (SPEC-0001
AC70-AC79); no seam or core change, so no ADR.

- Model string `vertex/<id>` or `vertex:<id>`; URL from project, region
  (`global` uses `aiplatform.googleapis.com`) and the encoded model id; body
  from `anthropic::platform_body` (GRAFT-0182) with the Vertex
  `anthropic_version`; `"stream": true` and the shared SSE parser when
  streaming. Thinking blocks are tagged `vertex`, so after `/model` they go
  back only to Vertex.
- Token: `GOOGLE_OAUTH_ACCESS_TOKEN` / `VERTEX_ACCESS_TOKEN`, else
  `gcloud auth print-access-token` run lazily (doctor stays fast), with a 30 s
  timeout that kills it, its stderr in the error, output checked to be one
  header-safe line, cached 45 minutes, fetched again once after a 401. A
  fetched token is added to the secret-masking set
  (`vertex::fetched_tokens`, read by the CLI's secrets source).
- Errors: the shared HTTP mapping (Google `RetryInfo` delay already honoured);
  hints on 401/403 (token, API, Model Garden) and 404 (model id, region).
- CLI: `oxgraft models` row. Docs: docs/usage.md "Claude on Google Vertex AI".

Not supported (documented): service-account key files and Application Default
Credentials (no JWT signing; activate the account in gcloud or pass a token;
ADC of type `authorized_user` was added later by GRAFT-0187),
config-file keys for project and region (environment only), Vertex's
`anthropic_beta` list. Never the default model.

## Evaluation

| Profile | Tasks | Pass rate | Tokens | Wall time | Notes |
|---|---|---|---|---|---|
| baseline | | | | | |
| default (before) | | | | | |
| with this graft | | | | | |

Not yet run: needs a Google Cloud project with a Claude model enabled. Unit
and fake-server tests: `cargo test -p oxgraft-providers`.

## Decision

Pending.

## Review fix (iteration 335)

`gcloud` was found by a plain `PATH` lookup and run unsandboxed, in the
workspace, with the full environment: a sandboxed command could plant
`./gcloud` (picked through an empty or `.` `PATH` entry) or `.venv/bin/gcloud`
(or the `python3` gcloud falls back to) and have it run unconfined with every
secret at the next token fetch. gcloud is now taken only from a trusted
location (absolute, outside the workspace, owned by root or the user and not
group- or world-writable all the way up; checked again before each run), and
runs in the home directory with secrets removed and a `PATH` of trusted
directories only. With no trusted gcloud the provider refuses to build and
suggests `GOOGLE_OAUTH_ACCESS_TOKEN` (SPEC-0001 AC80, AC81). Tests:
`only_a_trusted_gcloud_is_found`, `the_token_command_environment_has_no_secrets`,
`the_token_command_runs_outside_the_workspace`, `gcloud_is_rechecked_before_each_run`.

## Review fix (iteration 345)

The trusted-gcloud lookup returned the canonical path and ran it, which
breaks snap installs: `/snap/bin/gcloud` is a link to `/usr/bin/snap`, which
dispatches on `argv[0]`, so Oxgraft ran `snap auth print-access-token`. The
lookup now keeps the path as found; each run re-checks it, runs the checked
canonical file, and on Unix passes the found path as `argv[0]`
(`CommandExt::arg0`) (SPEC-0001 AC85). Test: vertex
`a_linked_gcloud_runs_under_its_own_name`.

## Review note (iteration 348)

On Windows the trusted-gcloud check is location-only: owner and permission
bits are not read without new dependencies, so `owned_safely` only checks
that the path exists. A `gcloud.cmd` outside the workspace in a directory
other users can write to is not refused there; `GOOGLE_OAUTH_ACCESS_TOKEN`
avoids running it. Documented as SPEC-0001 AC86; reading Windows ACLs is
left for later.
