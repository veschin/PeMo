use base64::Engine as _;
use serde_json::{json, Value};
use std::thread;
use std::time::Duration;

use crate::error::SdkError;
use crate::store::canonical_json;

#[derive(Clone, Debug)]
pub struct Page<T> {
    pub items: Vec<T>,
    pub next_cursor: Option<String>,
}

pub fn encode_page_cursor(page: u32) -> String {
    format!(
        "v1:{}",
        base64::engine::general_purpose::URL_SAFE_NO_PAD
            .encode(format!("{{\"page\":{page}}}").as_bytes())
    )
}

pub fn decode_page_cursor(cursor: &str) -> Result<u32, SdkError> {
    let Some(rest) = cursor.strip_prefix("v1:") else {
        return Err(SdkError::cursor_invalid("page cursor lacks v1 prefix"));
    };
    let bytes = base64::engine::general_purpose::URL_SAFE_NO_PAD
        .decode(rest)
        .map_err(|_| SdkError::cursor_invalid("page cursor is not valid base64"))?;
    let value: Value = serde_json::from_slice(&bytes)
        .map_err(|_| SdkError::cursor_invalid("page cursor is not valid JSON"))?;
    let page = value
        .get("page")
        .and_then(Value::as_u64)
        .filter(|p| *p >= 1 && *p <= 100_000)
        .ok_or_else(|| SdkError::cursor_invalid("page cursor has invalid page number"))?;
    Ok(page as u32)
}

/// Iterate pages in order, validating cursors and deduplicating keys.
///
/// The first occurrence of a key is kept in page order. A duplicate key with
/// different content fails with `duplicate_key_conflict`.
pub fn paginate<T, F, K>(
    mut fetch: F,
    key_of: K,
    max_pages: u32,
    initial_cursor: Option<&str>,
) -> Result<Vec<T>, SdkError>
where
    T: serde::Serialize,
    F: FnMut(Option<&str>) -> Result<Page<T>, SdkError>,
    K: Fn(&T) -> String,
{
    if let Some(cursor) = initial_cursor {
        decode_page_cursor(cursor)?;
    }
    let mut out: Vec<T> = Vec::new();
    let mut seen: std::collections::BTreeMap<String, String> = std::collections::BTreeMap::new();
    let mut cursor = initial_cursor.map(str::to_string);
    let mut pages = 0u32;
    loop {
        pages += 1;
        if pages > max_pages {
            return Err(SdkError::sync_failed(format!(
                "pagination exceeded page limit {max_pages}"
            )));
        }
        let page = fetch(cursor.as_deref())?;
        for item in page.items {
            let key = key_of(&item);
            let serialized = canonical_json(
                &serde_json::to_value(&item)
                    .map_err(|e| SdkError::internal(format!("cannot serialize page item: {e}")))?,
            );
            if let Some(previous) = seen.get(&key) {
                if previous != &serialized {
                    return Err(SdkError::duplicate_key_conflict(format!(
                        "page item key {key} appeared with conflicting content"
                    )));
                }
                continue;
            }
            seen.insert(key, serialized);
            out.push(item);
        }
        match page.next_cursor {
            Some(next) => {
                decode_page_cursor(&next)?;
                if cursor.as_deref() == Some(next.as_str()) {
                    return Err(SdkError::cursor_invalid("page cursor did not advance"));
                }
                cursor = Some(next);
            }
            None => break,
        }
    }
    Ok(out)
}

/// Merge pages fetched concurrently while preserving page order and deduplicating keys.
pub fn merge_pages<T, K>(pages: Vec<Vec<T>>, key_of: K) -> Result<Vec<T>, SdkError>
where
    T: serde::Serialize,
    K: Fn(&T) -> String,
{
    let mut out = Vec::new();
    let mut seen: std::collections::BTreeMap<String, String> = std::collections::BTreeMap::new();
    for page in pages {
        for item in page {
            let key = key_of(&item);
            let serialized = canonical_json(
                &serde_json::to_value(&item)
                    .map_err(|e| SdkError::internal(format!("cannot serialize page item: {e}")))?,
            );
            if let Some(previous) = seen.get(&key) {
                if previous != &serialized {
                    return Err(SdkError::duplicate_key_conflict(format!(
                        "page item key {key} appeared with conflicting content"
                    )));
                }
                continue;
            }
            seen.insert(key, serialized);
            out.push(item);
        }
    }
    Ok(out)
}

#[derive(Clone, Debug)]
pub struct RetryPolicy {
    pub max_attempts: u32,
    pub base_ms: u64,
    pub cap_ms: u64,
}

impl Default for RetryPolicy {
    fn default() -> Self {
        Self {
            max_attempts: 3,
            base_ms: 250,
            cap_ms: 30_000,
        }
    }
}

/// Exponential backoff capped by `cap_ms`, honoring a server `retry_after_ms` delay.
pub fn backoff_delay_ms(attempt: u32, base_ms: u64, cap_ms: u64, retry_after_ms: u64) -> u64 {
    let cap = cap_ms.max(1);
    let shift = attempt.min(20);
    let exponential = base_ms.max(1).saturating_mul(1u64 << shift).min(cap);
    exponential.max(retry_after_ms.min(cap)).min(cap)
}

impl RetryPolicy {
    pub fn run<T, F>(&self, mut action: F) -> Result<T, SdkError>
    where
        F: FnMut(u32) -> Result<T, SdkError>,
    {
        let attempts = self.max_attempts.max(1);
        let mut attempt = 1;
        loop {
            match action(attempt) {
                Ok(value) => return Ok(value),
                Err(err) if err.retryable && attempt < attempts => {
                    let delay = backoff_delay_ms(
                        attempt - 1,
                        self.base_ms,
                        self.cap_ms,
                        err.retry_after_ms,
                    );
                    thread::sleep(Duration::from_millis(delay));
                    attempt += 1;
                }
                Err(err) => return Err(err),
            }
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ActionKey(String);

impl ActionKey {
    pub fn new(value: impl Into<String>) -> Result<Self, SdkError> {
        let value = value.into();
        if value.is_empty() || value.len() > 200 || !value.is_ascii() {
            return Err(SdkError::invalid_input(
                "action key must be 1..=200 ASCII characters",
            ));
        }
        Ok(Self(value))
    }

    pub fn compose(
        recipe: &str,
        target_key: &str,
        input_hash: &str,
        purpose: &str,
    ) -> Result<Self, SdkError> {
        let purpose_ok = !purpose.is_empty()
            && purpose.len() <= 40
            && purpose
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-');
        if recipe.is_empty() || target_key.is_empty() || input_hash.is_empty() || !purpose_ok {
            return Err(SdkError::invalid_input(
                "action key requires recipe, target_key, input_hash and a short token purpose",
            ));
        }
        Self::new(format!("{recipe}:{target_key}:{input_hash}:{purpose}"))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

pub fn request_hash_for(operation: &str, target: &Value, input: &Value) -> String {
    crate::store::canonical_hash(&json!({
        "operation": operation,
        "target": target,
        "input": input
    }))
}
