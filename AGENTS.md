# AGENTS.md -- pemo (perpetuum mobile)

pemo (perpetuum mobile) is an SDK for autonomous agent development. This
repository holds the requirements, task queue, acceptance scenarios, scouted
external-system data, frozen contracts, and implementation.

## Authority and reading order

Read in this order before any change:

1. `AGENTS.md` -- working rules and repository map.
2. `TZ.md` -- the product contract and acceptance criteria.
3. `docs/contracts/` -- frozen cross-component contracts and limits.
4. `TODO.md` -- task queue, gates, and parallel branches.
5. The selected `tasks/NN-*.md` -- one task per file, its dependencies,
   contracts, DoD, and scenarios.
6. Referenced `scenarios/*.feature` and relevant `info/` data.

`TZ.md` wins over a task file; a task file wins over an assumption. Never edit
`TZ.md`, a scenario, a contract, or a criterion to make a check pass. If a
task is ambiguous or conflicts with `TZ.md` or a contract, record the blocker
in the task file and stop; do not invent a weaker requirement.

## Ideal repository structure

```text
/
├── AGENTS.md                 this file
├── 00_index.md               short entry point
├── TZ.md                     product contract: FR, NFR, budgets, gates
├── TODO.md                   ordered queue, dependencies, bad-path gates
├── tasks/                    one task per file, subtasks and evidence
├── scenarios/                English Gherkin acceptance scenarios
├── info/                     scouted external versions, samples, mock targets
├── docs/
│   ├── contracts/            frozen interfaces, limits, mock wire, fixtures
│   └── p0-acceptance-report.md
├── crates/                   Rust workspace
│   ├── pemo-core/            IDs, errors, shared typed primitives
│   ├── pemo-orchestrator/    job/step API, executors, migrations
│   ├── pemo-connector/       connector SDK and sync runtime
│   ├── pemo-connector-build/ manifest code generator
│   ├── pemo-runner/          recipe and durable step runtime
│   ├── pemo-mocks/           multi-host mock suite
│   └── connectors/           concrete GitLab and LLM connectors
├── recipes/                  concrete runner recipes, starting with llm-docs
├── deploy/
│   ├── compose/              local Compose stack with hard caps
│   ├── k8s/                  Kubernetes manifests, quotas, RBAC, policies
│   └── images/               runtime and recipe image definitions
├── tests/
│   ├── fixtures/             fixture repositories for use cases
│   └── e2e/                  cross-component scenario tests
├── scripts/                  local helper scripts
└── .omp/skills/pemo-tasks/   local task-orchestration skill
```

Rules for the tree:

- `tasks/` is the only task queue; do not create alternative plans.
- `TZ.md` is the only requirements source; task files cite its sections and
  FR/NFR IDs.
- `docs/contracts/` is the frozen interface layer; a task lists its input
  contracts in `contracts:` and outputs in `contracts_out:`.
- `scenarios/` is the English acceptance language; tests are written from it.
- `info/` is read-only evidence: versions, samples, mock targets. No secrets.
- Code is a Rust workspace; generated artifacts are not hand-edited.
- Build artifacts, secrets, credentials, and local dumps never enter git.
- A task may add files only where its result needs them. No unused stubs.

## Mandatory gates after owner review (2026-12-24)

Owner remarks are tracked in `docs/remarks.md`; an open remark related to a
task blocks that task from closing. `docs/rework-audit.md` records the audit
of reopened tasks 01--14 and 21.

Before implementation starts, every task must record:

1. An RDD result card and a MA check against the request (run when the
   managed MA scripts are available; if unavailable, record why).
2. A data-flow diagram naming the owner of every read, write, and snapshot.
3. An external request budget: exact connector/LLM calls per trigger and per
   job. Per-file or per-item loops are rejected when Git metadata, a batch
   operation, or a bulk mutation exists.
4. A bad-path test plan; each bad-path test must fail against a wrong or
   missing implementation before the fix passes it.
5. An overengineering keep/fix/remove list with dead flags, fields, helpers,
   test-only APIs, and mock-only shortcuts named explicitly.

Implementation is forbidden while an audit finding or owner remark is open.
Green unit tests against mocks are not completion: the owner-visible flow,
request counts, real content path, contracts, budgets, and independent
review must be verified. A task is done only after the audit against its
result card passes; the author never approves their own branch.

Review checklist (reject the branch if any line is false):

- [ ] RDD card, MA check, data-flow diagram, and request budget exist.
- [ ] Bad-path tests were observed failing before the fix; no test narrows an
      invariant to pass.
- [ ] Keep/fix/remove list is closed; no dead flags, fields, helpers, or
      mock-only product shortcuts remain.
- [ ] Contracts, budgets, isolation, idempotency, and stale/race paths match
      TZ section 11 and `docs/contracts/`.
- [ ] Observed commands, outputs, limits, and independent review are recorded.

## How to work

An empty session takes the first unchecked task in `TODO.md` whose
`depends_on` gates are all open. It does not skip a task, does not open a
downstream gate, and works on one task per branch.

For the selected task:

1. Read its TZ basis, contracts, referenced scenarios, inputs, and every
   required bad path and invariant.
2. Work on a branch `task/NN-short-slug` created from `main`. No git worktrees.
3. Implement the required result and tests. Every bad-path scenario must fail
   against a wrong implementation before the correct one passes.
4. Run the task iteration loop: 2 to 5 full passes per task. Each pass starts
   from a clean state, re-reads the task, contracts, and TZ refs, re-runs all
   checks, and verifies every bad path and invariant, every forgotten item,
   and every improvement allowed by the DoD. Record each pass result.
   - At least 2 clean passes are required before review.
   - More than 2 passes are used while findings remain.
   - At 5 passes without a clean result, mark the task blocked; never merge it.
5. Commit only task-related changes with the task ID in the message. Update
   subtask checkboxes and add observed evidence in the task file: command or
   procedure, observed result, limits. Never invent evidence.
6. Request an independent review of the branch against `TZ.md`, the contracts,
   the task file, its scenarios, bad paths, invariants, tests, evidence, and
   budgets. The author does not approve their own work.
7. After review acceptance, merge the branch into `main` with `--no-ff`, run
   the task's checks on the merged result, mark the task done in `TODO.md`,
   and delete the branch. Only then take the next task.

Definition of Done for every task:

- all subtasks checked;
- every referenced scenario covered, with bad paths passing and invariants
  unchanged;
- contracts respected; no contract drift;
- tests, measurements, and evidence produced from a clean state;
- no P0/P1 regression, no secrets, no scope creep;
- independent review accepted and branch merged to `main`.

## Parallel work and review

The exact parallel-task, review, and merge procedure lives in
`.omp/skills/pemo-tasks/SKILL.md`; read it before coordinating more than one
agent. Tasks whose `depends_on` gates are all open and whose file ownership is
disjoint may run in parallel on separate branches and checkouts.

Core invariants:

- one task, one branch, one writer;
- no git worktrees; parallel workers use separate branches and separate
  checkouts, not one shared working directory;
- merges into `main` are serialized and happen only after review;
- the next task starts only after dependencies are merged and checked.

## Safety and data

- Never store real credentials, tokens, or private service data in the repo.
- Mocks use fixture tokens only and never reach real external systems.
- Artifacts are stored in PostgreSQL within limits; no file or object storage.
- Task containers are isolated by the TZ rules; never weaken isolation,
  permission checks, budgets, or idempotency to make a test pass.

## Reporting

A task result names the task ID, branch, merged commit, checks run with their
observed results, and any blocked criterion. Unfinished or unverified work is
named as unfinished; it is never reported as done.
