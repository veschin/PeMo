Feature: SDK guarantees for autonomous agent pipelines

  Scenario: A failed connector sync does not corrupt stored facts
    Given a connector stored facts from its last successful sync
    When the next sync fails before completion
    Then the stored facts remain from the last successful sync
    And the failed run is recorded

  Scenario: A runner resumes an interrupted pipeline from the last completed step
    Given a pipeline completed steps 1 and 2 and stopped during step 3
    When a runner resumes the pipeline
    Then step 1 and step 2 are not executed again
    And execution continues from step 3

  Scenario: A repeated external mutation is idempotent
    Given a pipeline already created an external resource with idempotency key K
    When the same step runs again with key K
    Then the existing external resource is reused
    And no second resource is created

  Scenario: Only one runner owns a work item at a time
    Given a work item is visible to two runners
    When both runners try to claim it
    Then only one runner executes it
    And the other runner does not execute its steps

  Scenario: A failed check stops the pipeline before mutation
    Given a pipeline requires a verification step before mutation
    When verification fails
    Then the pipeline stops
    And no mutation is sent through any connector

  Scenario: A runner cannot reach external systems or the LLM provider directly
    Given a runner executes custom software and LLM prompts
    When it attempts a network call outside the allowed connectors
    Then the call is blocked
    And the job fails with a policy error

  Scenario: An LLM proxy failure is recorded and the job stays retryable
    Given the LLM proxy connector returns an error
    When a pipeline step requires a model response
    Then the step is recorded as failed with the proxy error
    And no later mutation step runs
    And the job can resume from the failed step

  Scenario: Every job exposes a trace of steps, mutations and model cost
    Given a job completed with one model call and one merge request
    When an operator requests the job record
    Then the record lists each step, the mutation key and the model cost
