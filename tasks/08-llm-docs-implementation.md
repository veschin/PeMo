---
id: "08"
title: "llm-docs: first implementation"
priority: P0
status: pending
depends_on: ["G5", "G6", "G7"]
gate_out: G8
tz: ["§1", "§2 Connector, LLM connector, Runner", "§3 FR-C-01..FR-C-09, FR-L-01..FR-L-04, FR-R-01..FR-R-14, FR-S-03", "§4 NFR-01, NFR-02, NFR-04, NFR-05, NFR-06, NFR-07, NFR-08, NFR-10", "§6 UC-1", "§8", "§9 G8"]
scenarios: ["scenarios/uc4-llm-docs.feature"]
contracts: ["docs/contracts/shared.md", "docs/contracts/mock-wire.md", "docs/contracts/llm-docs.md", "docs/contracts/orchestrator-api.md", "docs/contracts/connector-sdk.md", "docs/contracts/runner-sdk.md"]

---

# 08 -- llm-docs: first implementation

## Outcome

The first solution runs on the SDK: GitLab connector, LLM proxy connector to llm, and an llm-docs recipe. Changed source produces exactly one merge request touching only `docs/llm`, checks gate the merge, auto-merge is policy-bound, loops are blocked, and every P0 scenario of `scenarios/uc4-llm-docs.feature` passes on mocks.

## Subtasks

### 08.1 GitLab connector and LLM proxy
- **Bad path -- GitLab auth, permission, or missing resource.** Given a denied, malformed, or missing GitLab request, then a typed error returns with retry flag; invariant: no repository mutation and no false audit mutation. `[TZ.md §3 FR-C-05, FR-C-08; §4 NFR-05, NFR-10]`
- **Bad path -- GitLab mutation replay or conflict.** Given key K created an MR, when the same key and input repeat, then the same MR is returned; when different input arrives, then `conflict`; invariant: no second MR and original MR unchanged. `[TZ.md §3 FR-C-06, FR-C-07; §4 NFR-01]`
- **Bad path -- LLM rejection, timeout, or medium effort.** Given provider error, timeout, or `reasoning_effort=medium`, then a typed error returns and no completion/cost is counted; invariant: no later mutation and no overspend. `[TZ.md §3 FR-L-02, FR-L-03, FR-L-04; §4 NFR-06]`
- **Bad path -- direct GitLab or model access.** Given the runner calls GitLab or the model without a connector, then tests fail; invariant: the connector is the only external path. `[TZ.md §3 FR-C-05, FR-L-01; §4 NFR-12]`
- **Bad path -- wrong mapping or missing repository link.** Given no repository is mapped to the service (`A task without a mapped repository is not started` analog) or mapping is stale, then the job stops with a recorded reason; invariant: no GitLab mutation. `[TZ.md §3 FR-S-03; §4 NFR-10]`
- **Happy path -- connectors on mocks.** Given mock GitLab and llm, when sync and read/mutate run with tools, streaming, and `reasoning_content`, then responses match target versions and trace/cost are recorded. `[TZ.md §3 FR-C-01..FR-C-09, FR-L-01..FR-L-03; §4 NFR-06, NFR-08]`

### 08.2 llm-docs recipe, verification gate, auto-merge, loops
- **Bad path -- patch changes a file outside `docs/llm` (`A proposed update that changes code is rejected`).** Given the generated change touches code, then the job stops; invariant: no commit, branch, or MR. `[TZ.md §3 FR-R-05, FR-R-12; §4 NFR-07]`
- **Bad path -- failed repository check (`Failed checks block the automatic merge`).** Given a required check fails, when merge is attempted, then merge is refused; invariant: MR stays unmerged and job records failed check. `[TZ.md §3 FR-R-05, FR-R-12; §4 NFR-07]`
- **Bad path -- unchanged source (`Unchanged sources produce no merge request`).** Given no changes since the last successful update, when the recipe runs, then no commit, branch, or MR is created; invariant: job completes as no-op. `[TZ.md §3 FR-R-08; §4 NFR-04]`
- **Bad path -- merge loop (`The automatic merge does not trigger another docs run`).** Given a docs merge creates a new commit, when the trigger evaluates it, then no new llm-docs job starts; invariant: no loop. `[TZ.md §3 FR-R-09; §4 NFR-07]`
- **Bad path -- crash after MR creation (`A resumed job does not duplicate the branch or merge request`).** Given MR exists and job died before completion, when resumed, then the same MR is reused; invariant: one MR and no duplicate action. `[TZ.md §3 FR-R-03, FR-R-04, FR-C-06; §4 NFR-01]`
- **Bad path -- two concurrent runners (`Two runners do not update the same repository at once`).** Given two runners target one service, when both start, then one processes and the other skips; invariant: one owner and one MR. `[TZ.md §3 FR-R-02; §4 NFR-02]`
- **Bad path -- provider outage (`An LLM proxy outage leaves the repository unchanged`).** Given LLM connector unavailable, then no branch or MR is created and the job stays retryable from the failed step. `[TZ.md §3 FR-R-06, FR-L-04; §4 NFR-06, NFR-10]`
- **Happy path -- changed source to one docs MR (`Changed sources produce a docs merge request that is merged after checks`).** Given source changed and checks pass with auto-merge policy, then exactly one MR only under `docs/llm` is created and merged; trace and cost are recorded. `[TZ.md §3 FR-R-02..FR-R-14; §6 UC-1; §4 NFR-07, NFR-08]`

### 08.3 Schedule, deployment, mock acceptance, stale-commit boundary
- **Bad path — real external dependency in acceptance.** Given acceptance needs a real GitLab/llm credential or network, when run on mocks, then it fails; invariant: acceptance is autonomous and mock-based. `[TZ.md §3 FR-R-10; §4 NFR-05; §5; §8]`
- **Bad path -- isolation violation.** Given the task pod has >1 container, external secret, or external network, when deployed, then the gate fails; invariant: one container, no secret, no external network. `[TZ.md §3 FR-R-10; §4 NFR-05]`
- **Bad path -- stale-commit proposal treated as P0.** Given a check depends on the `@proposal` stale-commit scenario, when G8 is evaluated, then it is not required here and must not block G8; invariant: stale handling belongs to P1 task 14. `[TZ.md §3 FR-R-05; §8; §9 P1]`
- **Bad path -- partial deployment/schedule missing or wrong.** Given the schedule is absent or Kubernetes and Compose differ, then acceptance fails; invariant: both environments run the same mock-based llm-docs flow. `[TZ.md §3 FR-O-01, FR-O-06; §4 NFR-12, NFR-13]`
- **Happy path -- llm-docs on Compose and Kubernetes with mocks.** Given the scheduled recipe, when orchestrator starts it in both environments, then the full chain works and all P0 scenarios of `uc4-llm-docs.feature` pass on mocks. `[TZ.md §3 FR-O-01..FR-O-08, FR-R-01..FR-R-14; §8]`

## Exit gate G8

Every scenario above passes on mocks; all P0 scenarios of `scenarios/uc4-llm-docs.feature` pass; task topology and isolation hold; traceability and cost are recorded with commands, results, and limits. Failure blocks task 09.

## Verification evidence

> Reopened 2026-12-24 by owner review. Previous evidence is historical only.

Implementation: `crates/pemo-connectors` (`connector-llm`, manifest `crates/pemo-connectors/manifests/llm.yaml`, generated artifacts `generated/llm/`), `crates/pemo-trigger` (schedule trigger computing `input_version` via GitLab connector), `recipes/llm-docs.yaml`, `deploy/images/{orchestrator,connectors,runner}.Dockerfile` + `orchestrator-entrypoint.sh`, `deploy/compose/product.yaml`, `deploy/k8s/pemo.yaml`, `tests/e2e/{llm_docs_compose,llm_docs_k8s}.py`. Integration fixes: schema-init advisory lock and bounded DB connect/retry across services, runner workspace per job in the local executor, Compose/K8s connect to mock `gitlab`/`llm` by contract hostnames.

Two clean passes ran for each environment; all green.

| Check | Command / procedure | Observed result | Limits / notes |
|---|---|---|---|
| LLM connector tests | `PEMO_TEST_DATABASE_URL=... cargo test -p pemo-connectors -- --test-threads=1` | 4 passed, 0 failed | Fixture chat (`PEMO_LLM_DOCS_FIXTURE`), `reasoning_content`, tools/`tool_calls`, models, embeddings allowed for `confluence-rag`/denied for `llm-docs`, `reasoning_effort=medium` 400 naming `low, high, xhigh, off` with no completion counted, 503 `upstream_unavailable` and 504 `upstream_timeout` retryable, target mapping/permission denials, 401 without token |
| Runner/provider/gate tests | `cargo test -p pemo-runner -- --test-threads=1` | 11 runner_sdk + 3 container_policy passed | Provider outage retryable + resume from failed step; save failure after external commit resumes with one MR; `docs_only_violated`, `verification_failed`, `invalid_llm_output`, `awaiting_review` policy path in engine; artifact corruption on resume |
| Compose acceptance | `python3 tests/e2e/llm_docs_compose.py --skip-build` (twice) | `llm-docs compose e2e ok`; job `bbf67b14-...`, input_version `f976f362...`, steps `analyze,generate,verify,publish_commit,publish_mr,publish_merge`, actions keys `llm-docs:101:<hash>:commit|mr|merge`, usage `{turns:1, tokens:19, cost_usd:0.00019}`, 1 artifact, 1 merged MR on branch `pemo/llm-docs-f976f362`, second schedule trigger `deduped:true` | All 6 Compose services on network `pemo`; mocks/connectors/scheduler `read_only`; orchestrator/scheduler run as 65534; stack RSS 0.5--26.3 MiB per service (postgres 26.3 MiB), CPU near idle after run |
| Compose schedule/loop | second `pemo-trigger --once` in same stack | `deduped:true`, same job_id, jobs count 1, MR count 1 | Merge commit excluded from `input_version` (`docs/llm/**` output_paths); CronJob/scheduler schedule `0 2 * * *` in both environments |
| Kubernetes acceptance | `python3 tests/e2e/llm_docs_k8s.py --skip-import` (twice) | `llm-docs k8s e2e ok`; job succeeded attempt 1 usage `{turns:1,tokens:19,cost_usd:0.00019}`; task Job `pemo-job-...`: 1 container `runner`, image `pemo/runner-llm-docs:dev`, `runtimeClassName: pemo-sandbox`, `automountServiceAccountToken: false`, limits cpu `1`/memory `2Gi`, `emptyDir` workspace, pod Succeeded exit 0; second trigger `deduped:true`; external egress blocked (`ConnectionRefusedError` to 1.1.1.1:443); no `0.0.0.0/0` egress rules; no Secret objects in `pemo` | NetworkPolicies: default-deny, DNS, internal, mocks, Kubernetes API, health probes; orchestrator and connectors runs as 65534 read-only rootfs; runner image contains python3 for docs check and no Node/Pi |
| Workspace regression | `PEMO_TEST_DATABASE_URL=... cargo test -p <crate> -- --test-threads=1` for all crates (after `cargo build --workspace`) | core 0, connector-build 11, mocks 9+5, orchestrator 20+1+2, connector-example 3+14, connectors 4, runner 3+11; 0 failed | PostgreSQL 16.16 container on `127.0.0.1:55432`; every test binary serialized |
| Lint / guard | `cargo clippy --workspace --all-targets -- -D warnings`; `python3 ~/.omp/agent/managed-skills/code-guard/scripts/guard.py --deep` | clippy clean; guard `summary: clean` | Rust, Python e2e scripts, shell entrypoint |
| Image sizes | `docker image inspect <img> --format '{{.Size}}'` | orchestrator 177,353,521 B (~169 MiB, includes python3+kubectl); connectors 77,610,317 B (~74 MiB); runner-llm-docs 122,794,700 B (~117 MiB); mocks 75,405,157 B (~72 MiB) | Local k3d images pre-pulled; no image-size numeric budget in TZ §5, measured and recorded |
| Compose/K8s schedule parity | inspect `deploy/compose/product.yaml` scheduler env and `deploy/k8s/pemo.yaml` CronJob | Both use schedule `0 2 * * *`, `pemo-trigger`, same recipe/target/budget, same connector hostnames via aliases/ExternalName Services | `PEMO_RECIPE=llm-docs`; trigger computes input_version from GitLab connector files |

Stale-commit `@proposal` scenario belongs to P1 task 14 per task 08.3 and is not required for G8; the runner engine already records `stale_base` and blocks merge when the base moves (task 07), but G8 acceptance does not depend on it. All external access in acceptance goes to mocks only (fixture token, no real credentials).
