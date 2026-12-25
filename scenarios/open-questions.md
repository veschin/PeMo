# Open questions derived from scenarios

Scenarios live in the four use-case features and `sdk-core.feature`.
Scenarios that assume an unapproved policy are tagged `@proposal`.

## Security and approvals

- Which runner may mutate which target? Define scope: repository, service, Confluence space, Jira project.
- Is human approval required before auto-merge, branch push or Jira transitions? Which recipes may auto-merge?
- How is untrusted content handled when repo files, Jira tasks or Confluence pages instruct the LLM to widen scope?
- How are connector credentials scoped per runner and per target?

## Concurrency and ownership

- What is the lock granularity: repository, service, task or Confluence page?
- How long does a lease live, and how is a stale lease recovered?
- What happens when two findings in one repository conflict: separate MRs, grouped MR, or sequential queue?

## Change model and triggers

- What defines new, changed and missing for each connector? Does every connector expose version, hash or watermark?
- Are jobs created by schedule scan, change event, or both?
- How are deletions handled: resolved vulnerability, archived Confluence page, closed Jira task?
- What is the dedupe key for a job and for an external mutation?

## Idempotency and reconciliation

- How does a replayed mutation find an existing external resource: branch, MR, chunk, comment?
- What happens to an open MR when the vulnerability disappears or the task changes?
- Is there reconciliation against external state, and how often?
- What compensation or rollback exists after a failed or wrong auto-merge?

## LLM execution

- What checks prove a step succeeded: tests, build, lint, policy check, reviewer?
- What are the limits for tokens, cost, iterations and wall time per job, and what happens on breach?
- When does a pipeline stop and escalate to a human?
- Which steps are deterministic and what artifacts are stored for each step?

## Read path and data model

- Does the runner read facts from storage or call the connector live? What is the source of truth?
- Where is the cross-connector mapping stored: Jira service to GitLab repo, finding to repo, Confluence page to RAG document?
- What is the retention policy for facts, step outputs, patches, chunks and model transcripts?
- What are the size limits for artifacts in storage, and where do large artifacts live?

## Operations and limits

- What are per-connector concurrency, rate limits and backoff rules?
- What is the SLA for each scheduled cycle, and what happens on missed runs?
- What is traced and retained for audit: actor, job, step, mutation, model cost?
- How is loop prevention implemented for scheduled and event-triggered runs?
