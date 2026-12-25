Feature: Daily Confluence ingestion into RAG
  As a knowledge platform team
  I want current Confluence pages indexed in RAG daily
  So that answers use up-to-date organization knowledge

  Background:
    Given the Confluence and RAG connectors are configured
    And the RAG runner runs daily

  Scenario: Daily batch indexes every current page
    Given Confluence contains pages "Onboarding" and "Release Policy"
    When the daily RAG batch runs
    Then RAG contains the current content of "Onboarding" and "Release Policy"
    And both pages are accounted for in the run summary

  Scenario: An unchanged page is not re-embedded
    Given page "Onboarding" has the same version as in the last successful ingestion
    When the daily RAG batch runs
    Then "Onboarding" is skipped without calling the LLM proxy
    And the existing RAG content for "Onboarding" stays unchanged

  Scenario: A changed page replaces its previous chunks
    Given RAG contains chunks of page "Release Policy" at version 3
    When Confluence reports "Release Policy" at version 4
    And the daily RAG batch runs
    Then RAG contains the chunks of version 4
    And chunks of version 3 are no longer present for that page

  Scenario: A retry after a RAG write does not duplicate chunks
    Given a page job wrote chunks of "Onboarding" version 4 to RAG and stopped before recording completion
    When a runner resumes the page job
    Then RAG contains exactly one set of chunks for "Onboarding" version 4
    And the job completes once

  Scenario: One failed page does not fail the whole batch
    Given the LLM proxy connector fails while processing page "Release Policy"
    When the daily batch runs
    Then "Onboarding" remains indexed in RAG
    And "Release Policy" is recorded as failed with the proxy error
    And a retry processes only "Release Policy"

  Scenario: Two runners do not index the same page concurrently
    Given two RAG runners start the daily batch at the same time
    When both claim work from the batch
    Then each page is claimed by exactly one runner
    And no page produces duplicate chunks

  Scenario: A failed Confluence sync preserves the existing index
    Given RAG contains pages from the previous successful sync
    When the Confluence connector fails before completing a sync
    Then no page is marked missing or deleted
    And the previous RAG mapping remains valid
    And the connector run is recorded as failed

  @proposal
  Scenario: An archived page is removed from RAG after a successful full sync
    Given RAG contains page "Old Policy" from the previous successful sync
    And the current successful Confluence sync no longer contains "Old Policy"
    When the daily RAG batch completes
    Then "Old Policy" is removed from RAG
