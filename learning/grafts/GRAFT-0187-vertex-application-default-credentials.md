---
id: GRAFT-0187
title: Read Google Application Default Credentials for Vertex AI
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

Claude Code on Vertex AI authenticates with Google's standard credentials
chain: its docs
([Claude Code on Google Vertex AI](https://code.claude.com/docs/en/google-vertex-ai))
have the user run `gcloud auth application-default login` (or point
`GOOGLE_APPLICATION_CREDENTIALS` at a credentials file) and pick the
credentials up from there, through Google's auth library. Google documents the
file format and lookup order publicly
([How Application Default Credentials works](https://cloud.google.com/docs/authentication/application-default-credentials)):
`GOOGLE_APPLICATION_CREDENTIALS`, then gcloud's well-known file
(`$CLOUDSDK_CONFIG` or `~/.config/gcloud`, `%APPDATA%\gcloud` on Windows,
`application_default_credentials.json`); a file of type `authorized_user`
holds an OAuth client id and secret and a refresh token, exchanged at
`https://oauth2.googleapis.com/token` with `grant_type=refresh_token`
(RFC 6749 section 6) for an access token with an `expires_in`.

Oxgraft's Vertex provider (GRAFT-0183) took a token only from
`GOOGLE_OAUTH_ACCESS_TOKEN` / `VERTEX_ACCESS_TOKEN` or by running
`gcloud auth print-access-token`, and documented ADC as not read. A user who
followed Claude Code's (and Google's) setup with
`gcloud auth application-default login` only, or who has no gcloud CLI on the
machine at all (a container with a mounted ADC file), could not use it.

Claude Code's policy is `reference`: only its public docs and Google's public
documentation were used, so the origin is clean-room. No other harness's code
or Google's client libraries' source was read for this graft.

## Why it matters

ADC is how Google tells every tool to authenticate, and it is the setup
Claude Code's own Vertex docs walk through. Without it, Oxgraft needs either
a token pasted into the environment (expires in an hour) or a full gcloud
install, and a user switching from Claude Code hits a "no Google access
token" error with credentials that work everywhere else.

## Hypothesis

With only `gcloud auth application-default login` done (no token variable,
gcloud not on `PATH`), `oxgraft run --model vertex/<id>` succeeds, and a
session longer than an hour does not fail on an expired token (cache until
five minutes before `expires_in`, one refresh after a 401). Measure: the eval
set on one Vertex model in a container with only the ADC file mounted,
including one session over an hour; count runs failing with `provider:
vertex` auth errors (target 0), and compare the pass rate with the
gcloud-token setup (expect equal).

## Implementation

`crates/oxgraft-providers/src/vertex.rs` (SPEC-0001 AC93-AC96); no seam or
core change, so no ADR, and no new dependency.

- New token source `AuthorizedUser` between the token variables and gcloud.
  `GOOGLE_APPLICATION_CREDENTIALS` wins; else the well-known file (only from
  an absolute directory).
- Fail closed: a `GOOGLE_APPLICATION_CREDENTIALS` file that is missing,
  invalid, incomplete or of another type (`service_account` needs RS256 JWT
  signing, `external_account` and `impersonated_service_account` need STS or
  IAM calls; none are implemented) is a configuration error naming the type
  and suggesting `GOOGLE_OAUTH_ACCESS_TOKEN` or gcloud, never a quiet switch
  to another identity. A well-known file of another type is skipped and
  gcloud is tried, as before.
- The refresh is a form-encoded POST through the shared HTTP client (30 s
  timeout); the token is cached until `expires_in` minus five minutes (or
  half, for short-lived tokens), refreshed when due and once after a 401 from
  Vertex, sharing the gcloud path's retry. Refusals (`invalid_grant`) are auth
  errors saying to run `gcloud auth application-default login` again; 5xx and
  network errors stay transient.
- Secrets: the refresh token and client secret join the masked set when the
  file is read (kept for the process, unlike the last-four list of fetched
  tokens), fetched access tokens as before (`vertex::fetched_tokens`). No
  error message or `Debug` output includes them.
- The token endpoint is a constructor argument (`Vertex::with_credentials_file`),
  not an environment variable, so tests use a local fake server and a
  workspace can't redirect the refresh token.
- `oxgraft models` note and docs/usage.md updated.

Not done: `quota_project_id` (`x-goog-user-project`) is not sent (Vertex
bills the project in the URL); service-account keys (would need RSA signing,
no new dependency allowed), workload identity federation and impersonation;
the metadata server on GCE/GKE.

Tests: vertex `the_well_known_adc_file_follows_gcloud`,
`application_default_credentials_are_chosen_or_refused`; platforms_fake
`vertex_refreshes_application_default_credentials`,
`vertex_adc_tokens_expire_and_refusals_are_clear`.

## Evaluation

| Profile | Tasks | Pass rate | Tokens | Wall time | Notes |
|---|---|---|---|---|---|
| baseline | | | | | |
| default (before) | | | | | |
| with this graft | | | | | |

Not yet run: needs a Google Cloud project with a Claude model enabled and an
ADC login. Unit and fake-server tests: `cargo test -p oxgraft-providers`.

## Decision

Pending.

## Review fix (iteration 354)

A token endpoint answering a huge `expires_in` (`u64::MAX`) panicked the
provider (`Instant + Duration` overflow). `expires_in` is now capped at an
hour, what Google issues for user credentials, and the cache deadline uses
`checked_add` (SPEC-0001 AC99). Test: `vertex_adc_huge_expiry_is_capped`.

## Review fix (iteration 357)

Docs only: docs/usage.md now says a well-known ADC file wins over gcloud's
logged-in account (a stale file for another account means acting as that
account; revoke or log in again when switching) and that a malformed
well-known file is skipped.
