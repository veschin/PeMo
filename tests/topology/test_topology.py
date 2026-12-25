#!/usr/bin/env python3
"""Bad-path tests for mock topology validation."""

from __future__ import annotations

import importlib.util
import shutil
import tempfile
import unittest
from pathlib import Path

import yaml

ROOT = Path(__file__).resolve().parents[2]
SPEC = importlib.util.spec_from_file_location("validate_topology", ROOT / "scripts/validate_topology.py")
if SPEC is None or SPEC.loader is None:
    raise RuntimeError("cannot load topology validator")
MODULE = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(MODULE)


class TopologyTests(unittest.TestCase):
    def setUp(self):
        self.tmp = Path(tempfile.mkdtemp(prefix="pemo-topology-"))
        for rel in (
            "docs/contracts/shared.md",
            "deploy/compose/compose.yaml",
            "deploy/k8s/mocks.yaml",
        ):
            dest = self.tmp / rel
            dest.parent.mkdir(parents=True, exist_ok=True)
            shutil.copy2(ROOT / rel, dest)

    def tearDown(self):
        shutil.rmtree(self.tmp)

    def compose_path(self):
        return self.tmp / "deploy/compose/compose.yaml"

    def k8s_path(self):
        return self.tmp / "deploy/k8s/mocks.yaml"

    def load_compose(self):
        return yaml.safe_load(self.compose_path().read_text(encoding="utf-8"))

    def save_compose(self, data):
        self.compose_path().write_text(
            yaml.safe_dump(data, sort_keys=False), encoding="utf-8"
        )

    def load_k8s(self):
        return [
            d
            for d in yaml.safe_load_all(self.k8s_path().read_text(encoding="utf-8"))
            if d
        ]

    def save_k8s(self, docs):
        self.k8s_path().write_text(
            yaml.safe_dump_all(docs, sort_keys=False), encoding="utf-8"
        )

    def assert_invalid(self, fragment: str):
        errors = MODULE.validate(self.tmp)
        self.assertTrue(errors, "expected validation errors")
        self.assertTrue(
            any(fragment in e for e in errors), f"{fragment!r} not in {errors}"
        )

    def test_valid_topology(self):
        self.assertEqual(MODULE.validate(self.tmp), [])

    def test_compose_container_port_mismatch(self):
        data = self.load_compose()
        data["services"]["mock-suite"]["ports"] = ["18080:8081"]
        self.save_compose(data)
        self.assert_invalid("container port")

    def test_compose_alias_mismatch(self):
        data = self.load_compose()
        aliases = data["services"]["mock-suite"]["networks"]["pemo-mocks"]["aliases"]
        aliases[aliases.index("mock-rag")] = "mock-wrong"
        self.save_compose(data)
        self.assert_invalid("compose aliases")

    def test_kubernetes_service_port_mismatch(self):
        docs = self.load_k8s()
        for doc in docs:
            if doc.get("kind") == "Service" and doc["metadata"]["name"] == "mock-llm":
                doc["spec"]["ports"][0]["port"] = 8081
        self.save_k8s(docs)
        self.assert_invalid("port differs")

    def test_compose_missing_cap(self):
        data = self.load_compose()
        data["services"]["mock-suite"].pop("cpus", None)
        self.save_compose(data)
        self.assert_invalid("missing cpu or memory limit")

    def test_compose_over_cap(self):
        data = self.load_compose()
        data["services"]["mock-suite"]["cpus"] = 0.75
        self.save_compose(data)
        self.assert_invalid("total CPU")

    def test_compose_persistent_storage(self):
        data = self.load_compose()
        data["services"]["mock-suite"]["volumes"] = ["state:/var/lib/pemo"]
        self.save_compose(data)
        self.assert_invalid("persistent storage")

    def test_compose_external_egress_hosts(self):
        data = self.load_compose()
        data["services"]["mock-suite"]["extra_hosts"] = ["real.example:10.0.0.1"]
        self.save_compose(data)
        self.assert_invalid("external egress")

    def test_compose_database_dependency(self):
        data = self.load_compose()
        data["services"]["postgres"] = {
            "image": "postgres:16-alpine",
            "cpus": 0.1,
            "mem_limit": "64m",
        }
        self.save_compose(data)
        self.assert_invalid("database dependency")

    def test_compose_secret_env(self):
        data = self.load_compose()
        data["services"]["mock-suite"]["environment"] = {"REAL_SECRET_TOKEN": "x"}
        self.save_compose(data)
        self.assert_invalid("secret-like env")

    def test_kubernetes_secret_or_pvc(self):
        docs = self.load_k8s()
        docs.append(
            {
                "apiVersion": "v1",
                "kind": "Secret",
                "metadata": {"name": "bad", "namespace": "pemo-mocks"},
            }
        )
        self.save_k8s(docs)
        self.assert_invalid("forbidden Secret")

    def test_kubernetes_missing_limits(self):
        docs = self.load_k8s()
        for doc in docs:
            if doc.get("kind") == "Deployment":
                container = doc["spec"]["template"]["spec"]["containers"][0]
                container["resources"].pop("limits", None)
        self.save_k8s(docs)
        self.assert_invalid("misses cpu/memory limits")

    def test_kubernetes_over_cap(self):
        docs = self.load_k8s()
        for doc in docs:
            if doc.get("kind") == "Deployment":
                container = doc["spec"]["template"]["spec"]["containers"][0]
                container["resources"]["limits"]["cpu"] = "1"
        self.save_k8s(docs)
        self.assert_invalid("CPU limit exceeds cap")

    def test_resourcequota_missing_limits(self):
        docs = self.load_k8s()
        for doc in docs:
            if doc.get("kind") == "ResourceQuota":
                hard = doc["spec"]["hard"]
                hard.pop("limits.cpu", None)
                hard.pop("limits.memory", None)
        self.save_k8s(docs)
        self.assert_invalid("ResourceQuota misses limits.cpu")

    def test_resourcequota_wrong_namespace(self):
        docs = self.load_k8s()
        for doc in docs:
            if doc.get("kind") == "ResourceQuota":
                doc["metadata"]["namespace"] = "other"
        self.save_k8s(docs)
        self.assert_invalid("ResourceQuota is not in namespace pemo-mocks")

    def test_limitrange_wrong_namespace(self):
        docs = self.load_k8s()
        for doc in docs:
            if doc.get("kind") == "LimitRange":
                doc["metadata"]["namespace"] = "other"
        self.save_k8s(docs)
        self.assert_invalid("LimitRange is not in namespace pemo-mocks")

    def test_networkpolicy_wrong_namespace(self):
        docs = self.load_k8s()
        for doc in docs:
            if doc.get("kind") == "NetworkPolicy":
                doc["metadata"]["namespace"] = "other"
        self.save_k8s(docs)
        self.assert_invalid("NetworkPolicy is not in namespace pemo-mocks")

    def test_kubernetes_external_egress(self):
        docs = self.load_k8s()
        for doc in docs:
            if (
                doc.get("kind") == "NetworkPolicy"
                and doc["metadata"]["name"] == "mock-suite-deny-all"
            ):
                doc["spec"]["egress"] = [{"to": [{"ipBlock": {"cidr": "0.0.0.0/0"}}]}]
        self.save_k8s(docs)
        self.assert_invalid("external egress")

    def test_kubernetes_service_account_token(self):
        docs = self.load_k8s()
        for doc in docs:
            if doc.get("kind") == "Deployment":
                doc["spec"]["template"]["spec"].pop(
                    "automountServiceAccountToken", None
                )
        self.save_k8s(docs)
        self.assert_invalid("automountServiceAccountToken")

    def test_image_mismatch_between_environments(self):
        docs = self.load_k8s()
        for doc in docs:
            if doc.get("kind") == "Deployment":
                doc["spec"]["template"]["spec"]["containers"][0]["image"] = (
                    "pemo-mocks:other"
                )
        self.save_k8s(docs)
        data = self.load_compose()
        data["services"]["mock-suite"]["image"] = "pemo-mocks:other"
        self.save_compose(data)
        self.assert_invalid("differs from pemo-mocks:dev")


if __name__ == "__main__":
    unittest.main()
