-- pemo storage contract (task 02). PostgreSQL 16 compatible.
-- Schema core holds jobs, step journal, actions, artifacts, connector runs and links.

CREATE SCHEMA IF NOT EXISTS core;

CREATE TABLE IF NOT EXISTS core.jobs (
    id uuid PRIMARY KEY,
    recipe text NOT NULL CHECK (recipe ~ '^[a-z][a-z0-9-]*$'),
    target_type text NOT NULL CHECK (target_type ~ '^[a-z][a-z0-9_]*$'),
    target_key text NOT NULL CHECK (length(target_key) > 0),
    target jsonb NOT NULL,
    input_version text NOT NULL CHECK (length(input_version) > 0),
    observed_at timestamptz NOT NULL,
    source text NOT NULL CHECK (source IN ('schedule', 'fact_event', 'manual')),
    status text NOT NULL CHECK (status IN ('queued', 'running', 'succeeded', 'failed', 'cancelled')),
    attempt integer NOT NULL DEFAULT 0 CHECK (attempt >= 0),
    max_attempts integer NOT NULL DEFAULT 3 CHECK (max_attempts BETWEEN 1 AND 10),
    image text NOT NULL CHECK (length(image) > 0),
    limits jsonb NOT NULL,
    budget jsonb NOT NULL,
    usage jsonb NOT NULL DEFAULT '{"turns":0,"tokens":0,"cost_usd":0}'::jsonb,
    trace_id text NOT NULL,
    executor text NOT NULL CHECK (executor IN ('local', 'kubernetes')),
    lease_owner text,
    lease_expires_at timestamptz,
    heartbeat_at timestamptz,
    next_attempt_at timestamptz,
    pod_ref text,
    error jsonb,
    trace jsonb NOT NULL DEFAULT '{}'::jsonb,
    created_at timestamptz NOT NULL DEFAULT now(),
    started_at timestamptz,
    finished_at timestamptz,
    deadline_at timestamptz NOT NULL,
    ttl_seconds integer NOT NULL DEFAULT 600 CHECK (ttl_seconds > 0),
    cleaned_at timestamptz,
    CONSTRAINT jobs_dedupe_key UNIQUE (recipe, target_key, input_version)
);

-- One active job per target: the target lock for the job duration (FR-O-04, NFR-02).
CREATE UNIQUE INDEX IF NOT EXISTS jobs_active_target_lock
    ON core.jobs (target_key)
    WHERE status IN ('queued', 'running');

CREATE INDEX IF NOT EXISTS jobs_status_idx ON core.jobs (status);
CREATE INDEX IF NOT EXISTS jobs_recipe_target_idx ON core.jobs (recipe, target_key, observed_at DESC);
CREATE INDEX IF NOT EXISTS jobs_lease_idx ON core.jobs (lease_expires_at) WHERE status = 'running';
CREATE INDEX IF NOT EXISTS jobs_queue_idx ON core.jobs (next_attempt_at) WHERE status = 'queued';
CREATE INDEX IF NOT EXISTS jobs_cleanup_idx ON core.jobs (finished_at)
    WHERE status IN ('succeeded', 'failed', 'cancelled') AND cleaned_at IS NULL;

CREATE TABLE IF NOT EXISTS core.job_steps (
    job_id uuid NOT NULL REFERENCES core.jobs(id) ON DELETE CASCADE,
    seq integer NOT NULL CHECK (seq > 0),
    name text NOT NULL CHECK (length(name) > 0),
    input_hash text NOT NULL CHECK (length(input_hash) > 0),
    output jsonb NOT NULL,
    output_hash text NOT NULL CHECK (length(output_hash) > 0),
    usage jsonb NOT NULL DEFAULT '{"turns":0,"tokens":0,"cost_usd":0}'::jsonb,
    artifact_refs jsonb NOT NULL DEFAULT '[]'::jsonb CONSTRAINT job_steps_artifact_refs_array CHECK (jsonb_typeof(artifact_refs) = 'array'),
    created_at timestamptz NOT NULL DEFAULT now(),
    PRIMARY KEY (job_id, name),
    UNIQUE (job_id, seq)
);

ALTER TABLE core.job_steps
    ADD COLUMN IF NOT EXISTS artifact_refs jsonb NOT NULL DEFAULT '[]'::jsonb;

DO $$
BEGIN
    IF NOT EXISTS (
        SELECT 1 FROM pg_constraint
        WHERE conrelid = 'core.job_steps'::regclass
          AND conname = 'job_steps_artifact_refs_array'
    ) THEN
        ALTER TABLE core.job_steps
            ADD CONSTRAINT job_steps_artifact_refs_array
            CHECK (jsonb_typeof(artifact_refs) = 'array');
    END IF;
END $$;

CREATE TABLE IF NOT EXISTS core.actions (
    action_id uuid PRIMARY KEY,
    connector text NOT NULL CHECK (length(connector) > 0),
    operation text NOT NULL CHECK (length(operation) > 0),
    idempotency_key text NOT NULL CHECK (length(idempotency_key) > 0),
    request_hash text NOT NULL CHECK (length(request_hash) > 0),
    target jsonb NOT NULL,
    job_id uuid REFERENCES core.jobs(id) ON DELETE SET NULL,
    sub text,
    external_id text,
    status text NOT NULL CHECK (status IN ('pending', 'succeeded', 'conflict', 'failed')),
    request_json jsonb NOT NULL DEFAULT '{}'::jsonb,
    response_json jsonb NOT NULL DEFAULT '{}'::jsonb,
    duration_ms integer CHECK (duration_ms IS NULL OR duration_ms >= 0),
    trace_id text,
    created_at timestamptz NOT NULL DEFAULT now(),
    UNIQUE (connector, idempotency_key)
);

CREATE INDEX IF NOT EXISTS actions_job_idx ON core.actions (job_id);
CREATE INDEX IF NOT EXISTS actions_external_idx ON core.actions (connector, external_id);

CREATE TABLE IF NOT EXISTS core.artifacts (
    id uuid PRIMARY KEY,
    job_id uuid NOT NULL REFERENCES core.jobs(id) ON DELETE CASCADE,
    step_name text,
    name text NOT NULL CHECK (length(name) > 0),
    content bytea NOT NULL,
    size_bytes integer NOT NULL CHECK (size_bytes >= 0 AND size_bytes <= 1048576),
    CONSTRAINT artifacts_size_matches CHECK (size_bytes = octet_length(content)),
    sha256 text NOT NULL CHECK (length(sha256) = 64),
    content_type text NOT NULL DEFAULT 'application/octet-stream',
    created_at timestamptz NOT NULL DEFAULT now(),
    expires_at timestamptz NOT NULL
);

CREATE INDEX IF NOT EXISTS artifacts_job_idx ON core.artifacts (job_id);
CREATE INDEX IF NOT EXISTS artifacts_expiry_idx ON core.artifacts (expires_at);

CREATE OR REPLACE FUNCTION core.check_artifact_limits() RETURNS trigger AS $$
DECLARE
    total_size bigint;
BEGIN
    IF NEW.size_bytes > 1048576 THEN
        RAISE EXCEPTION 'artifact_too_large' USING ERRCODE = 'check_violation';
    END IF;
    SELECT COALESCE(SUM(size_bytes), 0) INTO total_size
      FROM core.artifacts WHERE job_id = NEW.job_id AND id IS DISTINCT FROM NEW.id;
    IF total_size + NEW.size_bytes > 16777216 THEN
        RAISE EXCEPTION 'job_artifact_limit_exceeded' USING ERRCODE = 'check_violation';
    END IF;
    RETURN NEW;
END;
$$ LANGUAGE plpgsql;

DROP TRIGGER IF EXISTS artifacts_limits ON core.artifacts;
CREATE TRIGGER artifacts_limits
    BEFORE INSERT OR UPDATE ON core.artifacts
    FOR EACH ROW EXECUTE FUNCTION core.check_artifact_limits();

CREATE TABLE IF NOT EXISTS core.connector_runs (
    run_id bigserial PRIMARY KEY,
    connector text NOT NULL CHECK (length(connector) > 0),
    status text NOT NULL CHECK (status IN ('running', 'succeeded', 'failed', 'cancelled')),
    started_at timestamptz NOT NULL DEFAULT now(),
    finished_at timestamptz,
    cursor_before text,
    cursor_after text,
    counts_json jsonb NOT NULL DEFAULT '{}'::jsonb,
    error_json jsonb,
    trace_id text
);

CREATE INDEX IF NOT EXISTS connector_runs_connector_idx ON core.connector_runs (connector, started_at DESC);
CREATE INDEX IF NOT EXISTS connector_runs_status_idx ON core.connector_runs (status);

CREATE TABLE IF NOT EXISTS core.entity_links (
    from_type text NOT NULL CHECK (length(from_type) > 0),
    from_id text NOT NULL CHECK (length(from_id) > 0),
    link_type text NOT NULL CHECK (length(link_type) > 0),
    to_type text NOT NULL CHECK (length(to_type) > 0),
    to_id text NOT NULL CHECK (length(to_id) > 0),
    created_at timestamptz NOT NULL DEFAULT now(),
    PRIMARY KEY (from_type, from_id, link_type, to_type, to_id)
);

CREATE INDEX IF NOT EXISTS entity_links_to_idx ON core.entity_links (to_type, to_id, link_type);
