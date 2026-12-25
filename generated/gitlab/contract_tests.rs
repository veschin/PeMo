use crate::client::*;
use crate::types::*;

#[test]
fn fixtures_deserialize_into_generated_entity_types() {
    let _: Branch = serde_json::from_str(
        r###"{"name":"fixture","project_id":101,"sha":"fixture","short_id":"fixture"}"###,
    )
    .expect("fixture branch deserializes");
    let _: Commit = serde_json::from_str(
        r###"{"actions":{"fixture":true},"branch":"main","id":"fixture","project_id":101}"###,
    )
    .expect("fixture commit deserializes");
    let _: MergeRequest = serde_json::from_str(r###"{"description":"fixture","id":1,"iid":1,"merged_at":"2026-01-01T00:00:00Z","project_id":101,"sha":"fixture","source_branch":"main","state":"opened","target_branch":"main","title":"fixture","web_url":"http://mock-gitlab:8080/demo/fixture"}"###).expect("fixture merge_request deserializes");
    let _: Project = serde_json::from_str(r###"{"archived":false,"default_branch":"main","id":1,"name":"fixture","path_with_namespace":"README.md","web_url":"http://mock-gitlab:8080/demo/fixture"}"###).expect("fixture project deserializes");
    let _: RepositoryFile = serde_json::from_str(r###"{"content":"fixture","file_path":"README.md","last_commit_id":"fixture","project_id":101,"ref":"fixture"}"###).expect("fixture repository_file deserializes");
    assert_eq!(
        serde_json::to_string(&MergeRequestState::Opened).unwrap(),
        r###""opened""###
    );
    assert_eq!(
        serde_json::to_string(&MergeRequestState::Merged).unwrap(),
        r###""merged""###
    );
    assert_eq!(
        serde_json::to_string(&MergeRequestState::Closed).unwrap(),
        r###""closed""###
    );
}

#[test]
fn generated_key_types_exist() {
    let _: BranchKey = BranchKey {
        project_id: 1,
        name: "fixture".to_string(),
    };
    let _: CommitKey = CommitKey {
        project_id: 1,
        id: "fixture".to_string(),
    };
    let _: MergeRequestKey = MergeRequestKey {
        project_id: 1,
        iid: 1,
    };
    let _: ProjectKey = ProjectKey { id: 1 };
    let _: RepositoryFileKey = RepositoryFileKey {
        project_id: 1,
        file_path: "fixture".to_string(),
        r#ref: "fixture".to_string(),
    };
}

#[test]
fn idempotency_key_validation() {
    assert!(IdempotencyKey::new("").is_err());
    assert!(IdempotencyKey::new("llm-docs:101:abc:mr").is_ok());
}
