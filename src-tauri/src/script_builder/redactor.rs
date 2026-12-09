//! Keeps the values a run typed out of everything the run reports (B13).
//!
//! The template resolver registers every secret and TOTP code it hands out;
//! anything leaving the run afterwards (step errors, the trace, a tool result
//! shown over MCP) goes through `redact` first, which replaces each registered
//! value with `[redacted]`. Errors from the driver can quote what a page or a
//! field holds, and a field may hold exactly what was just typed.

use super::executor::RunTrace;
use serde_json::Value;
use std::sync::Mutex;

pub const MASK: &str = "[redacted]";

#[derive(Default)]
pub struct RunRedactor {
  values: Mutex<Vec<String>>,
}

impl RunRedactor {
  pub fn new() -> Self {
    Self::default()
  }

  /// Remember a value the run is about to use. Empty values are ignored.
  pub fn register(&self, value: &str) {
    if value.is_empty() {
      return;
    }
    let mut values = self.values.lock().unwrap_or_else(|e| e.into_inner());
    if !values.iter().any(|known| known == value) {
      values.push(value.to_string());
      // Longest first, so a value that contains another is masked whole.
      values.sort_by_key(|known| std::cmp::Reverse(known.len()));
    }
  }

  pub fn redact(&self, text: &str) -> String {
    let values = self.values.lock().unwrap_or_else(|e| e.into_inner());
    values.iter().fold(text.to_string(), |text, value| {
      text.replace(value.as_str(), MASK)
    })
  }

  /// Every string in a JSON value, keys included.
  pub fn redact_value(&self, value: &mut Value) {
    match value {
      Value::String(text) => *text = self.redact(text),
      Value::Array(items) => items.iter_mut().for_each(|item| self.redact_value(item)),
      Value::Object(map) => {
        let entries: Vec<(String, Value)> = std::mem::take(map).into_iter().collect();
        for (key, mut item) in entries {
          self.redact_value(&mut item);
          map.insert(self.redact(&key), item);
        }
      }
      _ => {}
    }
  }

  pub fn redact_trace(&self, trace: &mut RunTrace) {
    for step in &mut trace.steps {
      if let Some(error) = &mut step.error {
        error.message = self.redact(&error.message);
      }
      if let Some(sub) = &mut step.sub_run {
        self.redact_trace(sub);
      }
    }
    if let Some(error) = &mut trace.error {
      error.message = self.redact(&error.message);
    }
  }
}

#[cfg(test)]
mod tests {
  use super::*;
  use serde_json::json;

  #[test]
  fn registered_values_are_masked_everywhere() {
    let redactor = RunRedactor::new();
    redactor.register("hunter2");
    redactor.register("hunter2-long");
    redactor.register("");
    assert_eq!(
      redactor.redact("typed hunter2-long then hunter2"),
      "typed [redacted] then [redacted]"
    );
    let mut value = json!({ "value": "hunter2", "list": ["a hunter2 b"], "hunter2": 1 });
    redactor.redact_value(&mut value);
    assert_eq!(
      value,
      json!({ "value": "[redacted]", "list": ["a [redacted] b"], "[redacted]": 1 })
    );
    assert_eq!(redactor.redact("nothing here"), "nothing here");
  }
}
