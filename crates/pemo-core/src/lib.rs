use base64::Engine as _;
use hmac::{Hmac, KeyInit, Mac};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};

type HmacSha256 = Hmac<Sha256>;

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct Claims {
    pub iss: String,
    pub sub: String,
    pub job_id: String,
    pub recipe: String,
    pub target: Value,
    pub exp: u64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum JwtError {
    Malformed,
    BadAlgorithm,
    BadSignature,
    Expired,
    WrongIssuer,
}

impl JwtError {
    pub fn code(&self) -> &'static str {
        match self {
            JwtError::Expired => "token_expired",
            _ => "unauthorized",
        }
    }
}

pub fn mint_jwt(secret: &str, claims: &Claims) -> Result<String, JwtError> {
    let header = json!({"alg": "HS256", "typ": "JWT"});
    let header_b64 = base64::engine::general_purpose::URL_SAFE_NO_PAD
        .encode(serde_json::to_vec(&header).map_err(|_| JwtError::Malformed)?);
    let payload_b64 = base64::engine::general_purpose::URL_SAFE_NO_PAD
        .encode(serde_json::to_vec(claims).map_err(|_| JwtError::Malformed)?);
    let signing_input = format!("{header_b64}.{payload_b64}");
    let mut mac =
        HmacSha256::new_from_slice(secret.as_bytes()).map_err(|_| JwtError::BadSignature)?;
    mac.update(signing_input.as_bytes());
    let signature =
        base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(mac.finalize().into_bytes());
    Ok(format!("{signing_input}.{signature}"))
}

pub fn verify_jwt(secret: &str, token: &str, now_unix: u64) -> Result<Claims, JwtError> {
    let mut parts = token.split('.');
    let (Some(header_b64), Some(payload_b64), Some(signature_b64), None) =
        (parts.next(), parts.next(), parts.next(), parts.next())
    else {
        return Err(JwtError::Malformed);
    };
    let header_bytes = base64::engine::general_purpose::URL_SAFE_NO_PAD
        .decode(header_b64)
        .map_err(|_| JwtError::Malformed)?;
    let header: Value = serde_json::from_slice(&header_bytes).map_err(|_| JwtError::Malformed)?;
    if header.get("alg").and_then(Value::as_str) != Some("HS256") {
        return Err(JwtError::BadAlgorithm);
    }
    let signing_input = format!("{header_b64}.{payload_b64}");
    let signature = base64::engine::general_purpose::URL_SAFE_NO_PAD
        .decode(signature_b64)
        .map_err(|_| JwtError::BadSignature)?;
    let mut mac =
        HmacSha256::new_from_slice(secret.as_bytes()).map_err(|_| JwtError::BadSignature)?;
    mac.update(signing_input.as_bytes());
    mac.verify_slice(&signature)
        .map_err(|_| JwtError::BadSignature)?;
    let payload_bytes = base64::engine::general_purpose::URL_SAFE_NO_PAD
        .decode(payload_b64)
        .map_err(|_| JwtError::Malformed)?;
    let claims: Claims = serde_json::from_slice(&payload_bytes).map_err(|_| JwtError::Malformed)?;
    if claims.exp <= now_unix {
        return Err(JwtError::Expired);
    }
    if claims.iss != "pemo-orchestrator" {
        return Err(JwtError::WrongIssuer);
    }
    Ok(claims)
}

pub fn sha256_hex(input: &[u8]) -> String {
    let digest = Sha256::digest(input);
    let mut out = String::with_capacity(64);
    for byte in digest {
        out.push_str(&format!("{byte:02x}"));
    }
    out
}

pub fn canonical_hash(value: &Value) -> String {
    let canonical = serde_json::to_string(value).unwrap_or_default();
    sha256_hex(canonical.as_bytes())
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ErrorBody {
    pub code: String,
    pub message: String,
    pub retryable: bool,
    pub retry_after_ms: u64,
}

#[derive(Clone, Debug)]
pub struct ApiError {
    pub status: u16,
    pub body: ErrorBody,
    pub extra: Option<Value>,
}

impl ApiError {
    pub fn new(
        status: u16,
        code: &str,
        message: &str,
        retryable: bool,
        retry_after_ms: u64,
    ) -> Self {
        Self {
            status,
            body: ErrorBody {
                code: code.to_string(),
                message: message.to_string(),
                retryable,
                retry_after_ms,
            },
            extra: None,
        }
    }

    pub fn with_extra(mut self, extra: Value) -> Self {
        self.extra = Some(extra);
        self
    }

    pub fn invalid(message: &str) -> Self {
        Self::new(400, "invalid_input", message, false, 0)
    }

    pub fn unauthorized(message: &str) -> Self {
        Self::new(401, "unauthorized", message, false, 0)
    }

    pub fn forbidden(message: &str) -> Self {
        Self::new(403, "forbidden", message, false, 0)
    }

    pub fn not_found(message: &str) -> Self {
        Self::new(404, "not_found", message, false, 0)
    }

    pub fn conflict(code: &str, message: &str) -> Self {
        Self::new(409, code, message, false, 0)
    }

    pub fn retryable(status: u16, code: &str, message: &str, retry_after_ms: u64) -> Self {
        Self::new(status, code, message, true, retry_after_ms)
    }

    pub fn to_json(&self) -> Value {
        let mut value = json!({"error": self.body});
        if let (Some(extra), Some(map)) = (&self.extra, value.as_object_mut()) {
            if let Some(extra_map) = extra.as_object() {
                for (key, item) in extra_map {
                    map.insert(key.clone(), item.clone());
                }
            }
        }
        value
    }
}
