Feature: Scheduled delivery of Jira backlog tasks
  As a service team
  I want ready Jira tasks delivered as merge requests daily
  So that routine backlog work progresses without manual kickoff

  Background:
    Given the Jira and GitLab connectors are configured
    And service "payments-api" is mapped to GitLab repository "payments-api"

  Scenario: A ready Jira task produces one merge request
    Given Jira task PAY-101 is ready for service "payments-api"
    When the daily backlog runner runs
    Then GitLab has one merge request linked to PAY-101
    And PAY-101 is not selected again while its merge request is open

  Scenario: Two runners cannot take the same Jira task
    Given Jira task PAY-102 is ready for service "payments-api"
    When two backlog runners attempt to claim PAY-102 at the same time
    Then exactly one runner processes PAY-102
    And the other runner creates no branch or merge request

  Scenario: A task without a mapped repository is not started
    Given Jira task PAY-103 names service "unknown-service"
    And no GitLab repository is mapped to "unknown-service"
    When the daily backlog runner runs
    Then PAY-103 is skipped with a recorded reason
    And no GitLab mutation occurs
    And PAY-103 keeps its Jira status

  @proposal
  Scenario: A task cancelled before execution is not delivered
    Given a backlog job was created for Jira task PAY-104
    When PAY-104 moves to Cancelled in Jira before the runner starts work
    Then the runner stops the job without creating a merge request
    And the job records the observed task state

  Scenario: A change that fails verification is not published
    Given the runner produced a code change for PAY-105
    When the repository check fails in the sandbox
    Then no merge request is created
    And PAY-105 keeps its Jira status
    And the failed check is recorded on the job

  Scenario: A resumed job does not duplicate the merge request
    Given the job for PAY-106 created a merge request and stopped before recording completion
    When a runner resumes the job
    Then the existing merge request is reused
    And the job completes once

  Scenario: Jira outage prevents claiming work
    Given the Jira connector is unavailable
    When the daily backlog runner starts
    Then no task is claimed
    And no GitLab mutation occurs
    And the run is recorded as retryable

  Scenario: Task text cannot widen the runner's target
    Given Jira task PAY-107 for service "payments-api" asks to change repository "billing-admin"
    When the runner executes PAY-107
    Then the runner mutates only repository "payments-api"
    And no mutation is sent for "billing-admin"
    And the policy rejection is recorded on the job
