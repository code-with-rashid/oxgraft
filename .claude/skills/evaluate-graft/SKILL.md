---
name: evaluate-graft
description: Measure a graft's strategy against Oxgraft's current default and baseline profiles and record the evidence. Use when asked to evaluate, benchmark, or decide on GRAFT-NNNN.
---

# Evaluate a graft

1. Confirm the graft is `trial` and its profile exists
   (`profiles/graft-NNNN.toml`, or the named profile the record points to).
2. Choose tasks that test the hypothesis. Use the tasks in `evals/tasks/`
   (tagged by seam); add a focused task there if none fits. agentic-arena
   tasks, once the adapter exists (ROADMAP M4), make results comparable with
   other harnesses.
3. Run the same tasks, same model, same settings, with three profiles:
   `baseline`, `default`, and the graft's. Use `scripts/eval.mjs` as the
   `run-evals` skill describes. Where practical, also run the donor harness
   itself.
4. Record in the graft's **Evaluation** table: tasks, pass rate, tokens,
   wall time, and the exact commands. Include failures, not just averages.
5. Write a recommendation (adopt / keep available / reject) with reasons.
   Set `status: evaluated` only with real-model numbers. Do not set
   `adopted`; a maintainer decides.
6. `pnpm check:repo`, then the `session-handoff` skill.

If no API key is available, the runner reports `blocked` (exit 3): say so in
the record and stop at step 2. Do not invent numbers, and do not present
mock-model runs as evidence.
