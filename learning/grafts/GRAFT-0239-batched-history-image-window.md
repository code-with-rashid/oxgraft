---
id: GRAFT-0239
title: Leave old history images out of requests in batches, down to half a budget, so the cached prefix moves rarely
kind: adopt
status: proposed
seam: context
donor: jcode
donor_version: "v1.11.8"
license: MIT
origin: clean-room
strategy: ""
opened: 2026-12-22
decided: ""
---

## Observation

jcode 1.11.0 ("Smaller screenshot requests", [changelog v1.11.0](https://github.com/1jehuang/jcode/blob/v1.11.8/changelog/v1.11.0.json))
bounds the images a request replays from history, separately from the API's
hard limits ([1893e7b](https://github.com/1jehuang/jcode/commit/1893e7bba0d98e01bd5442a560a626b7612e4afe),
now [compaction/image_history.rs at v1.11.8](https://github.com/1jehuang/jcode/blob/v1.11.8/crates/jcode-base/src/compaction/image_history.rs)):

- A window walks the history in order, counting images and base64 bytes. When
  it passes **20 images or 12 MiB**, the oldest images are dropped **in one
  batch until the window is at half** (10 images, 6 MiB), not one at a time.
  The code comment says why: "Trimming down to half the exceeded limit in
  batches keeps the cached prefix stable between trims."
- Dropped images become a fixed text line ("Older image omitted to keep the
  request small. Reopen the source if needed.").
- It is applied **only to the outgoing request snapshot**; the saved
  transcript keeps every image. Because the window is recomputed from the
  history, a resume replays the same boundaries.
- A new user attachment set, or a single oversized tool screenshot, is
  protected on its first dispatch even if it alone exceeds the window; once
  answered it becomes ordinary history. Omitted images stop counting as full
  images in the compaction estimate.

Read at source level (policy `adapt`); no code is copied, so origin is
clean-room.

## Why it matters

Oxgraft only acts on images at the **API's** limits (SPEC-0001 AC83-AC84,
GRAFT-0181 review fix): the oldest image past 100 per request, and while more
than 20 remain, the oldest over 2000 px, are named in text. Two costs follow:

1. A session that reads screenshots one per turn sends up to 100 images
   (~160k tokens at ~1,600 each) on every request before anything is left out.
2. Once past a limit, each new image pushes exactly one more old image out,
   so the request prefix changes at an early position **every turn**: the
   provider cache misses on everything after the first changed image each
   time. GRAFT-0188 would report these as harness-caused `prefix_changed`
   misses.

## Hypothesis

On an image-heavy task set (UI work reading a screenshot per step, 30+ turns),
an opt-in `history_image_window` (default 20 images / 12 MiB, trim to half)
cuts total input tokens by at least 30% and prompt-cache misses attributed to
image eviction by at least 80% against the current AC84 behaviour, with no
drop in pass rate. Reject if pass rate falls by more than one task, or if
cache reads don't improve (the batch boundary would then be no better than
one-at-a-time).

## Implementation

- Context seam, no seam change: a request-only transform in
  `oxgraft-core` next to the AC84 pass (`image.rs`), run before it; the
  stored history is never edited (append-only rule), as AC84 already does.
- Deterministic from the history alone (count and bytes in order), so
  resume and fork give the same boundaries; images in the current user turn
  and the latest tool batch are protected on first send.
- Omitted images counted as their text line in the context estimate.
- Config: `history_image_window = { images = 20, bytes = "12MiB" }`, off by
  default; `cache_miss` (0188) can confirm the effect.
- Spec: new SPEC-0001 criteria; tests for the batch boundary, protection of
  new attachments, resume determinism and the unchanged stored history.

## Evaluation

| Profile | Tasks | Pass rate | Tokens | Wall time | Notes |
|---|---|---|---|---|---|
| baseline | | | | | |
| default (before) | | | | | |
| with this graft | | | | | |

Needs an image-in-workspace eval set and a vision model (as GRAFT-0181).

## Decision

Pending.
