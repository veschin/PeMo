use pemo_connector_sdk::helpers::{
    backoff_delay_ms, decode_page_cursor, encode_page_cursor, merge_pages, paginate,
    request_hash_for, ActionKey, Page, RetryPolicy,
};
use pemo_connector_sdk::http;
use pemo_connector_sdk::SdkError;
use serde_json::{json, Value};
use std::cell::Cell;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};

fn mock_projects(addr: std::net::SocketAddr) -> Vec<Value> {
    let response = http::request_with_host(
        "GET",
        &format!("http://{addr}/api/v4/projects?per_page=100"),
        Some("mock-gitlab"),
        &[
            ("Authorization".into(), "Bearer pemo-fixture-token".into()),
            ("PRIVATE-TOKEN".into(), "pemo-fixture-token".into()),
        ],
        None,
        Duration::from_secs(5),
    )
    .expect("mock projects request");
    assert_eq!(response.status, 200, "mock projects must be available");
    serde_json::from_slice(&response.body).expect("projects json")
}

fn fail_mock(addr: std::net::SocketAddr, count: u32, status: u16) {
    let body = json!({"fail": {"host": "mock-gitlab", "count": count, "status": status}});
    let response = http::request_with_host(
        "POST",
        &format!("http://{addr}/_admin/injection"),
        Some("mock-gitlab"),
        &[
            ("Content-Type".into(), "application/json".into()),
            ("Authorization".into(), "Bearer pemo-fixture-token".into()),
        ],
        Some(&serde_json::to_vec(&body).unwrap()),
        Duration::from_secs(5),
    )
    .expect("admin injection request");
    assert_eq!(response.status, 200);
}

#[test]
fn pagination_helpers_preserve_order_validate_cursors_and_dedupe_with_mock_data() {
    let mock = pemo_mocks::MockServer::start("127.0.0.1:0", None).expect("mock server");
    let projects = mock_projects(mock.addr);
    assert_eq!(projects.len(), 6, "{projects:?}");
    let expected_keys: Vec<String> = projects
        .iter()
        .map(|project| project["id"].to_string())
        .collect();

    let mut seen_cursors: Vec<Option<String>> = Vec::new();
    let items = paginate(
        |cursor| {
            seen_cursors.push(cursor.map(str::to_string));
            let page_number = match cursor {
                None => 1u32,
                Some(value) => decode_page_cursor(value)? + 1,
            };
            let index = (page_number - 1) as usize;
            let items = projects
                .get(index)
                .cloned()
                .into_iter()
                .collect::<Vec<Value>>();
            let next_cursor = if index + 1 < projects.len() {
                Some(encode_page_cursor(page_number))
            } else {
                None
            };
            Ok(Page { items, next_cursor })
        },
        |project: &Value| project["id"].to_string(),
        8,
        None,
    )
    .expect("paginated projects");
    let keys: Vec<String> = items
        .iter()
        .map(|project| project["id"].to_string())
        .collect();
    assert_eq!(keys, expected_keys, "page order and keys preserved");
    assert_eq!(seen_cursors.len(), projects.len());
    assert_eq!(seen_cursors[0], None);
    for (index, cursor) in seen_cursors.iter().enumerate().skip(1) {
        assert_eq!(
            decode_page_cursor(cursor.as_deref().unwrap()).unwrap(),
            index as u32
        );
    }

    // Invalid initial cursor is a typed error and never calls fetch.
    let calls = Cell::new(0u32);
    let error = paginate(
        |_| {
            calls.set(calls.get() + 1);
            Ok(Page::<Value> {
                items: vec![],
                next_cursor: None,
            })
        },
        |project: &Value| project["id"].to_string(),
        4,
        Some("not-a-valid-cursor"),
    )
    .expect_err("invalid initial cursor");
    assert_eq!(error.code, "cursor_invalid");
    assert_eq!(calls.get(), 0);

    // Malformed next cursor fails before returning partial data.
    let error = paginate(
        |_| {
            calls.set(calls.get() + 1);
            Ok(Page {
                items: vec![projects[0].clone()],
                next_cursor: Some("!!!bad-base64!!!".into()),
            })
        },
        |project: &Value| project["id"].to_string(),
        4,
        None,
    )
    .expect_err("malformed next cursor");
    assert_eq!(error.code, "cursor_invalid");

    // Non-advancing cursor is rejected.
    let repeated = encode_page_cursor(1);
    let error = paginate(
        |_| {
            calls.set(calls.get() + 1);
            Ok(Page {
                items: vec![projects[0].clone()],
                next_cursor: Some(repeated.clone()),
            })
        },
        |project: &Value| project["id"].to_string(),
        4,
        Some(&repeated),
    )
    .expect_err("repeated cursor");
    assert_eq!(error.code, "cursor_invalid");

    // Page limit bounds pagination.
    calls.set(0);
    let error = paginate(
        |cursor| {
            calls.set(calls.get() + 1);
            let next = match cursor {
                None => encode_page_cursor(1),
                Some(_) => encode_page_cursor(calls.get()),
            };
            Ok(Page {
                items: vec![projects[0].clone()],
                next_cursor: Some(next),
            })
        },
        |project: &Value| project["id"].to_string(),
        3,
        None,
    )
    .expect_err("page limit");
    assert_eq!(error.code, "sync_failed");
    assert_eq!(calls.get(), 3);

    // Overlapping page fetches deduplicate identical facts but keep order.
    let merged = merge_pages(
        vec![
            vec![projects[0].clone(), projects[1].clone()],
            vec![projects[1].clone()],
        ],
        |project: &Value| project["id"].to_string(),
    )
    .expect("merge identical duplicates");
    let merged_keys: Vec<String> = merged
        .iter()
        .map(|project| project["id"].to_string())
        .collect();
    assert_eq!(merged_keys, expected_keys[..2].to_vec());

    // Conflicting duplicate keys fail typed.
    let mut conflicting = projects[1].clone();
    conflicting["name"] = json!("different-name");
    let error = merge_pages(
        vec![vec![projects[1].clone()], vec![conflicting]],
        |project: &Value| project["id"].to_string(),
    )
    .expect_err("conflict");
    assert_eq!(error.code, "duplicate_key_conflict");

    // Concurrent page fetch assembling in page order yields deterministic output.
    let first = projects[0].clone();
    let second = projects[1].clone();
    let first_handle = thread::spawn(move || {
        let fetched = mock_projects(mock.addr);
        fetched[0].clone()
    });
    let second_data = second.clone();
    let delayed = thread::spawn(move || {
        thread::sleep(Duration::from_millis(15));
        second_data
    });
    let first_page = first_handle.join().expect("first page thread");
    let second_page = delayed.join().expect("second page thread");
    let concurrent = merge_pages(
        vec![vec![first_page], vec![second_page]],
        |project: &Value| project["id"].to_string(),
    )
    .expect("concurrent merge");
    assert_eq!(concurrent[0]["id"], first["id"]);
    assert_eq!(concurrent[1]["id"].to_string(), expected_keys[1]);
}

#[test]
fn retry_backoff_respects_limits_retry_after_and_mock_failures() {
    assert_eq!(backoff_delay_ms(0, 250, 30_000, 0), 250);
    assert_eq!(backoff_delay_ms(1, 250, 30_000, 0), 500);
    assert_eq!(backoff_delay_ms(2, 250, 30_000, 0), 1000);
    assert_eq!(backoff_delay_ms(10, 250, 30_000, 0), 30_000);
    assert_eq!(backoff_delay_ms(0, 250, 30_000, 5000), 5000);
    assert_eq!(backoff_delay_ms(0, 250, 30_000, 999_999), 30_000);
    let mut delays = Vec::new();
    let mut base = 1;
    for attempt in 0..8 {
        let delay = backoff_delay_ms(attempt, 1, 10, 0);
        delays.push(delay);
        base = delay;
    }
    assert_eq!(base, 10, "cap bounds escalating delays");
    assert_eq!(delays, vec![1, 2, 4, 8, 10, 10, 10, 10]);

    // Retryable errors bounded by max_attempts.
    let mut attempts = 0u32;
    let error = RetryPolicy {
        max_attempts: 3,
        base_ms: 1,
        cap_ms: 2,
    }
    .run(|_| -> Result<(), SdkError> {
        attempts += 1;
        Err(SdkError::upstream_unavailable("still down"))
    })
    .expect_err("retries exhausted");
    assert_eq!(error.code, "upstream_unavailable");
    assert_eq!(attempts, 3, "no infinite retry loop");

    // Non-retryable errors are not retried.
    let mut attempts = 0u32;
    let error = RetryPolicy::default()
        .run(|_| -> Result<(), SdkError> {
            attempts += 1;
            Err(SdkError::invalid_input("bad request"))
        })
        .expect_err("non-retryable");
    assert_eq!(error.code, "invalid_input");
    assert_eq!(attempts, 1);

    // retry_after_ms is respected but capped.
    let started = Instant::now();
    let mut attempts = 0u32;
    let error = RetryPolicy {
        max_attempts: 2,
        base_ms: 1,
        cap_ms: 10,
    }
    .run(|_| -> Result<(), SdkError> {
        attempts += 1;
        Err(SdkError::upstream_rate_limited(5000))
    })
    .expect_err("rate limited");
    let elapsed = started.elapsed();
    assert_eq!(error.code, "upstream_rate_limited");
    assert_eq!(attempts, 2);
    assert!(elapsed >= Duration::from_millis(8), "{elapsed:?}");
    assert!(
        elapsed < Duration::from_millis(500),
        "cap respected: {elapsed:?}"
    );

    // Mock 503 failures drive real retries through the policy.
    let mock = pemo_mocks::MockServer::start("127.0.0.1:0", None).expect("mock server");
    fail_mock(mock.addr, 2, 503);
    let attempts = Arc::new(AtomicUsize::new(0));
    let attempts_for_call = attempts.clone();
    let data = RetryPolicy {
        max_attempts: 3,
        base_ms: 1,
        cap_ms: 5,
    }
    .run(|_| -> Result<Vec<Value>, SdkError> {
        attempts_for_call.fetch_add(1, Ordering::SeqCst);
        let response = http::request_with_host(
            "GET",
            &format!("http://{}/api/v4/projects", mock.addr),
            Some("mock-gitlab"),
            &[
                ("Authorization".into(), "Bearer pemo-fixture-token".into()),
                ("PRIVATE-TOKEN".into(), "pemo-fixture-token".into()),
            ],
            None,
            Duration::from_secs(5),
        )
        .map_err(|_| SdkError::upstream_unavailable("mock connection"))?;
        if response.status == 200 {
            serde_json::from_slice(&response.body)
                .map_err(|e| SdkError::upstream_response_invalid(e.to_string()))
        } else {
            Err(SdkError::upstream_rate_limited(0))
        }
    })
    .expect("retry succeeds after injected failures");
    assert_eq!(attempts.load(Ordering::SeqCst), 3);
    assert_eq!(data.len(), 6);

    fail_mock(mock.addr, 5, 503);
    let attempts = Arc::new(AtomicUsize::new(0));
    let attempts_for_call = attempts.clone();
    let error = RetryPolicy {
        max_attempts: 3,
        base_ms: 1,
        cap_ms: 5,
    }
    .run(|_| -> Result<Vec<Value>, SdkError> {
        attempts_for_call.fetch_add(1, Ordering::SeqCst);
        let response = http::request_with_host(
            "GET",
            &format!("http://{}/api/v4/projects", mock.addr),
            Some("mock-gitlab"),
            &[("PRIVATE-TOKEN".into(), "pemo-fixture-token".into())],
            None,
            Duration::from_secs(5),
        )
        .map_err(|_| SdkError::upstream_unavailable("mock connection"))?;
        if response.status == 200 {
            serde_json::from_slice(&response.body)
                .map_err(|e| SdkError::upstream_response_invalid(e.to_string()))
        } else {
            Err(SdkError::upstream_unavailable("mock 503"))
        }
    })
    .expect_err("bounded failures");
    assert_eq!(error.code, "upstream_unavailable");
    assert_eq!(attempts.load(Ordering::SeqCst), 3);
}

#[test]
fn action_key_and_request_hash_helpers_are_stable_across_retries() {
    let key = ActionKey::compose("llm-docs", "repository:101", "sha256:abc", "mr")
        .expect("valid action key");
    assert_eq!(key.as_str(), "llm-docs:repository:101:sha256:abc:mr");
    assert!(ActionKey::compose("llm-docs", "repository:101", "hash", "bad purpose").is_err());
    assert!(ActionKey::new("x".repeat(201)).is_err());
    assert!(ActionKey::new("ключ").is_err());

    let target = json!({"type": "repository", "key": "101"});
    let input_a = json!({"a": 1, "b": {"c": 2, "d": 3}});
    let input_b: Value = serde_json::from_str(r#"{"b":{"d":3,"c":2},"a":1}"#).unwrap();
    let hash_a = request_hash_for("create_merge_request", &target, &input_a);
    let hash_b = request_hash_for("create_merge_request", &target, &input_b);
    assert_eq!(hash_a, hash_b, "hash stable for semantically equal input");
    let hash_other = request_hash_for("create_commit", &target, &input_a);
    assert_ne!(hash_a, hash_other);

    let mut seen_keys = Vec::new();
    let mut attempts = 0u32;
    let result = RetryPolicy {
        max_attempts: 3,
        base_ms: 1,
        cap_ms: 2,
    }
    .run(|_| -> Result<ActionKey, SdkError> {
        attempts += 1;
        let key = ActionKey::compose("llm-docs", "repository:101", "hash", "mr")?;
        seen_keys.push(key.as_str().to_string());
        if attempts < 3 {
            Err(SdkError::upstream_unavailable("retry"))
        } else {
            Ok(key)
        }
    })
    .expect("retry returns key");
    assert_eq!(result.as_str(), "llm-docs:repository:101:hash:mr");
    assert_eq!(seen_keys.len(), 3);
    assert!(seen_keys
        .iter()
        .all(|seen| seen == "llm-docs:repository:101:hash:mr"));
    assert_eq!(attempts, 3);
}
