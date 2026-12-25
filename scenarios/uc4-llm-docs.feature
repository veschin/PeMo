Feature: Automatic llm-docs updates
  As a service owner
  I want the LLM documentation refreshed from current source and merged automatically
  So that docs/llm stays accurate without manual work

  Background:
    Given the GitLab connector is configured
    And service "orders-service" is mapped to GitLab repository "orders-service"

  Scenario: Changed sources produce a docs merge request that is merged after checks
    Given repository "orders-service" changed since the last successful docs update
    When the llm-docs runner runs for the service
    Then the runner updates files only under docs/llm
    And a merge request is created for those files
    And the merge request is merged after the required checks pass

  Scenario: Unchanged sources produce no merge request
    Given repository "orders-service" has no changes since the last successful docs update
    When the llm-docs runner runs
    Then no merge request is created
    And the job completes as a no-op

  Scenario: A proposed update that changes code is rejected
    Given the model proposes changes outside docs/llm
    When the runner validates the candidate change
    Then the job stops without committing or merging
    And the rejection is recorded with the offending paths

  Scenario: Failed checks block the automatic merge
    Given the docs merge request fails a required repository check
    When the merge step runs
    Then the merge request stays unmerged
    And the job records the failed check

  Scenario: The automatic merge does not trigger another docs run
    Given the llm-docs runner merged a docs commit for "orders-service"
    When the merge produces a new commit event
    Then no new llm-docs job starts for that merge commit

  Scenario: A resumed job does not duplicate the branch or merge request
    Given the runner created a branch and merge request and stopped before recording the result
    When the runner resumes the job
    Then the existing branch and merge request are reused
    And no second merge request is created

  Scenario: Two runners do not update the same repository at once
    Given two llm-docs runners target repository "orders-service"
    When both attempt to claim the work
    Then one runner processes the repository
    And the other runner exits without mutation

  Scenario: An LLM proxy outage leaves the repository unchanged
    Given the LLM proxy connector is unavailable
    When the llm-docs runner starts
    Then no branch or merge request is created
    And the job is retryable from the failed step

  @proposal
  Scenario: A docs change based on an outdated commit is not auto-merged
    Given the docs job started from commit A
    And the target branch moved to commit B before the merge step
    When the runner attempts to merge
    Then the merge request is not merged automatically
    And the job is marked stale for a new run

  @P0
  Scenario: A docs-only commit does not create a new job
    Given repository "orders-service" changed only files under docs/llm
    When the trigger computes the source version
    Then no new llm-docs job is created
    And the existing merge request is untouched

  @P0
  Scenario: A batch trigger creates isolated jobs per repository
    Given a batch lists repository "orders-service", repository "web-console", and one invalid entry
    When the trigger runs once
    Then one independent job is created per valid repository
    And the invalid entry is reported without hiding the valid jobs
    And no file content is read by the trigger

  @P0
  Scenario: A language runner updates docs from actual source content
    Given repository "web-console" (js-ts) changed source files
    When the js-ts llm-docs runner runs
    Then it reads one batch delta with actual changed source content
    And the prompt contains that content and no fixture marker
    Then it changes only files under docs/llm
    And one merge request is merged after checks pass
