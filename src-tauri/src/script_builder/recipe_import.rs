//! Recipe steps (the linear list a recording or a cloud recipe holds) as a
//! `ScriptGraph`: one node per step, chained by `next` edges. A step that
//! types `{{secrets.<name>}}` declares that secret as an input.

use super::model::{
  ExtractSource, InputKind, Locator, NodeKind, NodePosition, ScriptEdge, ScriptGraph,
  ScriptInputParam, ScriptNode, ScrollDirection, TargetSpec, WaitCondition, WaitUntil, HOLD_MS,
  SCROLL_PAGES,
};
use serde_json::Value;

/// Why step `index` (from 0) cannot be a node.
fn bad(index: usize, why: &str) -> String {
  format!("step {}: {why}", index + 1)
}

fn target_of(step: &Value) -> Option<TargetSpec> {
  if let Some(selector) = step
    .get("selector")
    .and_then(Value::as_str)
    .filter(|s| !s.trim().is_empty())
  {
    return Some(TargetSpec::selector(selector));
  }
  let locator: Locator = serde_json::from_value(step.get("locator")?.clone()).ok()?;
  (!locator.is_empty()).then(|| TargetSpec::locator(locator))
}

fn text_field<'a>(step: &'a Value, key: &str) -> Option<&'a str> {
  step.get(key).and_then(Value::as_str)
}

/// A `waitFor` step names an element; a script waits for a selector or for
/// text, so a locator waits for its name or text to show.
fn wait_condition(target: &TargetSpec) -> Option<WaitCondition> {
  if let Some(selector) = &target.selector {
    return Some(WaitCondition {
      text: None,
      selector: Some(selector.clone()),
      gone: false,
    });
  }
  let locator = target.locator.as_ref()?;
  let text = locator
    .name
    .clone()
    .or_else(|| locator.text.clone())
    .or_else(|| locator.name_contains.clone())
    .or_else(|| locator.text_contains.clone())?;
  Some(WaitCondition {
    text: Some(text),
    selector: None,
    gone: false,
  })
}

/// The variable name an `extract` step's `name` becomes.
fn var_name(raw: &str, index: usize) -> String {
  let mut name: String = raw
    .chars()
    .map(|c| if c.is_ascii_alphanumeric() { c } else { '_' })
    .collect();
  if name.is_empty() || name.starts_with(|c: char| c.is_ascii_digit()) {
    name = format!("value_{}{name}", index + 1);
  }
  name
}

fn node_kind(index: usize, step: &Value) -> Result<(NodeKind, Option<u64>), String> {
  let kind = text_field(step, "type").ok_or_else(|| bad(index, "no type"))?;
  let needs_target = || target_of(step).ok_or_else(|| bad(index, "needs a selector or a locator"));
  let timeout = step
    .get("timeoutMs")
    .and_then(Value::as_u64)
    .filter(|ms| *ms > 0);
  let node = match kind {
    "navigate" => NodeKind::Navigate {
      url: text_field(step, "url")
        .ok_or_else(|| bad(index, "navigate needs a url"))?
        .to_string(),
      wait_until: WaitUntil::Load,
    },
    "click" => NodeKind::Click {
      target: needs_target()?,
    },
    "hold" => NodeKind::Hold {
      target: needs_target()?,
      duration_ms: step
        .get("durationMs")
        .and_then(Value::as_u64)
        .unwrap_or(3_000)
        .clamp(*HOLD_MS.start(), *HOLD_MS.end()),
    },
    "type" => NodeKind::Type {
      target: needs_target()?,
      text: text_field(step, "text").unwrap_or_default().to_string(),
      clear_first: true,
    },
    "waitFor" => NodeKind::WaitFor {
      condition: wait_condition(&needs_target()?).ok_or_else(|| {
        bad(
          index,
          "waitFor needs a selector, or a locator with a name or text",
        )
      })?,
    },
    "extract" => {
      let attribute = text_field(step, "attr")
        .map(str::trim)
        .filter(|a| !a.is_empty())
        .map(str::to_string);
      NodeKind::Extract {
        target: Some(needs_target()?),
        source: if attribute.is_some() {
          ExtractSource::Attribute
        } else {
          ExtractSource::Text
        },
        attribute,
        into: var_name(text_field(step, "name").unwrap_or_default(), index),
        sensitive: false,
      }
    }
    "pressKey" => NodeKind::PressKey {
      key: text_field(step, "key")
        .filter(|k| !k.trim().is_empty())
        .ok_or_else(|| bad(index, "pressKey needs a key"))?
        .to_string(),
      modifiers: Vec::new(),
    },
    "scroll" => {
      let amount = step.get("amount").and_then(Value::as_f64).unwrap_or(1.0);
      // Small amounts are viewports already; larger ones are pixels.
      let pages = if amount > *SCROLL_PAGES.end() {
        amount / 800.0
      } else {
        amount
      };
      NodeKind::Scroll {
        direction: match text_field(step, "direction") {
          Some("up") => ScrollDirection::Up,
          _ => ScrollDirection::Down,
        },
        pages: pages.clamp(*SCROLL_PAGES.start(), *SCROLL_PAGES.end()),
      }
    }
    "screenshot" => NodeKind::Screenshot {
      full_page: step
        .get("fullPage")
        .and_then(Value::as_bool)
        .unwrap_or(false),
    },
    "sleep" => {
      let ms = step.get("ms").and_then(Value::as_u64).unwrap_or(1_000);
      NodeKind::Sleep {
        min_ms: ms,
        max_ms: ms,
      }
    }
    other => return Err(bad(index, &format!("unknown step type {other:?}"))),
  };
  Ok((node, timeout))
}

/// The secrets `text` types, by name.
fn secrets_in(text: &str) -> Vec<String> {
  super::template::tokens(text)
    .unwrap_or_default()
    .into_iter()
    .filter(|token| token.namespace == "secrets")
    .map(|token| token.key)
    .collect()
}

pub fn steps_to_script(name: &str, steps: &[Value]) -> Result<ScriptGraph, String> {
  let mut graph = ScriptGraph::new(name.trim());
  graph.id = String::new();
  let mut previous = "start".to_string();
  for (index, step) in steps.iter().enumerate() {
    let (kind, timeout) = node_kind(index, step)?;
    if let NodeKind::Type { text, .. } = &kind {
      for secret in secrets_in(text) {
        if !graph.inputs.iter().any(|input| input.key == secret) {
          graph.inputs.push(ScriptInputParam {
            key: secret,
            kind: InputKind::Secret,
            required: true,
            description: None,
          });
        }
      }
    }
    let id = format!("step{}", index + 1);
    let mut node = ScriptNode::new(&id, kind);
    node.timeout_ms = timeout;
    node.position = NodePosition {
      x: 0.0,
      y: 120.0 * (index as f64 + 1.0),
    };
    graph.nodes.push(node);
    graph.edges.push(ScriptEdge::new(
      format!("e{}", index + 1),
      &previous,
      None,
      &id,
    ));
    previous = id;
  }
  Ok(graph)
}

#[cfg(test)]
mod tests {
  use super::*;
  use crate::script_builder::validator;
  use serde_json::json;

  #[test]
  fn a_recording_becomes_a_valid_chain_that_names_its_secret() {
    let steps = vec![
      json!({ "type": "navigate", "url": "https://example.com/login" }),
      json!({ "type": "click", "locator": { "role": "textbox", "name": "Email" } }),
      json!({ "type": "type", "text": "a@example.com", "locator": { "role": "textbox", "name": "Email" } }),
      json!({ "type": "type", "text": "{{secrets.password}}", "selector": "#pass" }),
      json!({ "type": "pressKey", "key": "Enter" }),
      json!({ "type": "waitFor", "locator": { "role": "heading", "name": "Inbox" }, "timeoutMs": 9000 }),
      json!({ "type": "extract", "selector": "a.next", "name": "next link", "attr": "href" }),
      json!({ "type": "scroll", "direction": "up", "amount": 1600 }),
      json!({ "type": "hold", "selector": "#human", "durationMs": 50 }),
      json!({ "type": "screenshot", "fullPage": true }),
      json!({ "type": "sleep", "ms": 250 }),
    ];
    let graph = steps_to_script(" Login ", &steps).unwrap();
    let report = validator::validate(&graph);
    assert!(report.valid, "{report:?}");
    assert_eq!(graph.name, "Login");
    assert_eq!(graph.nodes.len(), 12);
    assert_eq!(graph.inputs.len(), 1);
    assert_eq!(graph.inputs[0].key, "password");
    assert_eq!(graph.inputs[0].kind, InputKind::Secret);
    assert!(matches!(
      &graph.nodes[6].kind,
      NodeKind::WaitFor { condition } if condition.text.as_deref() == Some("Inbox")
    ));
    assert_eq!(graph.nodes[6].timeout_ms, Some(9000));
    assert!(matches!(
      &graph.nodes[7].kind,
      NodeKind::Extract { into, source: ExtractSource::Attribute, .. } if into == "next_link"
    ));
    assert!(matches!(
      graph.nodes[8].kind,
      NodeKind::Scroll { direction: ScrollDirection::Up, pages } if (pages - 2.0).abs() < 1e-9
    ));
    assert!(matches!(
      graph.nodes[9].kind,
      NodeKind::Hold {
        duration_ms: 100,
        ..
      }
    ));
    assert_eq!(graph.target_of("step3", "next"), Some("step4"));
  }

  #[test]
  fn a_step_without_what_it_needs_is_named() {
    let error = steps_to_script(
      "x",
      &[
        json!({ "type": "navigate", "url": "https://a.example" }),
        json!({ "type": "click" }),
      ],
    )
    .unwrap_err();
    assert_eq!(error, "step 2: needs a selector or a locator");
    assert!(steps_to_script("x", &[json!({ "type": "teleport" })])
      .unwrap_err()
      .contains("unknown step type"));
    assert!(steps_to_script(
      "x",
      &[json!({ "type": "waitFor", "locator": { "role": "button" } })]
    )
    .is_err());
  }
}
