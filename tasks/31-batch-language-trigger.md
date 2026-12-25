---
id: "31"
title: "Batch multi-repository trigger with Git-native source version"
priority: P0
status: done
depends_on: ["G26", "G30"]
gate_out: G31
tz: ["§2 FR-BL-01, FR-BL-04, FR-BL-05; §2 NFR-BL-01", "§4 NFR-RW-01, NFR-RW-02"]
scenarios: ["scenarios/uc4-llm-docs.feature", "scenarios/sdk-core.feature"]
contracts: ["docs/contracts/shared.md", "docs/contracts/mock-wire.md", "docs/contracts/connector-sdk.md", "docs/contracts/llm-docs.md"]
---

# 31 -- Batch multi-repository trigger with Git-native source version

## Outcome

`pemo-trigger --once` reads `PEMO_REPOS` (JSON array or compact
`project:service:language` list), maps every entry to the matching
`llm-docs-<language>` recipe/image, computes one Git source metadata version
per repository through `gitlab.get_source_version`, and creates one
independent orchestrator job per repository.

## Design

```text
PEMO_REPOS -> trigger -> connector-gitlab get_source_version (1 per repo)
            -> orchestrator POST /v1/jobs (1 per repo)
            -> runner-llm-docs-<language> (1 per repo)
```

Request budget per batch: zero `get_file` calls; one source metadata call per
repository; one orchestrator create per repository. Target carries
`{"type":"repository","key":"<project>","service":"<service>","language":"<language>"}`.

## Subtasks

### 31.1 Parse batch repository list and route languages
- **Bad path -- unknown language.** `PEMO_REPOS` entry with `language: "perl"` returns a per-repo typed error and creates no job for that entry. Invariant: sibling entries still run; no connector mutation.
- **Bad path -- malformed or empty batch.** Invalid JSON/compact syntax or an empty list fails before any connector or orchestrator request. Invariant: zero jobs, zero mutations.
- **Bad path -- missing mapping.** Entry without project/service/language is reported with its index and skipped without affecting valid entries. Invariant: valid jobs are not lost.
- **Happy path -- batch summary.** Two valid repositories create two jobs with the correct key/service/language, recipes and images; summary includes both job ids and dedupe flags. `[TZ.md §2 FR-BL-01, §2 NFR-BL-01]`

### 31.2 Git-native source metadata and isolation
- **Bad path -- file-content reads.** Trigger processing a batch calls no `get_file`; any per-file read is a test failure. Invariant: one `get_source_version` call per repo.
- **Bad path -- docs-only change.** A commit changing only `docs/llm/**` does not change source version; trigger dedupes to the same job. Invariant: no second job/MR.
- **Bad path -- source mutation changes version.** Adding/removing/renaming a source path changes source version; trigger creates a new job. Invariant: all source paths are covered without a hardcoded file list.
- **Bad path -- duplicate project entries.** Duplicate `(project, language)` in one batch triggers once and reports the duplicate as deduped; no concurrent duplicate jobs. Invariant: orchestrator dedupe and target lock remain authoritative.
- **Bad path -- connector failure for one repo.** Upstream 5xx/404 on one repo is reported without aborting sibling entries; no partial job for the failed repo. Invariant: no mutation and no partial input version.
- **Happy path -- source version from metadata.** Trigger returns the connector `source_version` verbatim and sends it as job `input_version`. `[TZ.md §2 FR-BL-05, NFR-BL-01]`

## Exit gate G31

Every batch, language-routing, isolation and Git-native version bad path
passes; trigger tests prove zero file-content reads; live Compose and
Kubernetes batch runs create six independent jobs with no errors.

## Verification evidence

| Procedure / command | Observed result | Limits |
|---|---|---|
| `cargo test -p pemo-trigger -- --test-threads=1` | 4 tests pass: unit-tests source version, missing/stale mapping, batch routing (4 valid + 2 malformed entries isolated), malformed/empty batch zero requests | Mock connector/orchestrator harness; one request per valid repo |
| Live Compose: `scheduler-languages /usr/local/bin/pemo-trigger --once` | `count=6`, `error_count=0`; six jobs with `llm-docs-{python,java,js-ts,rust,go,ruby}`, project-specific `input_version` from `get_source_version`; no `get_file` calls | Product Compose stack with mocks; 6 projects |
| Live K8s: `kubectl create job --from=cronjob/pemo-scheduler-llm-docs-languages demo-languages-1 -n pemo` | CronJob completed; JSON summary `count=6`, `error_count=0`; six job IDs returned | k3d cluster with updated images and mocks |
| Params check: `PEMO_REPOS` JSON array and 6 language recipes | 6 jobs created; invalid entries would be isolated by unit test | No real GitLab/LLM; fixture tokens only |

Batch parsing, language routing, isolation and Git-native source-version bad
paths pass; trigger unit tests prove zero file-content reads; `PEMO_REPOS`
batch acceptance executes on mocks and records per-repo job evidence.
