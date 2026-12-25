---
name: pemo-tasks
description: "Use when starting a pemo task, running parallel task agents, reviewing their branches, or merging finished work into main."
---

# pemo-tasks

HARD GATE: one task per branch, one writer per branch, one active task per
agent. No git worktrees. `main` changes only through a reviewed merge.

## Current state

| Item | Value |
|---|---|
| Repository | pemo workspace root |
| Queue | `TODO.md`; priorities and gates G1..G36 |
| Task files | `tasks/NN-*.md`; one task per file |
| Requirements | `TZ.md`; contracts in `docs/contracts/`; scenarios in `scenarios/` |
| Integration branch | `main` |
| Worker branch | `task/NN-short-slug` |
| Worktrees | forbidden; branches only |
| Parallelism | tasks with open `depends_on` and disjoint files in separate checkouts; serialized merge queue |

## Task loop

1. **Pick.** Take the first unchecked task in `TODO.md` whose every gate in
   `depends_on` is open. Do not skip a task or start a task while any
   dependency is open or failed. If several tasks are eligible, the controller
   may assign them to different workers; never assign one task twice.
2. **Branch.** From current `main`, create `task/NN-short-slug`. Work only on
   this branch. Do not switch branches in the middle of a task. Never use
   `git worktree`.
3. **Do.** Read the task's TZ basis, `contracts`, referenced scenarios and
   inputs. Record the result card, data flow, request budget, and
   keep/fix/remove list before code. Reject per-item loops where a batch
   operation exists, content-hash source versions, fixture markers in
   production recipes, dead flags, and test-only helper APIs. Implement the
   result and tests. Every bad-path scenario must fail against a wrong
   implementation and pass after the fix. Respect frozen contracts; if a
   conflict blocks the task, record a blocker and stop. Mark subtasks and add
   observed evidence (`command or procedure | observed result | limits`) in
   the task file. Evidence is real, never inferred.
4. **Iterate: 2 to 5 full passes.** Each pass starts from a clean state:
   clean working tree, fresh read of the task/contracts/TZ refs/scenarios,
   clean build and all checks. Check every bad path and invariant, every
   forgotten requirement, and every improvement permitted by the DoD. Record
   the pass result in the task file. Stop when at least 2 consecutive passes
   are clean; continue while findings remain; at 5 passes without a clean
   result mark the task blocked and do not merge it.
5. **Commit.** Commit only task-related changes. Include task ID in the
   commit message. Do not edit `TZ.md`, contracts, scenarios, or criteria to
   fit the code. Do not hide skipped checks.
6. **Review.** An independent reviewer (different agent or session) reviews:
   - all subtasks and every TZ/contract reference;
   - every referenced scenario, with bad paths and invariants;
   - tests run from a clean state and evidence with commands/results/limits;
   - budgets, isolation, security, and no P0/P1 regression;
   - scope limited to this task and no secrets.
   Review ends with `accept` or a numbered `reject` list. The author fixes
   every reject, commits, and repeats the iteration rule. The author never
   approves their own branch.
7. **Merge.** After `accept`, the controller updates `main`, merges the
   branch with `git merge --no-ff task/NN-short-slug`, resolves no hidden
   failures, runs the task checks on the merged tree, marks the task done in
   `TODO.md`, and deletes the branch. Dependent tasks become eligible only
   after this and their other gates are open.

## Parallel workers

- Split work only across tasks whose `depends_on` gates are all open; never
  assign one task to two workers or overlapping owned files.
- Each worker gets a unique branch `task/NN-short-slug` and its own checkout
  (a separate clone/workspace; no shared directory, no worktree).
- Workers never merge or push to `main`. They publish the branch and a
  review request.
- The controller reviews and merges branches one at a time. After another
  branch lands, each remaining branch is rebased on `main`, re-reviewed, and
  its checks re-run before merge.
- A worker that finds a `TZ.md`/contract conflict, missing gate, or ambiguous
  task stops and records a blocker; it does not invent scope.

## Failure modes

| Symptom | Fix |
|---|---|
| Started task with a closed dependency | Stop; finish the dependency first. |
| Started task N+1 before N merged | Stop; finish N, merge N, then resume N+1. |
| Used a git worktree | Remove it; use a branch in a separate checkout. |
| Direct commit or push to `main` | Move the change to a task branch; restore `main`; review and merge properly. |
| Author approved own branch | Re-review in a different session; do not merge yet. |
| Only happy path tested | Add bad-path tests with error outcome and invariants; rerun all passes. |
| Evidence missing or invented | Rerun the command from clean state and record the real result. |
| Branch stale or conflicting | Rebase on latest `main`, rerun all checks, re-review. |
| Gate closed or skipped | Stop; record blocker; do not touch downstream tasks. |
| Two writers on one branch | Stop; one writer takes ownership; other work is discarded or re-issued. |

## Session mistakes

- None yet.

## Scripts

| Script | Use |
|---|---|
| None | Procedure uses git and task files; no repository scripts are required. |

Self-check before yielding: one task, one branch, reviewed, evidence recorded,
merged to `main`, checks green, and the next task not started early.
