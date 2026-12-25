Feature: Automated unit-test generation

  Scenario: Changed source produces a unit-test merge request
    Given the service source changed since the last test generation
    When the unit-test runner runs
    Then GitLab has one merge request with tests only under tests/
    And the tests pass on the current code and fail on a broken copy

  Scenario: Unchanged source produces no merge request
    Given the source has no changes since the last successful test generation
    When the unit-test runner runs
    Then no branch or merge request is created

  Scenario: A proposed test change touching production code is rejected
    Given the generated change modifies a file outside tests/
    When the runner validates the candidate change
    Then the job stops without committing or merging

  Scenario: Generated tests that fail on the current code are rejected
    Given the generated tests fail on the current source
    When the runner verifies them
    Then no merge request is created
    And the job fails with the test output

  Scenario: Generated tests that do not catch a broken implementation are rejected
    Given the generated tests pass on the current source
    And the tests also pass on a deliberately broken copy
    When the runner verifies them
    Then no merge request is created
    And the job fails with tests_not_effective

  Scenario: A resumed job does not duplicate the merge request
    Given the runner created a merge request and stopped before recording completion
    When a runner resumes the job
    Then the existing merge request is reused
    And no second merge request is created

  Scenario: Two runners do not process the same service at once
    Given two unit-test runners target the same service
    When both attempt to claim the work
    Then one runner processes the service
    And the other runner does not create a branch or merge request

  Scenario: An LLM proxy outage leaves the repository unchanged
    Given the LLM proxy connector is unavailable
    When the unit-test runner starts
    Then no branch or merge request is created
    And the job is retryable from the failed step

  @P0
  Scenario: Unit tests are generated from actual changed source content
    Given the service source changed
    When the unit-test runner runs
    Then one batch delta carries the actual changed source content
    And the model prompt contains that content and no fixture marker
    And the generated tests pass on current code and fail on a broken copy
