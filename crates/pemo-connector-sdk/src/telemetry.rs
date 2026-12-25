use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::fs::OpenOptions;
use std::io::Write;
use std::sync::Mutex;
use std::time::{Instant, SystemTime, UNIX_EPOCH};

#[derive(Clone, Debug)]
pub struct TraceContext {
    pub trace_id: String,
    pub span_id: String,
    pub parent_span_id: Option<String>,
}

impl TraceContext {
    pub fn from_parent(header: Option<&str>) -> Self {
        if let Some(parts) = header.and_then(parse_traceparent) {
            Self {
                trace_id: parts.0,
                span_id: new_id16(),
                parent_span_id: Some(parts.1),
            }
        } else {
            Self {
                trace_id: new_id32(),
                span_id: new_id16(),
                parent_span_id: None,
            }
        }
    }

    pub fn traceparent(&self) -> String {
        format!("00-{}-{}-01", self.trace_id, self.span_id)
    }
}

pub fn parse_traceparent(header: &str) -> Option<(String, String)> {
    let parts: Vec<&str> = header.trim().split('-').collect();
    if parts.len() != 4 || parts[0] != "00" {
        return None;
    }
    if parts[1].len() != 32
        || parts[2].len() != 16
        || !parts[1].chars().all(|c| c.is_ascii_hexdigit())
        || !parts[2].chars().all(|c| c.is_ascii_hexdigit())
    {
        return None;
    }
    Some((parts[1].to_ascii_lowercase(), parts[2].to_ascii_lowercase()))
}

pub fn new_id32() -> String {
    uuid::Uuid::new_v4().simple().to_string()
}

pub fn new_id16() -> String {
    uuid::Uuid::new_v4().simple().to_string()[..16].to_string()
}

#[derive(Clone, Debug)]
pub struct Span {
    pub name: String,
    pub trace_id: String,
    pub parent_span_id: Option<String>,
    pub span_id: String,
    pub attributes: BTreeMap<String, Value>,
    pub duration_ms: f64,
    pub started_at: String,
}

impl Span {
    pub fn to_json(&self) -> Value {
        json!({
            "name": self.name,
            "trace_id": self.trace_id,
            "span_id": self.span_id,
            "parent_span_id": self.parent_span_id,
            "attributes": self.attributes,
            "duration_ms": self.duration_ms,
            "started_at": self.started_at,
        })
    }
}

pub struct Telemetry {
    spans: Mutex<Vec<Span>>,
    metrics: Mutex<BTreeMap<String, Value>>,
    sink: Option<String>,
    enabled: bool,
}

impl Telemetry {
    pub fn new(sink: Option<String>) -> Self {
        Self {
            spans: Mutex::new(Vec::new()),
            metrics: Mutex::new(BTreeMap::new()),
            sink,
            enabled: true,
        }
    }

    pub fn disabled() -> Self {
        Self {
            spans: Mutex::new(Vec::new()),
            metrics: Mutex::new(BTreeMap::new()),
            sink: None,
            enabled: false,
        }
    }

    pub fn is_enabled(&self) -> bool {
        self.enabled
    }

    pub fn span(
        &self,
        ctx: &TraceContext,
        name: &str,
        attributes: BTreeMap<String, Value>,
        started: Instant,
    ) {
        if !self.enabled {
            return;
        }
        let span = Span {
            name: name.to_string(),
            trace_id: ctx.trace_id.clone(),
            parent_span_id: ctx.parent_span_id.clone(),
            span_id: ctx.span_id.clone(),
            attributes,
            duration_ms: started.elapsed().as_secs_f64() * 1000.0,
            started_at: now_rfc3339(),
        };
        if let Some(path) = &self.sink {
            if let Ok(mut file) = OpenOptions::new().create(true).append(true).open(path) {
                let _ = writeln!(file, "{}", json!({"kind":"span","span":span.to_json()}));
            }
        }
        let mut spans = self.spans.lock().unwrap_or_else(|e| e.into_inner());
        if spans.len() >= 1000 {
            spans.remove(0);
        }
        spans.push(span);
    }

    pub fn metric(&self, name: &str, value: f64) {
        if !self.enabled {
            return;
        }
        let mut metrics = self.metrics.lock().unwrap_or_else(|e| e.into_inner());
        metrics.insert(name.to_string(), json!(value));
        if let Some(path) = &self.sink {
            if let Ok(mut file) = OpenOptions::new().create(true).append(true).open(path) {
                let _ = writeln!(
                    file,
                    "{}",
                    json!({"kind":"metric","name":name,"value":value})
                );
            }
        }
    }

    pub fn incr(&self, name: &str) {
        self.add_metric(name, 1.0);
    }

    pub fn add_metric(&self, name: &str, delta: f64) {
        if !self.enabled {
            return;
        }
        let mut metrics = self.metrics.lock().unwrap_or_else(|e| e.into_inner());
        let current = metrics.get(name).and_then(Value::as_f64).unwrap_or(0.0);
        let next = current + delta;
        metrics.insert(name.to_string(), json!(next));
        if let Some(path) = &self.sink {
            if let Ok(mut file) = OpenOptions::new().create(true).append(true).open(path) {
                let _ = writeln!(
                    file,
                    "{}",
                    json!({"kind":"metric","name":name,"value":next})
                );
            }
        }
    }

    pub fn spans(&self) -> Vec<Value> {
        self.spans
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .iter()
            .map(Span::to_json)
            .collect()
    }

    pub fn metrics(&self) -> Value {
        Value::Object(
            self.metrics
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .clone()
                .into_iter()
                .collect(),
        )
    }

    pub fn snapshot(&self) -> Value {
        json!({"spans": self.spans(), "metrics": self.metrics()})
    }
}

fn now_rfc3339() -> String {
    let secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    chrono::DateTime::from_timestamp(secs as i64, 0)
        .map(|d| d.to_rfc3339())
        .unwrap_or_default()
}
