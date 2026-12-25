use pemo_orchestrator::executor::{build_k8s_job_manifest, validate_k8s_job_manifest, JobPodSpec};
use serde_json::{json, Value};
use uuid::Uuid;

fn valid_spec() -> JobPodSpec {
    JobPodSpec {
        job_id: Uuid::new_v4(),
        attempt: 1,
        recipe: "llm-docs".into(),
        token: "job-jwt-token".into(),
        image: "pemo/runner-llm-docs:dev".into(),
        limits: json!({"cpu": "1", "memory": "2Gi"}),
        runtime_class: "pemo-sandbox".into(),
        namespace: "pemo".into(),
        ttl_seconds: 600,
        deadline_sec: 600,
        env: vec![(
            "PEMO_ORCHESTRATOR_URL".into(),
            "http://orchestrator:9000".into(),
        )],
    }
}

#[test]
fn accepted_task_manifest_is_one_virtualized_non_root_container() {
    let manifest = build_k8s_job_manifest(&valid_spec()).expect("valid task pod manifest");
    assert_eq!(manifest["kind"], "Job");
    assert_eq!(manifest["spec"]["backoffLimit"], 0);
    assert_eq!(manifest["spec"]["ttlSecondsAfterFinished"], 600);
    let pod = &manifest["spec"]["template"]["spec"];
    assert_eq!(pod["runtimeClassName"], "pemo-sandbox");
    assert_eq!(pod["automountServiceAccountToken"], false);
    let containers = pod["containers"].as_array().unwrap();
    assert_eq!(containers.len(), 1);
    assert_eq!(containers[0]["name"], "runner");
    assert_eq!(
        containers[0]["securityContext"]["readOnlyRootFilesystem"],
        true
    );
    assert_eq!(containers[0]["securityContext"]["runAsNonRoot"], true);
    assert_eq!(containers[0]["securityContext"]["runAsUser"], 65534);
    assert_eq!(
        containers[0]["securityContext"]["allowPrivilegeEscalation"],
        false
    );
    assert_eq!(containers[0]["resources"]["limits"]["cpu"], "1");
    assert_eq!(containers[0]["resources"]["limits"]["memory"], "2Gi");
    let volumes = pod["volumes"].as_array().unwrap();
    assert_eq!(volumes.len(), 1);
    assert!(
        volumes[0].get("emptyDir").is_some(),
        "workspace must be emptyDir"
    );
    assert!(validate_k8s_job_manifest(&manifest).is_ok());
}

fn mutate(path: &str, value: Value) -> Result<(), String> {
    let mut manifest = build_k8s_job_manifest(&valid_spec()).unwrap();
    let mut current = &mut manifest;
    let parts: Vec<String> = path
        .split('/')
        .filter(|p| !p.is_empty())
        .map(str::to_string)
        .collect();
    for part in &parts[..parts.len() - 1] {
        current = current
            .get_mut(part)
            .ok_or_else(|| format!("bad path {path}"))?;
    }
    let last = parts.last().unwrap();
    if value.is_null() {
        current.as_object_mut().unwrap().remove(last);
    } else {
        current.as_object_mut().unwrap().insert(last.clone(), value);
    }
    validate_k8s_job_manifest(&manifest).map_err(|err| format!("{}: {}", err.code, err.message))
}

#[test]
fn forbidden_container_properties_are_rejected() {
    let cases: Vec<(&str, &str)> = vec![
        ("/spec/template/spec/runtimeClassName", "\"runc\""),
        ("/spec/template/spec/runtimeClassName", "null"),
        ("/spec/template/spec/automountServiceAccountToken", "true"),
        ("/spec/template/spec/hostNetwork", "true"),
        (
            "/spec/template/spec/containers/0/securityContext/readOnlyRootFilesystem",
            "false",
        ),
        (
            "/spec/template/spec/containers/0/securityContext/runAsNonRoot",
            "false",
        ),
        (
            "/spec/template/spec/containers/0/securityContext/runAsUser",
            "0",
        ),
        (
            "/spec/template/spec/containers/0/securityContext/allowPrivilegeEscalation",
            "true",
        ),
        (
            "/spec/template/spec/containers/0/securityContext/capabilities/drop",
            "[]",
        ),
        (
            "/spec/template/spec/containers/0/resources/limits/cpu",
            "null",
        ),
        (
            "/spec/template/spec/containers/0/resources/limits/memory",
            "null",
        ),
        ("/spec/template/spec/containers/0/name", "\"sidecar\""),
        (
            "/spec/template/spec/containers/0/env/0/valueFrom/secretKeyRef",
            "{\"name\":\"api\",\"key\":\"token\"}",
        ),
        ("/spec/template/spec/volumes/0/emptyDir", "null"),
    ];
    for (path, raw) in cases {
        let value: Value = serde_json::from_str(raw).unwrap();
        let result = mutate(path, value);
        assert!(
            result.is_err(),
            "mutating {path} to {raw} must be rejected by the container gate"
        );
    }
    // Extra container is rejected.
    let mut manifest = build_k8s_job_manifest(&valid_spec()).unwrap();
    let extra = manifest["spec"]["template"]["spec"]["containers"][0].clone();
    manifest["spec"]["template"]["spec"]["containers"]
        .as_array_mut()
        .unwrap()
        .push(extra);
    assert!(validate_k8s_job_manifest(&manifest).is_err());
    // Mounting the service account token is rejected.
    let mut manifest = build_k8s_job_manifest(&valid_spec()).unwrap();
    manifest["spec"]["template"]["spec"]["containers"][0]["volumeMounts"]
        .as_array_mut()
        .unwrap()
        .push(json!({"name": "sa-token", "mountPath": "/var/run/secrets/kubernetes.io/serviceaccount"}));
    assert!(validate_k8s_job_manifest(&manifest).is_err());
}

#[test]
fn runner_image_is_single_non_root_container_without_secrets_or_pi() {
    let dockerfile = include_str!("../../../deploy/images/runner.Dockerfile");
    assert!(
        dockerfile.contains("USER 65534:65534"),
        "runner image must be non-root"
    );
    assert!(dockerfile.contains("ENTRYPOINT [\"/usr/local/bin/pemo-runner\"]"));
    assert!(
        !dockerfile.contains("PEMO_FIXTURE_TOKEN")
            && !dockerfile.contains("PEMO_INTERNAL_SECRET")
            && !dockerfile.contains("PASSWORD"),
        "runner image must not bake credentials or secrets"
    );
    for forbidden in ["node", "npm", "npx"] {
        assert!(
            !dockerfile
                .to_lowercase()
                .contains(&format!("install {forbidden}"))
                && !dockerfile.contains(&format!("FROM {forbidden}")),
            "runner-llm-docs image must not install Node/Pi ({forbidden})"
        );
    }
    assert!(dockerfile.contains("pemo-runner"));
    assert!(dockerfile.contains("PEMO_WORKSPACE=/workspace"));
}
