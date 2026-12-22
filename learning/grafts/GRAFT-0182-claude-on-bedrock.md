---
id: GRAFT-0182
title: Run Claude through Amazon Bedrock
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

Claude Code runs on Amazon Bedrock as well as the Anthropic API: its docs
([Claude Code on Amazon Bedrock](https://code.claude.com/docs/en/amazon-bedrock))
switch it with an environment variable, take credentials from the standard AWS
variables (`AWS_ACCESS_KEY_ID`, `AWS_SECRET_ACCESS_KEY`, `AWS_SESSION_TOKEN`)
or a Bedrock API key in `AWS_BEARER_TOKEN_BEDROCK`, require `AWS_REGION`,
accept cross-region inference profile ids (`us.anthropic.…`) and ARNs as the
model, and let a gateway replace the endpoint (`ANTHROPIC_BEDROCK_BASE_URL`).
OpenCode, Codex and Hermes Agent list Bedrock among their providers
(`learning/harnesses/*.md`, provider rows), and aider reaches it through
litellm.

The wire format is AWS's public API reference: `InvokeModel` and
`InvokeModelWithResponseStream` on `bedrock-runtime.<region>.amazonaws.com`,
the Anthropic Messages body with `anthropic_version: "bedrock-2023-05-31"` and
the model in the URL, Signature Version 4 signing, and the
`application/vnd.amazon.eventstream` binary framing for the stream.

Claude Code's policy is `reference`: only its public docs were used, so the
origin is clean-room. No other harness's code was read for this graft.

## Why it matters

Many teams can only use models through their cloud account: billing,
data-residency and procurement go through AWS, and an Anthropic API key is not
an option. Without Bedrock, Oxgraft is unusable for them, while Claude Code and
OpenCode work. Pointing Oxgraft at an OpenAI-compatible gateway in front of
Bedrock loses thinking blocks, prompt caching and the native tool format.

## Hypothesis

With AWS credentials and a Bedrock-enabled Claude model, `oxgraft run --model
bedrock/<id>` completes the eval tasks at the same pass rate as
`anthropic/<same model>` (same body, same parser), with cache reads reported
from the second turn on, and no run fails on signing or stream decoding.
Measure: the eval set on one Bedrock model and its first-party equivalent;
count runs failing with `provider: bedrock` protocol or auth errors (target 0).

## Implementation

Provider `bedrock` in `crates/oxgraft-providers` (SPEC-0001 AC60-AC69); no
seam or core change, so no ADR.

- `bedrock.rs`: model string `bedrock/<id>` or `bedrock:<id>`; credentials and
  region from the environment (bearer key wins); endpoint override; body from
  `anthropic::platform_body` (shared with GRAFT-0183): the Anthropic body
  without `model`, with `anthropic_version`, explicit `cache_control`
  breakpoints instead of the first-party top-level field, no server-side
  fallbacks; thinking blocks tagged `bedrock` so they only go back to Bedrock.
  `anthropic::base_model_id` finds the Claude name inside an id or ARN for the
  thinking and image checks.
- `sigv4.rs`: header signing (canonical request, string to sign, derived key),
  canonical URI double-encoding for the `:` in model ids; tested against AWS's
  documented IAM example and the test suite's `get-vanilla`/`post-vanilla`.
- `crypto.rs`: SHA-256, HMAC-SHA256 and CRC-32 written in-crate (tested with
  FIPS 180-4, RFC 4231 and the CRC-32 check value) instead of adding `sha2`
  and `hmac`: about 100 lines with published vectors, no new dependencies, no
  `NOTICE` entry, no lockfile churn.
- `eventstream.rs`: minimal event-stream decoder (prelude and message CRC
  checks, header types, 16 MiB cap), tested with AWS's `empty_message` vector.
- `http.rs`: requests send pre-serialized bytes (a signature covers the exact
  body), `post_stream` returns the raw body for binary streams, and AWS's
  `Message` error field is read.
- CLI: `oxgraft models` row; secret masking adds `AWS_SECRET_ACCESS_KEY`,
  `AWS_SESSION_TOKEN`, `AWS_BEARER_TOKEN_BEDROCK`. Docs: docs/usage.md
  "Claude on Amazon Bedrock".

Not supported (documented): `~/.aws` profiles (static keys since GRAFT-0186), SSO, `credential_process`,
instance and container roles (export them with `aws configure
export-credentials --format env`); application inference profile ARNs hide the
model, so thinking is not requested and images are refused; Bedrock's
`anthropic_beta` list is not sent. Never the default model.

## Evaluation

| Profile | Tasks | Pass rate | Tokens | Wall time | Notes |
|---|---|---|---|---|---|
| baseline | | | | | |
| default (before) | | | | | |
| with this graft | | | | | |

Not yet run: needs an AWS account with Bedrock model access. Unit and
fake-server tests: `cargo test -p oxgraft-providers`.

## Decision

Pending.
