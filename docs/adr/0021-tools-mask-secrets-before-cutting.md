---
status: accepted
date: 2026-12-09
---

# ADR 0021: Tools mask known secrets before they cut or save output

## Context

GRAFT-0145 promises that known secret values never enter the history
(SPEC-0003 AC22, AC93, AC94). Core masks a tool's *final* `ToolOutput.content`
(`agent.rs`, after `tool.run`). But tools cut their output first:

- `oxgraft_tools::util::truncate` keeps a head and a tail (SPEC-0002 AC3);
- `spill_as` clips preview lines at 1,000 characters, and `read` clips lines
  at `MAX_LINE_CHARS` (2,000);
- `bash` streams output into a bounded head/tail buffer and, as it arrives,
  into `.oxgraft/outputs/<stamp>-<tool>.txt` (up to 256 MiB); it never holds
  the whole output in memory.

A secret that spans a cut is split into pieces; neither equals the secret, so
`Secrets::mask` matches nothing and the visible piece (up to the whole secret
minus one character) reaches the model, the events and the saved session.
Review `review-core` finding 3 reproduced it: a 42-character key at offset 40
of a 282-character output cut to 100 characters shows its first 20 characters.
The full output saved under `.oxgraft/outputs/` is not masked at all: `read`
masks it when the model reads it back, but the file stays on disk in
cleartext.

Core cannot fix this alone: it never sees the uncut text (bash doesn't even
keep it), and `ToolContext` (in `oxgraft-seams`) carries no masker. Core must
not depend on `oxgraft-tools`. `oxgraft-seams` changes only with an ADR.

## Options

1. **Core masks fragments next to cut markers.** Mask any prefix/suffix of a
   secret (>= `MIN_SECRET_LEN`) adjacent to `[... characters truncated]`,
   `[line clipped]` or `[line truncated]`. No seam change, but core parses
   tool text by marker strings, misses tools that cut differently (MCP,
   custom tools, `bash`'s own buffer), still shows fragments shorter than the
   threshold, and leaves the saved file in cleartext. Rejected.
2. **Tools return the uncut text** (`ToolOutput.raw`) and core cuts. Breaks
   for `bash`, which streams to disk and bounds memory on purpose; doubles
   memory for every large output. Rejected.
3. **A masker in `ToolContext`.** Core passes its `Secrets` as a trait
   object; tools mask before any cut and before writing a saved output
   (streaming tools use a stream masker, which already matches whole-text
   masking for any chunking, SPEC-0003 AC94). Additive and tool-agnostic.
4. **A process-global hook in `oxgraft-tools`** that the CLI sets from its
   `Secrets`. No seam change, but global state shared by every agent and
   test in a process, and per-agent `AgentConfig.secrets` would be ignored.
   Rejected.

## Decision

Accepted by the maintainer on 2026-12-12.

Option 3.

- `oxgraft-seams` gains a trait, no new dependency:

  ```rust
  /// Hides known secret values in tool output (ADR 0021, GRAFT-0145).
  pub trait SecretMask: Send + Sync {
      /// `text` with every known secret replaced by `<secret-hidden>`.
      fn mask(&self, text: &str) -> String;
      /// A masker for text that arrives in chunks: what `push` returns,
      /// followed by `finish`, equals `mask` of the whole text.
      fn stream(&self) -> Box<dyn SecretStream>;
  }
  pub trait SecretStream: Send {
      fn push(&mut self, chunk: &str) -> String;
      fn finish(&mut self) -> String;
  }
  ```

- `ToolContext` gains `mask: Option<&'a dyn SecretMask>`; core sets it from
  `AgentConfig.secrets` (`Secrets` / `StreamMasker` implement the traits).
  Every existing `ToolContext { .. }` literal (about ten) adds `mask: None`.
- `util::truncate`/`spill_as`/`cap_output`/`untrusted_output`, `read`'s line
  clip and `ls` mask the full text before cutting, and `save_output` writes
  the masked text. `bash` passes each decoded chunk through a stream masker
  before it enters the head/tail buffer and the spill file (masking before
  the byte cap; the cap then counts masked bytes).
- Core keeps masking the final content too (defence in depth; idempotent,
  since `<secret-hidden>` contains no secret).
- With `mask: None` (tests, `--ephemeral` paths that don't set it) behaviour
  is unchanged. The event protocol is unchanged.

## Consequences

- One more borrowed field in `ToolContext`; tools that don't cut ignore it.
- MCP and custom tools that truncate on their own side still can't be
  helped; their output is masked whole by core as today.
- Masking runs once more per large output (linear in its size).
- New acceptance criteria (SPEC-0003): a secret spanning a head/tail cut, a
  clipped line, or a `bash` chunk boundary shows no fragment of itself; the
  saved full output holds `<secret-hidden>`, not the secret. Test:
  `oxgraft_tools::util::truncate` of an output with a key at the cut, masked
  through the context, shows no prefix of the key (review-core finding 3).

## Amendment (iteration 947)

The marker moves to the seam as `oxgraft_seams::SECRET_PLACEHOLDER` (core's
`secrets::PLACEHOLDER` is that constant), so tools can name it without
depending on core: `write` and `edit` refuse to add it to a file, since the
real secret can't be written back through it (SPEC-0002 AC141). A constant,
not a trait change; no new dependency.
