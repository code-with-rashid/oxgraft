---
id: GRAFT-0156
title: Quota and billing errors fail fast; long server waits are reported
kind: adopt
status: trial
seam: provider
donor: codewhale
donor_version: "v0.10.4"
license: MIT
origin: clean-room
strategy: ""
opened: 2026-12-08
decided: ""
---

## Observation

Codewhale gives rate-limit retries their own budget, reads `Retry-After` as
seconds or an HTTP date, returns at once when the server asks for a longer
wait than it would make, and never retries quota or billing errors, reading
`insufficient_quota` per provider (billing on OpenAI, a rate limit on
DashScope)
([rate-limit-retries.md](https://github.com/codewhale-hq/Codewhale/blob/v0.10.4/docs/rate-limit-retries.md),
[9d0ac42](https://github.com/codewhale-hq/Codewhale/commit/9d0ac42c569956b3cfd6feb994127b1e13063387),
[159c25f](https://github.com/codewhale-hq/Codewhale/commit/159c25f3299b0ebf71e685e98470b3f41cc2b490)).
Oxgraft treated every 429 as transient (an OpenAI account out of credit was
retried 6 times over about 30 s), parsed only numeric `Retry-After`, and
capped a server's wait at 60 s, retrying a 5-minute limit early.

## Why it matters

A run that can't succeed should end quickly with the real reason ("out of
quota"), not after a minute of misleading `retrying` events; and retrying
before the server's window ends wastes the attempts.

## Hypothesis

Quota errors end the run on the first response with a billing message; a long
`Retry-After` ends it with the wait named; short hints and ordinary 429s are
unchanged (verified by unit and fake-server tests).

## Implementation

- `oxgraft-providers/src/http.rs`: `is_billing_error` (OpenAI's
  `insufficient_quota`; billing phrases for every provider) makes a transient
  status `BadRequest` with "out of quota or credit, not retried";
  `retry_after_ms` parses seconds or an IMF-fixdate.
- `oxgraft-core/src/retry.rs`: a hint longer than `max_wait` returns the error
  at once with "(the server asked to wait N s; not retried)".

SPEC-0001 AC12. Tests: `retry_after_accepts_seconds_and_http_dates`,
`billing_errors_are_recognised`,
`long_server_waits_are_reported_not_retried_early`,
`quota_errors_fail_fast_and_http_date_retry_after_is_read`.

## Evaluation

Behaviour on errors only; the tests are the evidence.

## Decision

Pending.

## Review fixes (2026-12-08, iterations 235 and 237)

Gemini's ordinary per-minute 429 says "You exceeded your current quota, please
check your plan and billing details" and carries a `google.rpc.RetryInfo`
`retryDelay`, so every Gemini rate limit failed fast. A response that says when
to retry (`Retry-After`, or `retryDelay` in the body, now also used as the
delay) is treated as a rate limit, and the quota phrases don't count for the
`gemini` preset; OpenAI's `insufficient_quota` code still fails fast. Tests:
`gemini_rate_limits_with_quota_wording_are_retried`,
`gemini_rate_limits_are_retried_with_the_body_delay`. Also, an HTTP-date
`Retry-After` with a year past 9999 overflowed (a panic in debug builds); such
dates are rejected and the arithmetic is checked
(`retry_after_with_a_huge_year_is_rejected`).

## Review fix (iteration 260)

Review 222 (M5): any retry hint (a `Retry-After` header, or a `retryDelay`
anywhere in the body, now parsed for every provider) switched billing
detection off entirely, so "credit balance is too low" or "out of credits"
with a hint was retried until the retry budget ran out. The hint now
overrides only the quota wording that Gemini also uses for rate limits;
billing wording and OpenAI's `insufficient_quota` fail fast whatever the
hint. SPEC-0001 AC40; test `retry_hints_do_not_hide_billing_errors`.
