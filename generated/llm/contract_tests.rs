use crate::client::*;
use crate::types::*;

#[test]
fn fixtures_deserialize_into_generated_entity_types() {
    let _: Completion = serde_json::from_str(r###"{"choices":{"fixture":true},"id":"fixture","model":"fixture","usage":{"fixture":true}}"###).expect("fixture completion deserializes");
}

#[test]
fn generated_key_types_exist() {
    let _: CompletionKey = CompletionKey {
        id: "fixture".to_string(),
    };
}

#[test]
fn idempotency_key_validation() {
    assert!(IdempotencyKey::new("").is_err());
    assert!(IdempotencyKey::new("llm-docs:101:abc:mr").is_ok());
}
