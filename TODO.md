# TODO -- pemo

Basis: `TZ.md` §9 (work priority and delivery waves), `TZ.md` §10 (fixed contracts), `TZ.md` §8 (acceptance).

One task = one file in `tasks/`. A task starts only after every gate in its `depends_on` is open and closes only with observed evidence.

## Scenario and contract rules

- Every subtask is a set of bad-path and happy-path scenarios; bad paths outnumber happy paths; one happy path per subtask.
- Every bad path states the required error outcome and every invariant that must not change.
- Every scenario cites `TZ.md` section and an `FR-` or `NFR-` ID.
- Every task covers every scenario in its referenced scenario file.
- Every task follows its `contracts` and produces its `contracts_out`; frozen fields are not changed without a contract update.
- Required failure classes: duplicate/concurrent triggers, crash/restart at boundaries, timeouts, partial writes, malformed/unauthorized input, stale versions, budget/quota/limit breaches, external/provider errors, races, idempotent replay conflicts, missing/unexpected resources.

Status: `[ ]` pending, `[-]` active, `[x]` done, `[!]` blocked.

## Wave P0 -- core product

> 2026-12-24 owner review: tasks 01--14 and 21 are reopened and not done.
> Their previous evidence is historical only. Rework follows P3 tasks 26--30.


- [ ] 01 Mock suite and topology -- `tasks/01-mock-suite.md` -- no deps -> G1 -- `scenarios/e0-mock-suite.feature`
  Bad paths: missing token, stale version, invalid effort, malformed input, idempotency conflict, concurrent replay, cap breach, host mismatch, crash (`TZ.md §3 FR-C-05, FR-C-06; §4 NFR-01, NFR-12`).
- [ ] 02 Orchestrator -- `tasks/02-orchestrator.md` -- G1 -> G2 -- `scenarios/sdk-core.feature`
  Bad paths: duplicate/concurrent trigger, malformed/unauthorized trigger, crash at insert/create boundary, forbidden pod spec, API timeout, lease expiry, lock race, cancel race, budget breach (`TZ.md §3 FR-O-01..FR-O-08; §4 NFR-02, NFR-10`).
- [ ] 03 Connector SDK: design -- `tasks/03-connector-sdk-design.md` -- G1 -> G3 -- `scenarios/sdk-core.feature`
  Bad paths: invalid manifest, ambiguous fact, unmapped mock operation, partial sync, duplicate key, stale cursor, empty snapshot, unkeyed/conflicting mutation, reconciliation, permission denial, overload (`TZ.md §3 FR-C-01..FR-C-09; §4 NFR-01, NFR-10`).
- [ ] 04 Connector SDK: output artifacts -- `tasks/04-connector-sdk-outputs.md` -- G3 -> G4 -- `scenarios/sdk-core.feature`
  Bad paths: invalid manifest, unkeyed mutation, drift, nondeterminism, compile/DDL failure, wrong view, missing fields (`TZ.md §3 FR-C-02, FR-C-06, FR-S-02; §4 NFR-12`).
- [ ] 05 Connector SDK: implementation -- `tasks/05-connector-sdk-implementation.md` -- G1,G4 -> G5 -- `scenarios/sdk-core.feature`
  Bad paths: failed sync/partial write, duplicate key, crash before cursor, empty snapshot, unkeyed/conflicting mutation, crash after external call, permission/timeout, burst limit, SDK bypass, budget breach (`TZ.md §3 FR-C-01..FR-C-09; §4 NFR-01, NFR-10, NFR-11`).
- [ ] 06 Runner SDK: design -- `tasks/06-runner-sdk-design.md` -- G2,G3 -> G6 -- `scenarios/sdk-core.feature`, `scenarios/uc4-llm-docs.feature`
  Bad paths: mismatched types, direct DB/HTTP/secret, missing target, unsaved step, crash/resume, verification/connector failure, no gate, untrusted scope, budget breach, auto-merge/loop, artifact/Pi failure (`TZ.md §3 FR-R-01..FR-R-14; §4 NFR-05..NFR-12`).
- [ ] 07 Runner SDK: implementation -- `tasks/07-runner-sdk-implementation.md` -- G2,G5,G6 -> G7 -- `scenarios/sdk-core.feature`, `scenarios/uc4-llm-docs.feature`
  Bad paths: kill before save, resume replay, failed gate, connector/provider error, budget breach, concurrent target, Pi crash, direct access, forbidden container, budget breach (`TZ.md §3 FR-R-01..FR-R-14; §4 NFR-01, NFR-05..NFR-11`).
- [ ] 08 llm-docs: first implementation -- `tasks/08-llm-docs-implementation.md` -- G5,G6,G7 -> G8 -- `scenarios/uc4-llm-docs.feature`
  Bad paths: auth/permission/missing mapping, mutation replay/conflict, LLM/provider error, direct access, code edit, failed check, no-op, loop, crash/resume, concurrent runner, provider outage, isolation (`TZ.md §3 FR-C-01..FR-R-14, FR-S-03; §4 NFR-01, NFR-07`).
- [ ] 09 End-to-end P0 verification -- `tasks/09-e2e-p0-verification.md` -- G8 -> G9 -- `scenarios/e0-mock-suite.feature`, `scenarios/sdk-core.feature`, `scenarios/uc4-llm-docs.feature`
  Bad paths: chain break, cap breach, external credential, crash, forbidden pod, isolation leak, orphan cleanup, topology mismatch, missing measurement/budget/open gate/trace (`TZ.md §3 FR-O-01..FR-R-14; §4 NFR-01..NFR-13`).

## Wave P1 -- after G9

- [ ] 10 Mock suite P1 -- `tasks/10-mock-suite-p1.md` -- G9 -> G10 -- `scenarios/e0-mock-suite.feature`
  Bad paths: fault active by default, state mutation, no recovery, latency leak, invalid config, rate-limit shape, missing ID/counter, admin blocked (`TZ.md §3 FR-C-08; §4 NFR-08, NFR-10`).
- [ ] 11 Orchestrator P1 -- `tasks/11-orchestrator-p1.md` -- G9 -> G11 -- `scenarios/sdk-core.feature`
  Bad paths: quota overflow, retry cap, bad backoff, duplicate trigger under quota, malformed policy, lost trace, missing attributes, telemetry regression, incomplete dashboard (`TZ.md §3 FR-O-01..FR-O-07; §4 NFR-03, NFR-08`).
- [ ] 12 Connector SDK P1 -- `tasks/12-connector-sdk-p1.md` -- G9 -> G12 -- `scenarios/sdk-core.feature`
  Bad paths: cursor/order loss, idempotency drift, ignored retry delay, duplicate page, bad cursor, undetected schema change, bad migration, nondeterminism, missing spans, overhead (`TZ.md §3 FR-C-02, FR-C-06, FR-C-08; §4 NFR-03, NFR-09`).
- [ ] 13 Runner SDK P1 -- `tasks/13-runner-sdk-p1.md` -- G9 -> G13 -- `scenarios/sdk-core.feature`
  Bad paths: unenforced override, mutation after breach, missing trace data, telemetry regression, malformed budget, artifact limit/resume break, retry drift, timeout loop (`TZ.md §3 FR-R-03, FR-R-06, FR-R-14; §4 NFR-06, NFR-08`).
- [ ] 14 llm-docs P1 -- `tasks/14-llm-docs-p1.md` -- G9 -> G14 -- `scenarios/uc4-llm-docs.feature`
  Bad paths: provider outage mutation, missing dashboard identity, broken trace, default fault, stale auto-merge, stale code change, duplicate fresh MR, crash after stale detection (`TZ.md §3 FR-R-06, FR-R-12, FR-R-14; §4 NFR-07, NFR-08`).
- [ ] 21 Unit-test generator -- `tasks/21-unit-test-generator.md` -- G9 -> G21 -- `scenarios/uc5-unit-tests.feature`
  Bad paths: unchanged source, production file change, malformed LLM output, provider outage, missing mapping, failing tests, ineffective tests, crash duplicate MR, concurrent runners, policy/check failure, conflict (`TZ.md §3 FR-R-05, FR-R-08, FR-L-04; §6 UC-2`).
- [ ] 22 SVACE and Trivy for Java -- `tasks/22-svace-trivy-java.md` -- G9,G21 -> G22 -- `scenarios/uc1-vulnerability-fixes.feature`
  Bad paths: failed sync, auth/malformed input, duplicate finding/replay, resolved vulnerability, concurrent runners, duplicate MR, failed verification, provider outage, missing runner ecosystem (`TZ.md §3 FR-C-03, FR-C-06, FR-R-05; §6 UC-3`).
- [ ] 15 End-to-end P1 verification -- `tasks/15-e2e-p1-verification.md` -- G9,G10..G14,G21,G22 -> G15 -- `scenarios/sdk-core.feature`, `scenarios/uc4-llm-docs.feature`
  Bad paths: P1 failure/P0 regression, broken trace, missing quota/stale guard, default change/budget, environment divergence, missing measurement/budget/evidence (`TZ.md §3 FR-O-07, FR-R-12, FR-R-14; §4 NFR-03, NFR-08`).

## Wave P2 -- after G15

- [ ] 16 Mock suite P2 -- `tasks/16-mock-suite-p2.md` -- G15 -> G16 -- `scenarios/e0-mock-suite.feature`
  Bad paths: default regression, malformed endpoint, admin auth leak, cap breach, history state/secret leak, malformed scenario, cross-run contamination (`TZ.md §3 FR-C-05, FR-C-08; §4 NFR-05, NFR-12`).
- [ ] 17 Orchestrator P2 -- `tasks/17-orchestrator-p2.md` -- G15 -> G17 -- `scenarios/sdk-core.feature`
  Bad paths: schedule bypass, bad schedule/clock, scheduler crash, P0 behavior change, dashboard state/secret/overhead, broken trace (`TZ.md §3 FR-O-01..FR-O-07; §4 NFR-02, NFR-08`).
- [ ] 18 Connector SDK P2 -- `tasks/18-connector-sdk-p2.md` -- G15 -> G18 -- `scenarios/sdk-core.feature`
  Bad paths: unkeyed mutation, sync/idempotency bypass, malformed DSL, P0/P1 regression, nondeterminism, bad migration, partial output, missing field (`TZ.md §3 FR-C-02, FR-C-06; §4 NFR-12`).
- [ ] 19 Runner SDK P2 -- `tasks/19-runner-sdk-p2.md` -- G15 -> G19 -- `scenarios/sdk-core.feature`
  Bad paths: context bypass, plugin crash/loop, gate/idempotency bypass, isolation break, artifact out of PG/over limit, hash mismatch, resume break, storage timeout (`TZ.md §3 FR-R-04, FR-R-10, FR-S-04; §4 NFR-05, NFR-09`).
- [ ] 20 llm-docs P2 -- `tasks/20-llm-docs-p2.md` -- G15 -> G20 -- `scenarios/uc4-llm-docs.feature`
  Bad paths: code change outside docs, failed check merge, unchanged MR, loop, stale/duplicate MR, crash/resume duplicate, trace/budget regression, P0/P1 regression (`TZ.md §3 FR-C-06, FR-R-05, FR-R-12; §4 NFR-01, NFR-07`).
- [ ] 23 Confluence to RAG -- `tasks/23-confluence-rag.md` -- G15 -> G23 -- `scenarios/uc2-confluence-rag.feature`
  Bad paths: unchanged page, changed page, RAG write retry, failed sync, one failed page, concurrent runners, deletion on partial sync, RAG mutation timeout, missing mapping, LLM budget (`TZ.md §3 FR-R-03, FR-R-05, FR-R-08, FR-L-04; §6 UC-4`).
- [ ] 24 Jira backlog to MR -- `tasks/24-jira-backlog.md` -- G15 -> G24 -- `scenarios/uc3-jira-backlog.feature`
  Bad paths: unmapped service, Jira outage, malformed/unauthorized fact, concurrent claim, cancelled task, failed verification, crash/resume, prompt injection, provider outage, Jira mutation conflict, two tasks one repo (`TZ.md §3 FR-R-02, FR-R-05, FR-R-07, FR-R-12; §6 UC-5`).
- [ ] 25 Final TZ acceptance audit -- `tasks/25-final-acceptance-audit.md` -- G16..G20,G23,G24 -> G25 -- all scenario files
  Bad paths: unfinished task/open gate, missing/invented evidence, contract drift, dirty/unmerged main, failing scenario/use case, missing measurement/budget breach, secret/external dependency/isolation violation, open blocker (`TZ.md §4 NFR-05, NFR-11, NFR-12; §6 UC-1..UC-5; §8`).


## Wave P3 -- owner rework after review (2026-12-24)

Tasks 26--30 gate all reopened work. No new feature task starts before G30;
tasks 01--14 and 21 are reworked under task 29.

- [x] 26 Audit of implemented P0/P1 for overengineering -- `tasks/26-audit-overengineering.md` -- no deps -> G26 -- `scenarios/e0-mock-suite.feature`, `scenarios/sdk-core.feature`, `scenarios/uc4-llm-docs.feature`, `scenarios/uc5-unit-tests.feature`
  Bad paths: claimed done without evidence, code without requirement, missing bad path, per-item loops, duplicate reads, content hashing, mock shortcut, dead abstractions, own review (`TZ.md §8, §11; §4 NFR-11, NFR-12`).
- [ ] 27 Git-native input version and batch connector snapshot -- `tasks/27-git-native-snapshot.md` -- G26,G30 -> G27 -- `scenarios/sdk-core.feature`, `scenarios/uc4-llm-docs.feature`
  Bad paths: docs-only commit job, new/deleted/renamed source missed, trigger get_file, invalid ref, over-limit snapshot, malformed snapshot, partial item (`TZ.md §11 FR-RW-01..FR-RW-03, NFR-RW-01`).
- [ ] 28 Runner batch snapshot and real model input -- `tasks/28-runner-batch-content.md` -- G27,G30 -> G28 -- `scenarios/sdk-core.feature`, `scenarios/uc4-llm-docs.feature`, `scenarios/uc5-unit-tests.feature`
  Bad paths: duplicated reads, model lacks content, malformed output, path escape, crash duplicate, stale base, per-item mutation, dead abstraction (`TZ.md §11 FR-RW-03..FR-RW-06`).
- [ ] 29 Cleanup and rework of rejected P0/P1 tasks -- `tasks/29-rework-rejected-tasks.md` -- G26,G27,G28,G30 -> G29 -- `scenarios/e0-mock-suite.feature`, `scenarios/sdk-core.feature`, `scenarios/uc4-llm-docs.feature`, `scenarios/uc5-unit-tests.feature`
  Bad paths: finding without evidence, dead code survives, weakened bad path, contract drift, mock-green hides defect, regression, missing evidence (`TZ.md §8, §11; §4 NFR-01..NFR-13`).
- [x] 30 Process rework against bypassed design gates -- `tasks/30-process-rework.md` -- G26 -> G30 -- `scenarios/sdk-core.feature`
  Bad paths: code without card/design, weak contract followed literally, bad-path test after code, test-green as done, owner remark lost, reopened task stays done (`TZ.md §8, §11`).

## Wave P4 -- batch llm-docs and language runners (2026-12-24)

- [x] 31 Batch multi-repository trigger with Git-native source version -- `tasks/31-batch-language-trigger.md` -- G26,G30 -> G31 -- `scenarios/uc4-llm-docs.feature`, `scenarios/sdk-core.feature`
  Bad paths: unknown language, malformed/empty batch, missing mapping, file-content reads, docs-only change, missing source version, connector failure, duplicate entries (`TZ.md §12 FR-BL-01, FR-BL-04, FR-BL-05; §12 NFR-BL-01`).
- [x] 32 Language runner images and llm-docs recipes for six languages -- `tasks/32-language-runners.md` -- G26,G30 -> G32 -- `scenarios/uc4-llm-docs.feature`
  Bad paths: malformed/over-limit snapshot, scope violation, malformed output, unsupported language, image mismatch, missing fixture project, wrong image assignment (`TZ.md §12 FR-BL-02, FR-BL-03; §12 NFR-BL-01`).

## Wave P5 -- real ZAI provider and java-fixture acceptance (2026-12-24)

- [x] 33 ZAI GLM-5.3-Flash provider integration with pass/env credentials -- `tasks/33-zai-provider.md` -- G32 -> G33 -- `scenarios/sdk-core.feature`, `scenarios/uc4-llm-docs.feature`, `scenarios/uc5-unit-tests.feature`
  Bad paths: missing key, auth/rate/timeout, secret leak, mock fallback.
- [x] 34 Real LLM llm-docs run on java-fixture -- `tasks/34-llm-docs-java-fixture.md` -- G33,G32 -> G34 -- `scenarios/uc4-llm-docs.feature`
  Bad paths: scope violation, failed verify, provider outage, fixture marker leakage.
- [x] 35 Real unit-tests run on java-fixture with ZAI -- `tasks/35-unit-tests-java-fixture.md` -- G33,G32 -> G35 -- `scenarios/uc5-unit-tests.feature`
  Bad paths: test-path scope, failing/compile-error tests, invalid JSON, provider outage.
- [x] 36 Real-provider acceptance, audit and evidence -- `tasks/36-real-provider-acceptance.md` -- G34,G35 -> G36 -- `scenarios/uc4-llm-docs.feature`, `scenarios/uc5-unit-tests.feature`
  Bad paths: missing evidence, secret leakage, budget breach, mock marker, failed review.

## Parallel branches

- After G1: 02 and 03 may run in parallel.
- After G2+G3: 04, 05, 06 branches are independent except 05 needs G4.
- After G5+G6: 07 can run; after G7: 08.
- After G9: 10, 11, 12, 13, 14 and 21 are parallel; 22 waits G21; 15 waits all.
- After G15: 16, 17, 18, 19, 20 and 23 are parallel; 24 is independent in the same wave.
- Task 25 waits for G16–G20, G23, and G24; it is the final TZ acceptance gate G25.
A failed gate blocks every task whose `depends_on` includes it.
