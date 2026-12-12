---
name: run-evals
description: Run Oxgraft's eval tasks with a real model against several profiles and record the numbers in a graft record. Use when asked to run evals, benchmark profiles, or produce evidence that moves a graft from trial to evaluated.
---

# Run evals and record them

Reference: `docs/evaluation.md`. The runner is `scripts/eval.mjs`; the tasks
are in `evals/tasks/`.

1. **Check the runner offline first.** `pnpm eval:smoke` must pass (mock
   model, no key). If it fails, fix that before spending tokens.
2. **Pick profiles.** Always `baseline` and `default`, plus the graft's
   profile (the graft record's `strategy` names it; the profile is
   `profiles/graft-NNNN.toml` or a named one such as `tolerant`). The graft's
   profile must differ from `default` only in the strategy under test.
3. **Pick tasks** whose tags match the hypothesis (`edit` for edit formats,
   `long-context` for context strategies, `shell` for shell tools). Running
   all of them is fine and catches regressions elsewhere. If no task tests
   the hypothesis, add one (see "The tasks" in `docs/evaluation.md`), with a
   check that fails on the untouched setup and a `mock.json`, and run the
   smoke test again.
4. **Run with a real model**, same model and settings for every profile,
   `--repeat 3` or more:

   ```sh
   cargo build -p oxgraft
   node scripts/eval.mjs --profiles baseline,default,tolerant --graft tolerant \
     --model sonnet --repeat 3 --json /tmp/graft-0015.json
   ```

   - Exit `3` with `blocked: no API key ...` means no key for that provider
     is set. Report "blocked" and stop: do not invent numbers, and do not
     substitute the mock model. The mock model is scripted and proves only
     that the runner works.
   - Exit `2` is a setup problem (unknown profile, missing binary).
   - Use `--keep` to inspect a failure (`events.jsonl`, `check.txt`).
5. **Record.** In the graft record:
   - replace the Evaluation table with the printed summary table (the
     `--graft` option gives the rows the labels the template and
     `check-learning.mjs` expect), and paste the per-task table, the failure
     list and the command below it;
   - name the model, the Oxgraft commit and the date (the first line of the
     output has them);
   - write what the numbers say, including where the graft lost. A
     difference of one task in 24 runs is noise; say so.
6. **Status.** Set `status: evaluated` only when real-model numbers are in
   the table. Never set `adopted` and never edit `profiles/default.toml`: a
   maintainer decides that from your numbers. Write a recommendation (adopt,
   keep available, reject) with reasons.
7. Log the run in `learning/iterations.md`, `pnpm check:repo`, then follow
   the `session-handoff` skill.
