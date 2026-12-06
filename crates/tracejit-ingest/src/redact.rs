use regex::{Captures, Regex};
use serde_json::Value;

pub fn redact_text(text: &str) -> String {
    let assignment = Regex::new(r#"(?i)(password|passwd|secret|token|api[_-]?key|authorization|private[_-]?key)(\s*[:=]\s*)(["']?)[^,\s;"']+"#).expect("valid redaction regex");
    let text = assignment.replace_all(text, |captures: &Captures| {
        format!("{}{}{}<redacted>", &captures[1], &captures[2], &captures[3])
    });
    let bearer = Regex::new(r"(?i)bearer\s+[A-Za-z0-9._~+/=-]+").expect("valid bearer regex");
    bearer.replace_all(&text, "Bearer <redacted>").into_owned()
}

pub fn redact_value(value: &Value) -> Value {
    match value {
        Value::Object(map) => Value::Object(
            map.iter()
                .map(|(key, value)| {
                    if is_sensitive_key(key) {
                        (key.clone(), Value::String("<redacted>".into()))
                    } else {
                        (key.clone(), redact_value(value))
                    }
                })
                .collect(),
        ),
        Value::Array(values) => Value::Array(values.iter().map(redact_value).collect()),
        Value::String(text) => Value::String(redact_text(text)),
        other => other.clone(),
    }
}

fn is_sensitive_key(key: &str) -> bool {
    let key = key.to_ascii_lowercase();
    [
        "password",
        "passwd",
        "secret",
        "token",
        "api_key",
        "apikey",
        "api-key",
        "authorization",
        "private_key",
        "private-key",
    ]
    .iter()
    .any(|sensitive| key == *sensitive || key.ends_with(&format!("_{sensitive}")))
}
