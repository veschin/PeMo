---
id: "36"
title: "Real-provider acceptance, audit and evidence"
priority: P0
status: pending
depends_on: ["G34", "G35"]
gate_out: G36
tz: ["§13 NFR-ZAI-01; §8; §11"]
scenarios: ["scenarios/uc4-llm-docs.feature", "scenarios/uc5-unit-tests.feature"]
contracts: ["docs/contracts/llm-docs.md", "docs/contracts/runner-sdk.md", "docs/contracts/shared.md"]
---

# 36 -- Real-provider acceptance, audit and evidence

## Outcome

Independent acceptance confirms the real-provider `glm-5.3-flash` flows for
the Java fixture repository docs and unit-tests: actual provider requests
through the configured endpoint, no fixture markers, no secret leakage,
request budgets, docs-only and tests-only diffs, three batch mutations per
job, bad-path coverage, and reproducible evidence. Live runs are gated by
`PEMO_REAL_LLM=1`; credentials come from the environment or a secret store
and stay outside git.

## Design (mandatory before implementation)

Acceptance runs workspace checks and the gated real-provider test from a
clean database, scans the working tree and logs for the provider key,
inspects `core.jobs`, `core.job_steps`, and `core.actions` in PostgreSQL,
confirms the provider endpoint from environment, and obtains an independent
review verdict. No product code changes are accepted without a fresh check
after the last edit.

## Subtasks

- [ ] Run real-provider jobs when credentials are configured and record
      exact commands, observed jobs, steps, action counts, tokens, costs,
      diffs, and limits; if credentials are absent, record the skip and
      verify the same flows against `mock-llm`.
- [ ] Bad-path audit: missing key (exit 2 / typed error), blank key fallback,
      provider 429/timeout, verification failure, ineffective tests, scope
      policy, and stale/duplicate paths covered by tests and observed.
- [ ] Secret hygiene: key comes from environment or secret store, never in
      repository, artifacts, or logs; secret scan clean; no credential files in
      the worktree.
- [ ] Independent review: numbered `reject` findings are fixed and
      re-reviewed to `accept`.
- [ ] Final checks after the last code edit: workspace tests, clippy, guard,
      and task/audit evidence.

## Scope and assumptions

Acceptance uses the configured real provider endpoint and the local mock
GitLab project `102` with the Java fixture (no external GitLab mutation).
Sandbox memory limits and the available Java verification command are
recorded explicitly. Default workspace tests skip the live test unless
`PEMO_REAL_LLM=1` and credentials are configured.

## Exit gate G36

Independent acceptance of real-provider docs and unit-tests flows on the Java
fixture repository with all checks, bad paths, budgets, and secret hygiene
observed.
