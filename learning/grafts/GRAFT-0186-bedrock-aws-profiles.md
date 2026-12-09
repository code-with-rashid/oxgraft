---
id: GRAFT-0186
title: Read static keys and region from AWS profiles for Bedrock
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

Claude Code on Amazon Bedrock honours `AWS_PROFILE` and the standard AWS
config and credentials files, not only the environment variables
([Claude Code on Amazon Bedrock](https://code.claude.com/docs/en/amazon-bedrock),
credentials section). The file format, the file locations
(`AWS_SHARED_CREDENTIALS_FILE`, `AWS_CONFIG_FILE`, `~/.aws/…`), the
`[profile NAME]` section form of the config file and the per-profile
precedence (assumed role and web identity before static keys, static keys
before SSO and `credential_process`) are AWS's public documentation ("Shared
config and credentials files" in the AWS SDKs and Tools Reference Guide).

Claude Code's policy is `reference`: only public docs were used, so the
origin is clean-room. No harness code was read.

Oxgraft (verified in `bedrock.rs` `from_env` before this change) read only the
environment and said "profiles, SSO and instance roles are not read", so a
user whose keys live in `~/.aws/credentials`, the AWS CLI's default after
`aws configure`, had to export them by hand first.

## Why it matters

`aws configure` writes the keys to `~/.aws/credentials` and the region to
`~/.aws/config`; most AWS users never set the variables. Failing with "no AWS
credentials" when `aws s3 ls` works is the first thing a Bedrock user hits.

## Hypothesis

Users with keys in the shared files start a Bedrock run without exporting
anything, and profiles Oxgraft can't honour (SSO, `credential_process`,
assumed roles) fail before any request with an error naming the setting and
the export command, never a request signed as another identity. Measured by
the unit tests (SPEC-0001 AC87-AC92) and, with an AWS account, a run with
only `~/.aws/credentials` set up.

## Implementation

Provider change only (SPEC-0001 AC87-AC92); no seam, core or dependency
change, so no ADR.

- `crates/oxgraft-providers/src/awsfiles.rs`: a strict parser for the AWS
  file format (sections, `key = value`, `#`/`;` comments whole-line or after
  whitespace, case-insensitive keys, indented continuation lines skipped;
  errors name the file and line, never the line's text) and profile lookup:
  `AWS_PROFILE` else `default`, `[NAME]` in the credentials file,
  `[profile NAME]`/`[default]` in the config file, credentials file winning
  per setting; `~` in the path variables is expanded.
- `bedrock.rs`: `from_env` goes through `from_lookup` (an environment
  closure, so tests use temp files without touching the process
  environment). With no keys in the environment it takes the profile's
  static keys and session token; the region falls back to the profile's
  `region` in the config file. `role_arn`/`web_identity_token_file` are
  refused even beside keys (the AWS tools would use the role); `sso_*`,
  `credential_process` and `login_session` without keys are refused by name;
  `credential_process` is never run. A missing named profile is an error; a
  missing default profile keeps the "no AWS credentials" error, which now also
  names the files. The auth hint names the profile the keys came from.
- Secret masking: keys and session tokens read from the files are recorded
  (`bedrock::file_secrets`) and added to the CLI's masked set
  (`oxgraft-cli/src/secrets.rs`), as fetched Vertex tokens are.
- `oxgraft models` footnote and docs/usage.md "Claude on Amazon Bedrock".

Not supported (refused with the export hint): SSO, `credential_process`,
assumed roles, web identity, instance and container roles.
`AWS_DEFAULT_PROFILE` is read since review fix 353.

## Evaluation

| Profile | Tasks | Pass rate | Tokens | Wall time | Notes |
|---|---|---|---|---|---|
| baseline | | | | | |
| default (before) | | | | | |
| with this graft | | | | | |

Not yet run against Bedrock: needs an AWS account with model access. Unit
tests: `cargo test -p oxgraft-providers -- bedrock awsfiles`.

## Decision

Pending.

## Review fix (iteration 352)

A profile could sign as another identity than the AWS tools use: SSO in
`[profile work]` of the config file beside static keys in `[work]` of the
credentials file (the AWS CLI uses SSO), or `credential_process` beside keys
in the config file (the CLI runs the process). Settings now follow botocore's
order within a profile: `sso_*` (now also `sso_region`) and `login_session`
are refused even with keys, like `role_arn`; `credential_process` is refused
unless the keys come from the credentials file. The key id, secret and token
come from one file (the credentials file when it has a key, else the config
file), never mixed (SPEC-0001 AC97, amends AC89). Test:
`profiles_resolve_to_the_identity_the_aws_tools_use`.

## Review fix (iteration 353)

`AWS_DEFAULT_PROFILE` was ignored: with `AWS_DEFAULT_PROFILE=prod` and a
`[default]` profile, Oxgraft signed as `default` (possibly another account)
where the AWS tools use `prod`. It now names the profile when `AWS_PROFILE` is
unset; both set to different profiles is a configuration error naming both,
since botocore and the CLI docs disagree on which wins (SPEC-0001 AC98). Test:
`aws_default_profile_is_honoured`.

## Review fix (iteration 356)

The parser was laxer than botocore's and could read a file differently from
the AWS tools: `secret = abc ;x` lost `;x` (botocore has no inline comments),
repeated sections merged and repeated keys took the last value (botocore
errors), and `[default]` beside `[profile default]` in the config file was
merged. Now `#`/`;` after a value is part of it; repeated sections or keys,
`key: value`, multi-line values, `[DEFAULT]` and two config sections naming
one profile are configuration errors naming the file and line (SPEC-0001
AC100, amends AC88, whose "as the AWS CLI reads it" is now "refusing what it
would read differently"). Keys mixed across the two files were fixed with
iteration 352 (AC97). Test: `parsing_matches_botocore`; `parses_the_aws_file_format`
and `comments_and_malformed_files` updated.

## Review fix (iteration 357)

The process-wide set of file secrets kept only the last 8, and the Bedrock
tests read more than that in parallel, so the masking assertion in
`a_named_profile_and_the_config_profile_form` could flake (and a long
session reading many profiles could stop masking an older one still in use).
The bound is now 64 (SPEC-0001 AC101). Test: `file_secrets_outlast_other_profiles`.

## Review fix (iteration 363)

Two more differences from botocore: section names were trimmed, so
`[ default ]` was read as the default profile though botocore (which keeps
the spaces) would not, and the legacy `aws_security_token` was ignored though
botocore reads it as the session token when `aws_session_token` is absent, so
temporary keys were signed without their token. A section name with spaces
around it is now refused with its file and line (SPEC-0001 AC103), and
`aws_security_token` is read (and masked) when `aws_session_token` is absent
(SPEC-0001 AC102). Tests: `the_legacy_security_token_is_read`,
`a_section_name_with_spaces_around_it_is_refused`; `parses_the_aws_file_format`
updated.

## Review fix (iteration 367)

Fix 363 had `aws_session_token` win over the legacy `aws_security_token`, but
botocore's shared-file providers look the token up in the order
`aws_security_token`, `aws_session_token`, so the AWS CLI signs with the
legacy one, while the other SDKs read only `aws_session_token`. With both set
to different values there is no answer that matches every AWS tool, so the
profile is now refused as ambiguous (fail closed), naming the two keys but not
their values; the same value under both names is still used (SPEC-0001 AC104,
AC102 amended). Test: `the_legacy_security_token_is_read` extended.
