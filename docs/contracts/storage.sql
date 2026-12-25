-- PeMo PostgreSQL 16 service storage contract (schema: core)
-- Single store for jobs, durable steps, idempotent actions/audit, artifacts,
-- connector sync runs, and canonical cross-connector entity links.

CREATE SCHEMA IF NOT EXISTS core;

CREATE TABLE IF NOT EXISTS core.jobs (
    job_id          TEXT PRIMARY KEY,
    recipe          TEXT NOT NULL,
    target_key      TEXT NOT NULL,
    target_json     JSONB NOT NULL,
    input_version   TEXT NOT NULL,
    image           TEXT NOT NULL,
    auto_merge      BOOLEAN NOT NULL DEFAULT TRUE,
    status          TEXT NOT NULL CHECK (status IN (
        'queued', 'running', 'completed', 'noop', 'awaiting_review',
        'stale_base', 'failed', 'cancelled'
    )),
    attempt         INTEGER NOT NULL DEFAULT 0 CHECK (attempt >= 0),
    max_attempts    INTEGER NOT NULL DEFAULT 3 CHECK (max_attempts >= 1),
    lease_owner     TEXT,
    lease_until     TIMESTAMPTZ,
    budget_json     JSONB NOT NULL,
    usage_json      JSONB NOT NULL DEFAULT '{"turns":0,"tokens":0,"cost_usd":0.0}'::jsonb,
    trace_id        TEXT NOT NULL,
    pod_name        TEXT,
    error_code      TEXT,
    error_message   TEXT,
    retryable       BOOLEAN NOT NULL DEFAULT FALSE,
    deadline_at     TIMESTAMPTZ NOT NULL,
    created_at      TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    updated_at      TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    finished_at     TIMESTAMPTZ,
    retain_until    TIMESTAMPTZ NOT NULL DEFAULT (NOW() + INTERVAL '90 days'),
    UNIQUE (recipe, target_key, input_version)
);

-- Enforce single active owner per target_key (NFR-02, FR-O-04).
CREATE UNIQUE INDEX IF NOT EXISTS uq_core_jobs_active_target
    ON core.jobs (target_key)
    WHERE status = 'running';

CREATE INDEX IF NOT EXISTS idx_core_jobs_status_lease
    ON core.jobs (status, lease_until);

CREATE TABLE IF NOT EXISTS core.job_steps (
    job_id          TEXT NOT NULL REFERENCES core.jobs(job_id) ON DELETE CASCADE,
    step_name       TEXT NOT NULL,
    step_order      INTEGER NOT NULL CHECK (step_order >= 0),
    input_hash      TEXT NOT NULL,
    status          TEXT NOT NULL CHECK (status IN ('running', 'completed', 'failed')),
    output_json     JSONB,
    output_hash     TEXT,
    artifact_id     TEXT,
    error_code      TEXT,
    error_message   TEXT,
    retryable       BOOLEAN NOT NULL DEFAULT FALSE,
    tokens_used     BIGINT NOT NULL DEFAULT 0,
    cost_usd        DOUBLE PRECISION NOT NULL DEFAULT 0.0,
    started_at      TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    finished_at     TIMESTAMPTZ,
    retain_until    TIMESTAMPTZ NOT NULL DEFAULT (NOW() + INTERVAL '90 days'),
    PRIMARY KEY (job_id, step_name)
);

CREATE TABLE IF NOT EXISTS core.actions (
    idempotency_key TEXT PRIMARY KEY,
    job_id          TEXT NOT NULL,
    connector       TEXT NOT NULL,
    operation       TEXT NOT NULL,
    target_key      TEXT NOT NULL,
    input_hash      TEXT NOT NULL,
    status          TEXT NOT NULL CHECK (status IN ('pending', 'succeeded', 'failed')),
    external_id     TEXT,
    response_json   JSONB,
    error_code      TEXT,
    duration_ms     BIGINT NOT NULL DEFAULT 0,
    created_at      TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    updated_at      TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    retain_until    TIMESTAMPTZ NOT NULL DEFAULT (NOW() + INTERVAL '90 days')
);

CREATE INDEX IF NOT EXISTS idx_core_actions_job
    ON core.actions (job_id, created_at);

-- PostgreSQL-only artifact storage (<= 1 MiB per artifact, <= 16 MiB per job).
CREATE TABLE IF NOT EXISTS core.artifacts (
    artifact_id     TEXT PRIMARY KEY,
    job_id          TEXT NOT NULL REFERENCES core.jobs(job_id) ON DELETE CASCADE,
    step_name       TEXT NOT NULL,
    media_type      TEXT NOT NULL,
    sha256          TEXT NOT NULL,
    size_bytes      INTEGER NOT NULL CHECK (size_bytes >= 0 AND size_bytes <= 1048576),
    payload         BYTEA NOT NULL,
    created_at      TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    retain_until    TIMESTAMPTZ NOT NULL DEFAULT (NOW() + INTERVAL '30 days')
);

CREATE INDEX IF NOT EXISTS idx_core_artifacts_job
    ON core.artifacts (job_id);

CREATE TABLE IF NOT EXISTS core.connector_runs (
    run_id          TEXT PRIMARY KEY,
    connector       TEXT NOT NULL,
    contract_ver    INTEGER NOT NULL,
    status          TEXT NOT NULL CHECK (status IN ('running', 'succeeded', 'failed')),
    cursor_before   TEXT,
    cursor_after    TEXT,
    items_new       INTEGER NOT NULL DEFAULT 0,
    items_changed   INTEGER NOT NULL DEFAULT 0,
    items_missing   INTEGER NOT NULL DEFAULT 0,
    error_code      TEXT,
    error_message   TEXT,
    started_at      TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    finished_at     TIMESTAMPTZ,
    retain_until    TIMESTAMPTZ NOT NULL DEFAULT (NOW() + INTERVAL '90 days')
);

CREATE TABLE IF NOT EXISTS core.connector_cursors (
    connector       TEXT PRIMARY KEY,
    cursor_value    TEXT NOT NULL,
    updated_at      TIMESTAMPTZ NOT NULL DEFAULT NOW()
);

CREATE TABLE IF NOT EXISTS core.entity_links (
    link_kind       TEXT NOT NULL,
    source_key      TEXT NOT NULL,
    target_key      TEXT NOT NULL,
    metadata_json   JSONB NOT NULL DEFAULT '{}'::jsonb,
    owner           TEXT NOT NULL DEFAULT 'config',
    updated_at      TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    PRIMARY KEY (link_kind, source_key)
);

-- Seed canonical fixture links (owned by configuration, read-only for runners).
INSERT INTO core.entity_links (link_kind, source_key, target_key, metadata_json, owner)
VALUES
    ('service_repo', 'orders-service', '101', '{"path":"demo/orders-service","language":"python"}'::jsonb, 'config'),
    ('service_repo', 'payments-api', '102', '{"path":"demo/payments-api","language":"java"}'::jsonb, 'config')
ON CONFLICT (link_kind, source_key) DO NOTHING;
