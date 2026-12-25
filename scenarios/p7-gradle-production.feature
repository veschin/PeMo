Feature: Production Java/Gradle readiness (Wave P7)
  As a platform engineer
  I want PeMo to work out of the box with real multi-module Java/Gradle repositories and GitLab API v4
  So that llm-docs and unit-tests run reliably without hardcoded paths, 30s timeouts, or retry cache traps

  @bad @P0
  Scenario: Invalid pricing or negative timeout configuration is rejected
    Given connector-llm is configured with negative token pricing rates
    When a completion request is evaluated
    Then connector-llm fails with error code invalid_pricing_config
    And invariant: zero upstream LLM requests are sent and zero job usage is mutated

  @bad @P0
  Scenario: Path traversal or shell injection in TargetSpec config is rejected
    Given a job target specifies source_paths containing ".." or verify_cmd containing "; rm -rf /"
    When the orchestrator validates the job creation request
    Then the request fails with HTTP 400 and error code invalid_target_config or unsafe_verify_cmd
    And invariant: zero job rows are persisted in PostgreSQL

  @bad @P0
  Scenario: GitLab API v4 rejects missing ref, oversized archive, and tar path traversal
    Given connector-gitlab operates in GitLab API v4 mode
    When upstream returns 404 for a branch, an archive exceeding max_bytes, or a tar entry containing ".."
    Then connector-gitlab returns not_found, snapshot_limit_exceeded, or upstream_response_invalid
    And invariant: zero per-file get_file calls are made and zero mutations occur

  @bad @P0
  Scenario: Docs-only commit in GitLab API v4 compare produces a no-op
    Given GitLab API v4 compare reports changes only under docs/llm/
    When connector-gitlab computes get_delta
    Then files is empty and the recipe completes as noop
    And invariant: zero LLM calls, zero archive downloads, and zero MRs are created

  @bad @P0
  Scenario: Gradle compile or Checkstyle failure exhausts bounded repair loop and blocks MR
    Given the model repeatedly generates uncompilable or Checkstyle-violating Java tests
    When the unit-tests runner executes verify_cmd with bounded repair loop
    Then each repair round uses a distinct step name and input_hash with compiler/Checkstyle error feedback
    And after max_repairs is exhausted the job fails with java_compile_failed or checkstyle_failed and retryable=false
    And invariant: zero commits and zero MRs are created and workspace overlay is restored clean

  @bad @P0
  Scenario: Coverage threshold failure blocks MR creation
    Given jacoco.xml reports line coverage below configured min_line_coverage_pct
    When the verifier evaluates the coverage report
    Then verification fails with coverage_below_threshold
    And invariant: zero commits and zero MRs are created

  @happy @P0
  Scenario: Long LLM completion uses 180s timeout, SSE streaming, accurate prompt/completion billing, and clears old retry errors
    Given runner and connector-llm use 180s ClientTimeout and stream=true by default
    And a job previously recorded lease_expired on attempt 1
    When attempt 2 completes via connector-llm with prompt_tokens and completion_tokens
    Then cost_usd matches configured per-1M prompt and completion rates
    And WireLlmResp exposes prompt_tokens and completion_tokens
    And core.jobs clears error_code on terminal success

  @happy @P0
  Scenario: Multi-module Java repository runs llm-docs and unit-tests on non-main branch via GitLab API v4
    Given a repository stores sources under app/src/** on branch dev with test_prefix app/src/test/java/
    When connector-gitlab runs in GitLab API v4 mode and pemo-runner runs llm-docs and unit-tests
    Then get_source_version uses /tree metadata with zero get_file calls
    And get_delta returns real unified git diff from /compare plus archive contents
    And Gradle/Checkstyle/JaCoCo verifier passes and publishes 1 commit and 1 MR targeting branch dev

  @happy @P0
  Scenario: Bounded repair loop heals a first-attempt compile or Checkstyle error on round 1
    Given the model emits an uncompilable test on round 0 and fixes it when given the compiler error on round 1
    When the unit-tests runner executes the bounded repair loop
    Then round 1 runs under generate-r1 with a new input_hash including the error digest (never replaying cached broken round 0)
    And verification passes on round 1 and publishes exactly 1 commit and 1 MR within job budget
