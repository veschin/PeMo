#!/usr/bin/env python3
"""Apply generated GitLab DDL on PostgreSQL 16 and verify view/change contract."""
from __future__ import annotations

import json
import os
import subprocess
import sys
import urllib.parse
from pathlib import Path

import yaml

ROOT = Path(__file__).resolve().parents[2]
DB_URL = os.environ.get("PEMO_TEST_DATABASE_URL", "postgres://pemo:pemo@127.0.0.1:5432/pemo_test")
MANIFEST = ROOT / "crates/pemo-connector-build/manifests/gitlab.yaml"
OUT = ROOT / "generated/gitlab"
METADATA = [
    "entity_key",
    "target_key",
    "record_version",
    "content_hash",
    "first_seen_at",
    "last_seen_at",
    "changed_at",
    "missing_since",
    "is_missing",
    "change_kind",
]


def psql(sql: str) -> str:
    parsed = urllib.parse.urlparse(DB_URL)
    env = os.environ.copy()
    env["PGPASSWORD"] = parsed.password or "pemo"
    result = subprocess.run(
        [
            "psql", "-h", parsed.hostname or "127.0.0.1", "-p", str(parsed.port or 5432),
            "-U", parsed.username or "pemo", "-d", (parsed.path or "/pemo_test").lstrip("/"),
            "-v", "ON_ERROR_STOP=1", "-At", "-c", sql,
        ],
        env=env, capture_output=True, text=True, timeout=30, check=False,
    )
    if result.returncode != 0:
        raise RuntimeError(f"psql failed: {result.stderr}\nSQL: {sql}")
    return result.stdout.strip()


def run(cmd: list[str]) -> None:
    result = subprocess.run(cmd, cwd=ROOT, capture_output=True, text=True, timeout=60, check=False)
    if result.returncode != 0:
        raise RuntimeError(f"command failed: {' '.join(cmd)}\n{result.stdout}\n{result.stderr}")


def main() -> int:
    manifest = yaml.safe_load(MANIFEST.read_text(encoding="utf-8"))
    run([str(ROOT / "target/debug/pemo-connector-build"), "generate", "--manifest", str(MANIFEST), "--out", str(OUT)])
    run([str(ROOT / "target/debug/pemo-connector-build"), "check", "--manifest", str(MANIFEST), "--out", str(OUT)])
    psql("CREATE TABLE IF NOT EXISTS public.pemo_unrelated_keep (id int PRIMARY KEY); INSERT INTO public.pemo_unrelated_keep VALUES (1) ON CONFLICT DO NOTHING;")
    psql("DROP SCHEMA IF EXISTS facts CASCADE;")
    # Apply twice to prove idempotent DDL application.
    for _ in range(2):
        parsed = urllib.parse.urlparse(DB_URL)
        env = os.environ.copy()
        env["PGPASSWORD"] = parsed.password or "pemo"
        result = subprocess.run(
            [
                "psql", "-h", parsed.hostname or "127.0.0.1", "-p", str(parsed.port or 5432),
                "-U", parsed.username or "pemo", "-d", (parsed.path or "/pemo_test").lstrip("/"),
                "-v", "ON_ERROR_STOP=1", "-q", "-f", str(OUT / "ddl.sql"),
            ],
            env=env, capture_output=True, text=True, timeout=30, check=False,
        )
        if result.returncode != 0:
            raise RuntimeError(f"DDL apply failed: {result.stderr}")
    assert psql("SELECT count(*) FROM public.pemo_unrelated_keep;") == "1", "unrelated schema was altered"

    connector = manifest["name"]
    major = manifest["contract_version"].split(".")[0]
    for entity in manifest["entities"]:
        view = f"facts.{connector}_{entity['name']}_v{major}"
        rows = psql(
            f"SELECT column_name FROM information_schema.columns WHERE table_schema='facts' AND table_name='{connector}_{entity['name']}_v{major}' ORDER BY column_name;"
        ).splitlines()
        expected = sorted(set(METADATA) | set(entity["fields"].keys()))
        assert rows == expected, f"{view} columns {rows} != {expected}"

    psql(
        "INSERT INTO facts.sync_state (connector,target_key,cursor,last_success_run_id,last_success_at,snapshot_complete) "
        "VALUES ('gitlab','repository:101',NULL,7,now(),true) "
        "ON CONFLICT (connector,target_key) DO UPDATE SET last_success_run_id=7, last_success_at=now();"
    )
    psql(
        "INSERT INTO facts.gitlab_project (entity_key,target_key,record_version,content_hash,payload,first_seen_run_id,last_changed_run_id,last_run_id) "
        "VALUES ('project:101','repository:101','7','hash-1','{\"id\":101,\"name\":\"orders-service\",\"path_with_namespace\":\"demo/orders-service\",\"default_branch\":\"main\",\"web_url\":\"http://mock-gitlab:8080/demo/orders-service\",\"archived\":false}',7,7,7) "
        "ON CONFLICT (entity_key) DO NOTHING;"
    )
    row = psql("SELECT change_kind || '|' || is_missing FROM facts.gitlab_project_v1 WHERE entity_key='project:101';")
    assert row == "new|false", row
    psql("UPDATE facts.sync_state SET last_success_run_id=8 WHERE connector='gitlab' AND target_key='repository:101';")
    psql("UPDATE facts.gitlab_project SET last_changed_run_id=8, last_run_id=8 WHERE entity_key='project:101';")
    row = psql("SELECT change_kind FROM facts.gitlab_project_v1 WHERE entity_key='project:101';")
    assert row == "changed", row
    psql("UPDATE facts.gitlab_project SET missing_since=now() WHERE entity_key='project:101';")
    row = psql("SELECT change_kind || '|' || is_missing FROM facts.gitlab_project_v1 WHERE entity_key='project:101';")
    assert row == "missing|true", row

    psql("DROP SCHEMA IF EXISTS facts CASCADE; DROP TABLE IF EXISTS public.pemo_unrelated_keep;")
    print(json.dumps({
        "connector": connector,
        "entities_checked": [e["name"] for e in manifest["entities"]],
        "ddl_applied_twice": True,
        "view_states": ["new", "changed", "missing"],
        "unrelated_schema_untouched": True,
    }))
    print("connector builder e2e ok")
    return 0


if __name__ == "__main__":
    sys.exit(main())
