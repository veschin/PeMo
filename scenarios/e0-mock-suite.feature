Feature: Mock suite contract and state

  @P0
  Scenario: Reset restores the fixture state
    Given the mock suite handled requests that changed state
    When the client calls POST /_admin/reset
    Then every mock returns its initial fixture data

  @P0
  Scenario: Missing token is rejected without state change
    Given the GitLab mock is reset
    When a client calls GET /api/v4/projects without a token
    Then the response is 401
    And the project list is unchanged

  @P0
  Scenario: Stale Confluence update returns 409 and keeps the page
    Given page 1001 is at version 5
    When a client updates it with version 4
    Then the response is 409
    And the page remains at version 5

  @P0
  Scenario: LLM mock rejects reasoning_effort medium
    When a client sends reasoning_effort "medium" to /v1/chat/completions
    Then the response is 400
    And the error names the allowed efforts
    And no completion is counted

  @P0
  Scenario: GitLab idempotency key returns one merge request
    Given a merge request was created with idempotency key K
    When the same mutation is sent with key K
    Then the response returns the same merge request
    And the same key with different input returns 409

  @P1
  Scenario: Fault injection fails one request and then recovers
    Given fault injection is enabled for the next GitLab request
    When a client calls the next GitLab endpoint
    Then the response is 503
    And the following request succeeds

  @P0
  Scenario: Mock LLM requires fixture source content instead of a marker
    Given the LLM mock has no known fixture source content in the request
    When the client sends a chat request with only a fixture marker
    Then the response is 422
    And the error code is fixture_unmatched
    And no completion is counted
