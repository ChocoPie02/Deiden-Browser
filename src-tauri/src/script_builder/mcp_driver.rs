//! `AutomationDriver` on top of the MCP tool engine (Fase 3.1). Each node
//! becomes the tool an AI would call for the same step, so a script gets the
//! same humanized pointer and typing, dialog handling, rate limit and
//! pause/take-over as an agent does, on whatever engine the tools run on.
//!
//! Errors keep the tool's code and drop its text for `type`: a typing error can
//! describe what the field holds, and that may be a secret.

use super::driver::{AutomationDriver, DriverError};
use super::model::{
  ExtractSource, KeyModifier, ScrollDirection, TargetSpec, WaitCondition, WaitUntil,
};
use async_trait::async_trait;
use serde_json::{json, Value};

/// A tool call that failed: its stable code, when it has one, and its text.
#[derive(Debug, Clone, PartialEq)]
pub struct ToolFailure {
  pub code: Option<String>,
  pub message: String,
}

/// What the driver needs from the tool engine. `McpServer` is the real one.
#[async_trait]
pub trait ToolCaller: Send + Sync {
  async fn call_tool(&self, tool: &str, arguments: Value) -> Result<Value, ToolFailure>;
}

#[async_trait]
impl<T: ToolCaller + ?Sized> ToolCaller for &T {
  async fn call_tool(&self, tool: &str, arguments: Value) -> Result<Value, ToolFailure> {
    (**self).call_tool(tool, arguments).await
  }
}

#[async_trait]
impl ToolCaller for crate::mcp_server::McpServer {
  async fn call_tool(&self, tool: &str, arguments: Value) -> Result<Value, ToolFailure> {
    self
      .call_tool_internal(tool, arguments)
      .await
      .map_err(|(code, message)| ToolFailure { code, message })
  }
}

/// The longest wait the `wait_for` tool takes in one call.
const TOOL_WAIT_LIMIT_MS: u64 = 30_000;
const TOOL_WAIT_FLOOR_MS: u64 = 100;

pub struct McpToolDriver<C: ToolCaller> {
  caller: C,
  profile_id: String,
}

impl<C: ToolCaller> McpToolDriver<C> {
  pub fn new(caller: C, profile_id: impl Into<String>) -> Self {
    Self {
      caller,
      profile_id: profile_id.into(),
    }
  }

  fn args(&self, mut extra: Value) -> Value {
    extra["profile_id"] = json!(self.profile_id);
    extra
  }

  async fn call(&self, tool: &str, arguments: Value) -> Result<Value, ToolFailure> {
    self.caller.call_tool(tool, self.args(arguments)).await
  }
}

/// The JSON a tool answered with: `structuredContent`, or the text of its
/// first content block.
pub(crate) fn payload(result: &Value) -> Value {
  if let Some(structured) = result.get("structuredContent") {
    return structured.clone();
  }
  result
    .pointer("/content/0/text")
    .and_then(Value::as_str)
    .and_then(|text| serde_json::from_str(text).ok())
    .unwrap_or(Value::Null)
}

fn classify(
  failure: ToolFailure,
  keep_text: bool,
  otherwise: fn(String) -> DriverError,
) -> DriverError {
  let code = failure
    .code
    .clone()
    .unwrap_or_else(|| "TOOL_FAILED".to_string());
  let detail = if keep_text {
    format!("{code}: {}", failure.message)
  } else {
    code.clone()
  };
  match code.as_str() {
    "AGENT_PAUSED" | "PROFILE_HELD_BY_HUMAN" => DriverError::Interrupted(detail),
    "LOCATOR_NO_MATCH" | "LOCATOR_AMBIGUOUS" => DriverError::NotFound(detail),
    "TIMEOUT" | "PICKER_TIMEOUT" => DriverError::Timeout(detail),
    _ => otherwise(detail),
  }
}

#[async_trait]
impl<C: ToolCaller> AutomationDriver for McpToolDriver<C> {
  async fn navigate(&mut self, url: &str, _wait_until: WaitUntil) -> Result<(), DriverError> {
    // The tool always waits for the full load, which covers both settings.
    self
      .call("navigate", json!({ "url": url }))
      .await
      .map(drop)
      .map_err(|e| classify(e, true, DriverError::Navigation))
  }

  async fn click(&mut self, target: &TargetSpec) -> Result<(), DriverError> {
    let result = match (&target.locator, &target.selector) {
      (Some(locator), _) => {
        self
          .call("click_locator", json!({ "locator": locator }))
          .await
      }
      (None, Some(selector)) => {
        self.await_selector(selector).await?;
        self
          .call("click_element", json!({ "selector": selector }))
          .await
      }
      (None, None) => return Err(DriverError::NotFound("empty target".into())),
    };
    result
      .map(drop)
      .map_err(|e| classify(e, true, DriverError::Engine))
  }

  async fn type_text(
    &mut self,
    target: &TargetSpec,
    text: &str,
    clear_first: bool,
    humanize: bool,
  ) -> Result<(), DriverError> {
    let result = match (&target.locator, &target.selector) {
      (Some(locator), _) => {
        self
          .call(
            "type_locator",
            json!({ "locator": locator, "text": text, "clear_first": clear_first, "typos": humanize }),
          )
          .await
      }
      (None, Some(selector)) => {
        self.await_selector(selector).await?;
        self
          .call(
            "type_text",
            json!({ "selector": selector, "text": text, "clear_first": clear_first, "instant": !humanize }),
          )
          .await
      }
      (None, None) => return Err(DriverError::NotFound("empty target".into())),
    };
    result
      .map(drop)
      .map_err(|e| classify(e, false, DriverError::Engine))
  }

  async fn wait_for(
    &mut self,
    condition: &WaitCondition,
    timeout_ms: u64,
  ) -> Result<(), DriverError> {
    let mut arguments = json!({ "gone": condition.gone });
    if let Some(text) = &condition.text {
      arguments["text"] = json!(text);
    }
    if let Some(selector) = &condition.selector {
      arguments["selector"] = json!(selector);
    }
    // Longer waits are several tool calls, each within the tool's own bound.
    let started = std::time::Instant::now();
    loop {
      let left = timeout_ms.saturating_sub(started.elapsed().as_millis() as u64);
      arguments["timeout_ms"] = json!(left.clamp(TOOL_WAIT_FLOOR_MS, TOOL_WAIT_LIMIT_MS));
      let answer = self
        .call("wait_for", arguments.clone())
        .await
        .map_err(|e| classify(e, true, DriverError::Engine))?;
      if payload(&answer).get("met").and_then(Value::as_bool) == Some(true) {
        return Ok(());
      }
      if started.elapsed().as_millis() as u64 >= timeout_ms {
        let what = condition
          .text
          .as_deref()
          .or(condition.selector.as_deref())
          .unwrap_or_default();
        return Err(DriverError::Timeout(format!(
          "waited {timeout_ms} ms for {what}"
        )));
      }
    }
  }

  async fn current_url(&mut self) -> Result<String, DriverError> {
    let answer = self
      .call(
        "evaluate_javascript",
        json!({ "expression": "location.href" }),
      )
      .await
      .map_err(|e| classify(e, true, DriverError::Engine))?;
    payload(&answer)
      .get("value")
      .and_then(Value::as_str)
      .map(str::to_string)
      .ok_or_else(|| DriverError::Engine("no URL in the answer".into()))
  }

  async fn element_exists(&mut self, target: &TargetSpec) -> Result<bool, DriverError> {
    match (&target.locator, &target.selector) {
      (Some(locator), _) => match self
        .call("resolve_locator", json!({ "locator": locator }))
        .await
      {
        Ok(_) => Ok(true),
        Err(failure) => match failure.code.as_deref() {
          Some("LOCATOR_NO_MATCH") => Ok(false),
          Some("LOCATOR_AMBIGUOUS") => Ok(true),
          _ => Err(classify(failure, true, DriverError::Engine)),
        },
      },
      (None, Some(selector)) => self.seen_now(json!({ "selector": selector })).await,
      (None, None) => Err(DriverError::NotFound("empty target".into())),
    }
  }

  async fn text_present(&mut self, text: &str) -> Result<bool, DriverError> {
    self.seen_now(json!({ "text": text })).await
  }

  async fn press_key(&mut self, key: &str, modifiers: &[KeyModifier]) -> Result<(), DriverError> {
    let modifiers: Vec<&str> = modifiers.iter().map(|m| m.name()).collect();
    self
      .call("press_key", json!({ "key": key, "modifiers": modifiers }))
      .await
      .map(drop)
      .map_err(|e| classify(e, true, DriverError::Engine))
  }

  async fn scroll(&mut self, direction: ScrollDirection, pages: f64) -> Result<(), DriverError> {
    self
      .call(
        "scroll",
        json!({ "direction": direction.name(), "pages": pages }),
      )
      .await
      .map(drop)
      .map_err(|e| classify(e, true, DriverError::Engine))
  }

  async fn hold(&mut self, target: &TargetSpec, duration_ms: u64) -> Result<(), DriverError> {
    let mut arguments = json!({ "duration_ms": duration_ms });
    match (&target.locator, &target.selector) {
      (Some(locator), _) => arguments["locator"] = json!(locator),
      (None, Some(selector)) => arguments["selector"] = json!(selector),
      (None, None) => return Err(DriverError::NotFound("empty target".into())),
    }
    self
      .call("press_and_hold", arguments)
      .await
      .map(drop)
      .map_err(|e| classify(e, true, DriverError::Engine))
  }

  async fn screenshot(&mut self, full_page: bool) -> Result<Vec<u8>, DriverError> {
    use base64::{engine::general_purpose::STANDARD, Engine as _};
    let answer = self
      .call(
        "screenshot",
        json!({ "format": "jpeg", "full_page": full_page }),
      )
      .await
      .map_err(|e| classify(e, true, DriverError::Engine))?;
    let data = answer
      .pointer("/content/0/data")
      .and_then(Value::as_str)
      .ok_or_else(|| DriverError::Engine("no image in the answer".into()))?;
    STANDARD
      .decode(data)
      .map_err(|_| DriverError::Engine("the image is not base64".into()))
  }

  async fn extract(
    &mut self,
    target: Option<&TargetSpec>,
    source: ExtractSource,
    attribute: Option<&str>,
  ) -> Result<String, DriverError> {
    let nothing = || {
      DriverError::NotFound(format!(
        "nothing to read ({source:?}) at {}",
        target.map_or_else(|| "the page".to_string(), TargetSpec::describe)
      ))
    };
    let Some(target) = target else {
      return match source {
        ExtractSource::Url => self.current_url().await,
        ExtractSource::Title => self
          .evaluate("document.title")
          .await?
          .as_str()
          .map(str::to_string)
          .ok_or_else(nothing),
        _ => Err(DriverError::NotFound("this source needs a target".into())),
      };
    };
    let read = match (&target.locator, &target.selector) {
      (Some(locator), _) => {
        let answer = self
          .call("resolve_locator", json!({ "locator": locator }))
          .await
          .map_err(|e| classify(e, false, DriverError::Engine))?;
        let found = payload(&answer);
        let found = found.get("match").cloned().unwrap_or(Value::Null);
        match source {
          ExtractSource::Text => found.get("text").cloned(),
          ExtractSource::Value => found.get("value").cloned(),
          ExtractSource::Url => found.get("url").cloned(),
          ExtractSource::Attribute => found
            .get("attributes")
            .and_then(Value::as_array)
            .and_then(|list| {
              list
                .iter()
                .find(|entry| entry.get("name").and_then(Value::as_str) == attribute)
            })
            .and_then(|entry| entry.get("value").cloned()),
          ExtractSource::Title => None,
        }
      }
      (None, Some(selector)) => {
        let expression = ELEMENT_READ_JS
          .replace("__SELECTOR__", &json!(selector).to_string())
          .replace("__SOURCE__", &json!(source).to_string())
          .replace("__ATTRIBUTE__", &json!(attribute).to_string());
        Some(self.evaluate(&expression).await?)
      }
      (None, None) => return Err(DriverError::NotFound("empty target".into())),
    };
    read
      .as_ref()
      .and_then(Value::as_str)
      .map(str::to_string)
      .ok_or_else(nothing)
  }
}

/// Reads one thing from the first element a selector matches; null when
/// there is no element or nothing to read.
const ELEMENT_READ_JS: &str = r#"(() => {
  const el = document.querySelector(__SELECTOR__);
  if (!el) return null;
  switch (__SOURCE__) {
    case 'text': return el.innerText ?? el.textContent ?? '';
    case 'value': return 'value' in el ? String(el.value) : null;
    case 'attribute': return el.getAttribute(__ATTRIBUTE__);
    case 'url': return el.href || el.getAttribute('href') || el.currentSrc || el.src || null;
  }
  return null;
})()"#;

impl<C: ToolCaller> McpToolDriver<C> {
  /// What a page expression returned. Its error keeps only the code: a
  /// script error can quote page content.
  async fn evaluate(&self, expression: &str) -> Result<Value, DriverError> {
    let answer = self
      .call("evaluate_javascript", json!({ "expression": expression }))
      .await
      .map_err(|e| classify(e, false, DriverError::Engine))?;
    Ok(
      payload(&answer)
        .get("value")
        .cloned()
        .unwrap_or(Value::Null),
    )
  }

  /// Gives a CSS selector up to one `wait_for` call to appear, so a click or
  /// typing right after a navigation does not fail while the page still
  /// builds. The node's own timeout bounds the whole step; when the element
  /// never comes, the action itself reports it.
  async fn await_selector(&self, selector: &str) -> Result<(), DriverError> {
    let arguments =
      json!({ "selector": selector, "gone": false, "timeout_ms": TOOL_WAIT_LIMIT_MS });
    match self.call("wait_for", arguments).await {
      Ok(_) => Ok(()),
      Err(failure) if failure.code.as_deref() == Some("TIMEOUT") => Ok(()),
      Err(failure) => Err(classify(failure, true, DriverError::Engine)),
    }
  }

  /// One short `wait_for`: whether the text or selector is on the page now.
  async fn seen_now(&self, mut arguments: Value) -> Result<bool, DriverError> {
    arguments["gone"] = json!(false);
    arguments["timeout_ms"] = json!(TOOL_WAIT_FLOOR_MS);
    match self.call("wait_for", arguments).await {
      Ok(answer) => Ok(payload(&answer).get("met").and_then(Value::as_bool) == Some(true)),
      Err(failure) if failure.code.as_deref() == Some("TIMEOUT") => Ok(false),
      Err(failure) => Err(classify(failure, true, DriverError::Engine)),
    }
  }
}

#[cfg(test)]
mod tests {
  use super::*;
  use crate::script_builder::model::Locator;
  use std::sync::Mutex;

  #[derive(Default)]
  struct FakeTools {
    calls: Mutex<Vec<(String, Value)>>,
    answers: Mutex<Vec<Result<Value, ToolFailure>>>,
  }

  #[async_trait]
  impl ToolCaller for FakeTools {
    async fn call_tool(&self, tool: &str, arguments: Value) -> Result<Value, ToolFailure> {
      self
        .calls
        .lock()
        .unwrap()
        .push((tool.to_string(), arguments));
      let mut answers = self.answers.lock().unwrap();
      if answers.is_empty() {
        Ok(json!({ "content": [{ "type": "text", "text": "{}" }] }))
      } else {
        answers.remove(0)
      }
    }
  }

  fn failure(code: &str, message: &str) -> ToolFailure {
    ToolFailure {
      code: Some(code.into()),
      message: message.into(),
    }
  }

  fn locator() -> TargetSpec {
    TargetSpec {
      locator: Some(Locator {
        role: Some("textField".into()),
        name_contains: Some("Pass".into()),
        ..Locator::default()
      }),
      selector: None,
    }
  }

  #[tokio::test]
  async fn nodes_become_the_tools_an_agent_calls() {
    let tools = FakeTools::default();
    let mut driver = McpToolDriver::new(&tools, "p1");
    driver
      .navigate("https://example.com", WaitUntil::Load)
      .await
      .unwrap();
    driver.click(&TargetSpec::selector("#go")).await.unwrap();
    driver.click(&locator()).await.unwrap();
    driver
      .type_text(&locator(), "hunter2", true, true)
      .await
      .unwrap();
    driver
      .type_text(&TargetSpec::selector("#q"), "x", false, false)
      .await
      .unwrap();
    let calls = tools.calls.lock().unwrap().clone();
    let names: Vec<&str> = calls.iter().map(|(name, _)| name.as_str()).collect();
    assert_eq!(
      names,
      [
        "navigate",
        "wait_for",
        "click_element",
        "click_locator",
        "type_locator",
        "wait_for",
        "type_text"
      ]
    );
    assert!(calls.iter().all(|(_, args)| args["profile_id"] == "p1"));
    assert_eq!(calls[1].1["selector"], "#go");
    assert_eq!(calls[1].1["timeout_ms"], TOOL_WAIT_LIMIT_MS);
    assert_eq!(calls[3].1["locator"]["nameContains"], "Pass");
    assert_eq!(calls[4].1["typos"], true);
    assert_eq!(calls[4].1["clear_first"], true);
    assert_eq!(calls[5].1["selector"], "#q");
    assert_eq!(calls[6].1["instant"], true);
    assert_eq!(calls[6].1["clear_first"], false);
  }

  #[tokio::test]
  async fn a_selector_that_never_appears_is_reported_by_the_click() {
    let tools = FakeTools::default();
    tools.answers.lock().unwrap().extend([
      Err(failure("TIMEOUT", "not yet")),
      Err(failure("TOOL_FAILED", "Element not found: #late")),
    ]);
    let mut driver = McpToolDriver::new(&tools, "p1");
    let error = driver
      .click(&TargetSpec::selector("#late"))
      .await
      .unwrap_err();
    assert!(matches!(error, DriverError::Engine(message) if message.contains("Element not found")));

    tools
      .answers
      .lock()
      .unwrap()
      .push(Err(failure("AGENT_PAUSED", "paused")));
    assert!(matches!(
      driver.click(&TargetSpec::selector("#late")).await,
      Err(DriverError::Interrupted(_))
    ));
  }

  #[tokio::test]
  async fn a_typing_error_keeps_its_code_and_drops_what_the_field_holds() {
    let tools = FakeTools::default();
    tools
      .answers
      .lock()
      .unwrap()
      .push(Err(failure("TYPE_NOT_APPLIED", "the field holds hunter2")));
    let mut driver = McpToolDriver::new(&tools, "p1");
    let error = driver
      .type_text(&locator(), "hunter2", true, true)
      .await
      .unwrap_err();
    assert_eq!(error, DriverError::Engine("TYPE_NOT_APPLIED".into()));
    assert!(!error.to_string().contains("hunter2"));
  }

  #[tokio::test]
  async fn refusals_map_onto_driver_errors() {
    let tools = FakeTools::default();
    tools.answers.lock().unwrap().extend([
      Err(failure("AGENT_PAUSED", "paused")),
      Err(failure("LOCATOR_AMBIGUOUS", "two buttons")),
      Err(ToolFailure {
        code: None,
        message: "net::ERR_NAME_NOT_RESOLVED".into(),
      }),
    ]);
    let mut driver = McpToolDriver::new(&tools, "p1");
    assert!(matches!(
      driver.click(&locator()).await,
      Err(DriverError::Interrupted(_))
    ));
    assert!(matches!(
      driver.click(&locator()).await,
      Err(DriverError::NotFound(_))
    ));
    assert!(matches!(
      driver.navigate("https://nope.invalid", WaitUntil::Load).await,
      Err(DriverError::Navigation(message)) if message.contains("ERR_NAME_NOT_RESOLVED")
    ));
  }

  #[tokio::test]
  async fn wait_for_is_met_or_times_out() {
    let tools = FakeTools::default();
    tools
      .answers
      .lock()
      .unwrap()
      .push(Ok(json!({ "structuredContent": { "met": true } })));
    let mut driver = McpToolDriver::new(&tools, "p1");
    let condition = WaitCondition {
      text: Some("Welcome".into()),
      selector: None,
      gone: false,
    };
    driver.wait_for(&condition, 60_000).await.unwrap();
    let first = tools.calls.lock().unwrap()[0].1.clone();
    assert_eq!(first["timeout_ms"], TOOL_WAIT_LIMIT_MS);
    assert_eq!(first["text"], "Welcome");

    tools
      .answers
      .lock()
      .unwrap()
      .push(Ok(json!({ "structuredContent": { "met": false } })));
    assert!(matches!(
      driver.wait_for(&condition, 0).await,
      Err(DriverError::Timeout(_))
    ));
  }

  #[tokio::test]
  async fn the_url_comes_from_the_page() {
    let tools = FakeTools::default();
    tools.answers.lock().unwrap().push(Ok(json!({
      "content": [{ "type": "text", "text": "{\"value\":\"https://example.com/a\",\"type\":\"string\"}" }]
    })));
    let mut driver = McpToolDriver::new(&tools, "p1");
    assert_eq!(driver.current_url().await.unwrap(), "https://example.com/a");
  }

  #[tokio::test]
  async fn probes_answer_at_once_from_the_locator_and_wait_tools() {
    let tools = FakeTools::default();
    *tools.answers.lock().unwrap() = vec![
      Err(failure("LOCATOR_NO_MATCH", "nothing")),
      Err(failure("LOCATOR_AMBIGUOUS", "two")),
      Ok(json!({ "structuredContent": { "met": true } })),
      Ok(json!({ "structuredContent": { "met": false } })),
      Err(failure("PROFILE_HELD_BY_HUMAN", "held")),
    ];
    let mut driver = McpToolDriver::new(&tools, "p1");
    assert!(!driver.element_exists(&locator()).await.unwrap());
    assert!(driver.element_exists(&locator()).await.unwrap());
    assert!(driver
      .element_exists(&TargetSpec::selector("#menu"))
      .await
      .unwrap());
    assert!(!driver.text_present("Welcome").await.unwrap());
    assert!(matches!(
      driver.text_present("Welcome").await,
      Err(DriverError::Interrupted(_))
    ));
    let calls = tools.calls.lock().unwrap().clone();
    assert_eq!(calls[2].0, "wait_for");
    assert_eq!(calls[2].1["selector"], "#menu");
    assert_eq!(calls[2].1["timeout_ms"], TOOL_WAIT_FLOOR_MS);
    assert_eq!(calls[3].1["text"], "Welcome");
  }

  #[tokio::test]
  async fn page_actions_and_reads_use_the_agent_tools() {
    use base64::{engine::general_purpose::STANDARD, Engine as _};
    let tools = FakeTools::default();
    *tools.answers.lock().unwrap() = vec![
      Ok(json!({})),
      Ok(json!({})),
      Ok(json!({})),
      Ok(
        json!({ "content": [{ "type": "image", "data": STANDARD.encode([1u8, 2, 3]), "mimeType": "image/jpeg" }] }),
      ),
      Ok(
        json!({ "structuredContent": { "match": { "text": "Order 7", "attributes": [{ "name": "href", "value": "/o/7" }] } } }),
      ),
      Ok(json!({ "structuredContent": { "match": { "text": "Order 7", "attributes": [] } } })),
      Ok(json!({ "structuredContent": { "value": "42" } })),
      Ok(json!({ "structuredContent": { "value": null } })),
    ];
    let mut driver = McpToolDriver::new(&tools, "p1");
    driver
      .press_key("Enter", &[KeyModifier::Shift])
      .await
      .unwrap();
    driver.scroll(ScrollDirection::Up, 0.5).await.unwrap();
    driver.hold(&locator(), 2000).await.unwrap();
    assert_eq!(driver.screenshot(false).await.unwrap(), vec![1, 2, 3]);
    assert_eq!(
      driver
        .extract(Some(&locator()), ExtractSource::Attribute, Some("href"))
        .await
        .unwrap(),
      "/o/7"
    );
    assert!(matches!(
      driver
        .extract(Some(&locator()), ExtractSource::Value, None)
        .await,
      Err(DriverError::NotFound(_))
    ));
    let sel = TargetSpec::selector("#qty");
    assert_eq!(
      driver
        .extract(Some(&sel), ExtractSource::Value, None)
        .await
        .unwrap(),
      "42"
    );
    let missing = driver
      .extract(Some(&sel), ExtractSource::Text, None)
      .await
      .unwrap_err();
    assert!(matches!(missing, DriverError::NotFound(_)));

    let calls = tools.calls.lock().unwrap().clone();
    let names: Vec<&str> = calls.iter().map(|(name, _)| name.as_str()).collect();
    assert_eq!(
      names,
      [
        "press_key",
        "scroll",
        "press_and_hold",
        "screenshot",
        "resolve_locator",
        "resolve_locator",
        "evaluate_javascript",
        "evaluate_javascript"
      ]
    );
    assert_eq!(calls[0].1["modifiers"], json!(["shift"]));
    assert_eq!(calls[1].1["direction"], "up");
    assert_eq!(calls[2].1["duration_ms"], 2000);
    assert_eq!(calls[3].1["format"], "jpeg");
    let expression = calls[6].1["expression"].as_str().unwrap();
    assert!(expression.contains(r##"querySelector("#qty")"##));
    assert!(expression.contains(r#"switch ("value")"#));
  }
}
