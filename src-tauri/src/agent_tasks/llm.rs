//! The model the local agent engine thinks with: the person's own endpoint.
//!
//! One provider for now, any OpenAI-compatible `/chat/completions` with tool
//! calling (OpenAI, OpenRouter, LM Studio, vLLM, a local Ollama). The settings
//! are sealed with this installation's vault key, like the profile secrets;
//! the window only learns whether a key is set, never the key.

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::time::Duration;

const HEADER: &[u8; 5] = b"DBLLM";
const REQUEST_TIMEOUT: Duration = Duration::from_secs(120);
const RETRIES: u32 = 3;
const MAX_URL_CHARS: usize = 500;
const MAX_MODEL_CHARS: usize = 200;
const MAX_KEY_CHARS: usize = 500;

fn magic() -> [u8; 6] {
  let mut magic = [0u8; 6];
  magic[..5].copy_from_slice(HEADER);
  magic[5] = 1;
  magic
}

fn settings_file() -> std::path::PathBuf {
  crate::app_dirs::data_subdir().join("agent_model.dat")
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
struct StoredSettings {
  provider: String,
  base_url: String,
  model: String,
  #[serde(default)]
  api_key: String,
}

/// What the window may know about the model settings.
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct ModelSettingsView {
  pub provider: String,
  pub base_url: String,
  pub model: String,
  pub has_key: bool,
  pub configured: bool,
}

fn read() -> Result<Option<StoredSettings>, String> {
  match crate::vault::open(&settings_file(), &magic())? {
    None => Ok(None),
    Some(json) => serde_json::from_str(&json)
      .map(Some)
      .map_err(|e| format!("agent model settings are unreadable: {e}")),
  }
}

fn write(settings: &StoredSettings) -> Result<(), String> {
  let file = settings_file();
  if let Some(dir) = file.parent() {
    std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
  }
  let json = serde_json::to_string(settings).map_err(|e| e.to_string())?;
  crate::vault::seal(&file, &magic(), &json)?;
  crate::app_dirs::restrict_to_owner(&file);
  Ok(())
}

fn view(settings: Option<&StoredSettings>) -> ModelSettingsView {
  match settings {
    None => ModelSettingsView {
      provider: "openai_compatible".to_string(),
      base_url: String::new(),
      model: String::new(),
      has_key: false,
      configured: false,
    },
    Some(s) => ModelSettingsView {
      provider: s.provider.clone(),
      base_url: s.base_url.clone(),
      model: s.model.clone(),
      has_key: !s.api_key.is_empty(),
      configured: !s.base_url.is_empty() && !s.model.is_empty(),
    },
  }
}

/// A base URL the client may call: http or https, no credentials, no query.
fn normalize_base_url(raw: &str) -> Result<String, String> {
  let trimmed = raw.trim().trim_end_matches('/');
  if trimmed.is_empty() || trimmed.chars().count() > MAX_URL_CHARS {
    return Err(crate::backend_error("AGENT_MODEL_URL_INVALID"));
  }
  let url =
    url::Url::parse(trimmed).map_err(|_| crate::backend_error("AGENT_MODEL_URL_INVALID"))?;
  let usable = matches!(url.scheme(), "http" | "https")
    && url.host_str().is_some()
    && url.username().is_empty()
    && url.password().is_none()
    && url.query().is_none()
    && url.fragment().is_none();
  if !usable {
    return Err(crate::backend_error("AGENT_MODEL_URL_INVALID"));
  }
  Ok(trimmed.to_string())
}

/// The settings the engine runs with, or `AGENT_MODEL_NOT_CONFIGURED`.
pub fn configured_model() -> Result<ChatModel, String> {
  let settings = read()?.ok_or_else(|| crate::backend_error("AGENT_MODEL_NOT_CONFIGURED"))?;
  if settings.base_url.is_empty() || settings.model.is_empty() {
    return Err(crate::backend_error("AGENT_MODEL_NOT_CONFIGURED"));
  }
  Ok(ChatModel::OpenAiCompatible(OpenAiClient {
    base_url: settings.base_url,
    model: settings.model,
    api_key: (!settings.api_key.is_empty()).then_some(settings.api_key),
  }))
}

// Read by the local engine (8.2).
#[allow(dead_code)]
pub fn is_configured() -> bool {
  read()
    .ok()
    .flatten()
    .is_some_and(|s| view(Some(&s)).configured)
}

#[tauri::command]
pub fn get_agent_model_settings() -> Result<ModelSettingsView, String> {
  Ok(view(read()?.as_ref()))
}

/// Save the settings. `api_key`: absent keeps the stored key, empty clears it.
#[tauri::command]
pub fn save_agent_model_settings(
  base_url: String,
  model: String,
  api_key: Option<String>,
) -> Result<ModelSettingsView, String> {
  let base_url = normalize_base_url(&base_url)?;
  let model = model.trim().to_string();
  if model.is_empty() || model.chars().count() > MAX_MODEL_CHARS {
    return Err(crate::backend_error("AGENT_MODEL_NAME_INVALID"));
  }
  let api_key = match api_key {
    Some(key) => {
      let key = key.trim().to_string();
      if key.chars().count() > MAX_KEY_CHARS || key.chars().any(char::is_control) {
        return Err(crate::backend_error("AGENT_MODEL_KEY_INVALID"));
      }
      key
    }
    None => read()?.map(|s| s.api_key).unwrap_or_default(),
  };
  let settings = StoredSettings {
    provider: "openai_compatible".to_string(),
    base_url,
    model,
    api_key,
  };
  write(&settings)?;
  log::info!(
    "Agent model settings saved has_key={}",
    !settings.api_key.is_empty()
  );
  Ok(view(Some(&settings)))
}

#[derive(Debug, Clone, Serialize)]
pub struct ModelCheck {
  pub latency_ms: u64,
  pub input_tokens: u64,
  pub output_tokens: u64,
}

/// One small call that must come back as a tool call: a model that cannot
/// call tools cannot drive a browser.
#[tauri::command]
pub async fn test_agent_model() -> Result<ModelCheck, String> {
  let model = configured_model()?;
  let started = std::time::Instant::now();
  let tools = [ToolSpec {
    name: "report".to_string(),
    description: "Report that the check worked.".to_string(),
    parameters: json!({
      "type": "object",
      "properties": { "ok": { "type": "boolean" } },
      "required": ["ok"]
    }),
  }];
  let messages = [
    Message::system("You are a connectivity check. Always answer by calling the report tool."),
    Message::user("Call the report tool with ok set to true."),
  ];
  let reply = model
    .complete(&messages, &tools)
    .await
    .map_err(|e| e.code())?;
  if reply.tool_calls.is_empty() {
    return Err(crate::backend_error("AGENT_MODEL_NO_TOOLS"));
  }
  let latency_ms = started.elapsed().as_millis() as u64;
  log::info!(
    "Agent model check passed elapsed_ms={latency_ms} tokens={}",
    reply.usage.input_tokens + reply.usage.output_tokens
  );
  Ok(ModelCheck {
    latency_ms,
    input_tokens: reply.usage.input_tokens,
    output_tokens: reply.usage.output_tokens,
  })
}

// ---- Conversation types, shared by every provider ----

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Role {
  System,
  User,
  Assistant,
  Tool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ToolCall {
  pub id: String,
  pub name: String,
  pub arguments: Value,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Message {
  pub role: Role,
  #[serde(default)]
  pub content: String,
  #[serde(default)]
  pub tool_calls: Vec<ToolCall>,
  /// The call a `Tool` message answers.
  #[serde(default)]
  pub tool_call_id: Option<String>,
}

impl Message {
  pub fn system(text: &str) -> Self {
    Self::text(Role::System, text)
  }
  pub fn user(text: &str) -> Self {
    Self::text(Role::User, text)
  }
  pub fn text(role: Role, text: &str) -> Self {
    Self {
      role,
      content: text.to_string(),
      tool_calls: Vec::new(),
      tool_call_id: None,
    }
  }
  #[allow(dead_code)]
  pub fn tool_result(call_id: &str, text: &str) -> Self {
    Self {
      role: Role::Tool,
      content: text.to_string(),
      tool_calls: Vec::new(),
      tool_call_id: Some(call_id.to_string()),
    }
  }
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ToolSpec {
  pub name: String,
  pub description: String,
  pub parameters: Value,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
pub struct Usage {
  pub input_tokens: u64,
  pub output_tokens: u64,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Reply {
  pub text: String,
  pub tool_calls: Vec<ToolCall>,
  pub usage: Usage,
}

impl Reply {
  /// The reply as the assistant turn that goes back into the history.
  #[allow(dead_code)]
  pub fn as_message(&self) -> Message {
    Message {
      role: Role::Assistant,
      content: self.text.clone(),
      tool_calls: self.tool_calls.clone(),
      tool_call_id: None,
    }
  }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ModelError {
  /// The endpoint could not be reached, or kept failing on its side.
  Unreachable(String),
  /// The endpoint answered with a refusal (bad key, unknown model, ...).
  Refused { status: u16, detail: String },
  /// The endpoint answered something that is not a completion.
  Malformed(String),
}

impl ModelError {
  pub fn code(&self) -> String {
    match self {
      Self::Unreachable(detail) => {
        crate::backend_error_with_detail("AGENT_MODEL_UNREACHABLE", detail.clone())
      }
      Self::Refused { status, detail } => serde_json::json!({
        "code": "AGENT_MODEL_REFUSED",
        "params": { "status": status.to_string(), "detail": detail },
      })
      .to_string(),
      Self::Malformed(detail) => {
        crate::backend_error_with_detail("AGENT_MODEL_UNREACHABLE", detail.clone())
      }
    }
  }
}

pub enum ChatModel {
  OpenAiCompatible(OpenAiClient),
}

impl ChatModel {
  pub async fn complete(
    &self,
    messages: &[Message],
    tools: &[ToolSpec],
  ) -> Result<Reply, ModelError> {
    match self {
      Self::OpenAiCompatible(client) => client.complete(messages, tools).await,
    }
  }
}

// ---- OpenAI-compatible ----

pub struct OpenAiClient {
  pub base_url: String,
  pub model: String,
  pub api_key: Option<String>,
}

fn openai_message(message: &Message) -> Value {
  let mut out = json!({
    "role": message.role,
    "content": message.content,
  });
  if !message.tool_calls.is_empty() {
    out["tool_calls"] = message
      .tool_calls
      .iter()
      .map(|call| {
        json!({
          "id": call.id,
          "type": "function",
          "function": { "name": call.name, "arguments": call.arguments.to_string() },
        })
      })
      .collect();
  }
  if let Some(id) = &message.tool_call_id {
    out["tool_call_id"] = Value::from(id.as_str());
  }
  out
}

fn openai_body(model: &str, messages: &[Message], tools: &[ToolSpec]) -> Value {
  let mut body = json!({
    "model": model,
    "messages": messages.iter().map(openai_message).collect::<Vec<_>>(),
    "stream": false,
  });
  if !tools.is_empty() {
    body["tools"] = tools
      .iter()
      .map(|tool| {
        json!({
          "type": "function",
          "function": {
            "name": tool.name,
            "description": tool.description,
            "parameters": tool.parameters,
          },
        })
      })
      .collect();
    body["tool_choice"] = Value::from("auto");
  }
  body
}

/// A completion's first choice. Arguments a model wrote as invalid JSON are
/// kept as `{"_raw": ...}`, so the engine can tell the model what was wrong.
fn parse_openai_reply(body: &Value) -> Result<Reply, ModelError> {
  let message = body
    .pointer("/choices/0/message")
    .ok_or_else(|| ModelError::Malformed("the answer has no choices".into()))?;
  let text = message
    .get("content")
    .and_then(Value::as_str)
    .unwrap_or_default()
    .to_string();
  let tool_calls = message
    .get("tool_calls")
    .and_then(Value::as_array)
    .map(|calls| {
      calls
        .iter()
        .enumerate()
        .filter_map(|(index, call)| {
          let function = call.get("function")?;
          let name = function.get("name")?.as_str()?.to_string();
          let arguments = match function.get("arguments") {
            Some(Value::String(raw)) if raw.trim().is_empty() => json!({}),
            Some(Value::String(raw)) => {
              serde_json::from_str(raw).unwrap_or_else(|_| json!({ "_raw": raw }))
            }
            Some(other) => other.clone(),
            None => json!({}),
          };
          let id = call
            .get("id")
            .and_then(Value::as_str)
            .filter(|id| !id.is_empty())
            .map_or_else(|| format!("call_{index}"), str::to_string);
          Some(ToolCall {
            id,
            name,
            arguments,
          })
        })
        .collect()
    })
    .unwrap_or_default();
  let usage = Usage {
    input_tokens: body
      .pointer("/usage/prompt_tokens")
      .and_then(Value::as_u64)
      .unwrap_or(0),
    output_tokens: body
      .pointer("/usage/completion_tokens")
      .and_then(Value::as_u64)
      .unwrap_or(0),
  };
  Ok(Reply {
    text,
    tool_calls,
    usage,
  })
}

/// What an error body says, cut short: never the request, which holds pages.
fn error_detail(body: &str) -> String {
  let parsed: Option<Value> = serde_json::from_str(body).ok();
  let message = parsed
    .as_ref()
    .and_then(|v| {
      v.pointer("/error/message")
        .or_else(|| v.get("error"))
        .or_else(|| v.get("message"))
    })
    .and_then(Value::as_str)
    .unwrap_or(body);
  message.chars().take(300).collect()
}

impl OpenAiClient {
  pub async fn complete(
    &self,
    messages: &[Message],
    tools: &[ToolSpec],
  ) -> Result<Reply, ModelError> {
    let client = reqwest::Client::builder()
      .timeout(REQUEST_TIMEOUT)
      .build()
      .map_err(|e| ModelError::Unreachable(e.to_string()))?;
    let url = format!("{}/chat/completions", self.base_url);
    let body = openai_body(&self.model, messages, tools);
    let mut attempt = 0;
    loop {
      attempt += 1;
      let mut request = client.post(&url).json(&body);
      if let Some(key) = &self.api_key {
        request = request.bearer_auth(key);
      }
      let outcome = request.send().await;
      let retry_after = match outcome {
        Err(e) => {
          if attempt >= RETRIES {
            return Err(ModelError::Unreachable(e.without_url().to_string()));
          }
          None
        }
        Ok(response) => {
          let status = response.status();
          let wait = response
            .headers()
            .get(reqwest::header::RETRY_AFTER)
            .and_then(|v| v.to_str().ok())
            .and_then(|v| v.parse::<u64>().ok())
            .map(Duration::from_secs);
          let text = response
            .text()
            .await
            .map_err(|e| ModelError::Unreachable(e.without_url().to_string()))?;
          if status.is_success() {
            let parsed: Value = serde_json::from_str(&text)
              .map_err(|e| ModelError::Malformed(format!("the answer is not JSON: {e}")))?;
            return parse_openai_reply(&parsed);
          }
          let retryable = status.as_u16() == 429 || status.is_server_error();
          if !retryable || attempt >= RETRIES {
            return Err(if status.is_server_error() {
              ModelError::Unreachable(format!("{status}: {}", error_detail(&text)))
            } else {
              ModelError::Refused {
                status: status.as_u16(),
                detail: error_detail(&text),
              }
            });
          }
          wait
        }
      };
      let backoff = Duration::from_secs(1 << (attempt - 1));
      tokio::time::sleep(retry_after.unwrap_or(backoff).min(Duration::from_secs(30))).await;
    }
  }
}

#[cfg(test)]
mod tests {
  use super::*;
  use wiremock::matchers::{header, method, path};
  use wiremock::{Mock, MockServer, ResponseTemplate};

  fn client(server: &MockServer, key: Option<&str>) -> OpenAiClient {
    OpenAiClient {
      base_url: format!("{}/v1", server.uri()),
      model: "test-model".into(),
      api_key: key.map(str::to_string),
    }
  }

  fn tool() -> ToolSpec {
    ToolSpec {
      name: "click".into(),
      description: "Click".into(),
      parameters: json!({ "type": "object", "properties": {} }),
    }
  }

  #[test]
  fn a_history_reads_as_openai_messages() {
    let reply = Reply {
      text: String::new(),
      tool_calls: vec![ToolCall {
        id: "c1".into(),
        name: "click".into(),
        arguments: json!({ "x": 1 }),
      }],
      usage: Usage::default(),
    };
    let body = openai_body(
      "m",
      &[
        Message::system("s"),
        Message::user("u"),
        reply.as_message(),
        Message::tool_result("c1", "done"),
      ],
      &[tool()],
    );
    assert_eq!(body["messages"][0]["role"], "system");
    assert_eq!(
      body["messages"][2]["tool_calls"][0]["function"]["arguments"],
      "{\"x\":1}"
    );
    assert_eq!(body["messages"][3]["tool_call_id"], "c1");
    assert_eq!(body["tools"][0]["function"]["name"], "click");
    assert_eq!(body["tool_choice"], "auto");
  }

  #[test]
  fn tool_calls_and_usage_are_read_and_bad_arguments_kept_raw() {
    let reply = parse_openai_reply(&json!({
      "choices": [{ "message": { "content": null, "tool_calls": [
        { "id": "a", "type": "function", "function": { "name": "click", "arguments": "{\"locator\":{\"role\":\"button\"}}" } },
        { "type": "function", "function": { "name": "type", "arguments": "{oops" } }
      ] } }],
      "usage": { "prompt_tokens": 120, "completion_tokens": 8 }
    }))
    .unwrap();
    assert_eq!(reply.text, "");
    assert_eq!(reply.tool_calls[0].arguments["locator"]["role"], "button");
    assert_eq!(reply.tool_calls[1].id, "call_1");
    assert_eq!(reply.tool_calls[1].arguments["_raw"], "{oops");
    assert_eq!(
      reply.usage,
      Usage {
        input_tokens: 120,
        output_tokens: 8
      }
    );
  }

  #[test]
  fn only_plain_http_urls_are_accepted() {
    assert_eq!(
      normalize_base_url(" http://127.0.0.1:11434/v1/ ").unwrap(),
      "http://127.0.0.1:11434/v1"
    );
    assert!(normalize_base_url("https://api.openai.com/v1").is_ok());
    for bad in [
      "",
      "ftp://x/v1",
      "https://user:pw@x/v1",
      "https://x/v1?k=1",
      "not a url",
    ] {
      assert!(normalize_base_url(bad).is_err(), "{bad}");
    }
  }

  #[tokio::test]
  async fn the_key_goes_as_a_bearer_and_the_reply_is_read() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
      .and(path("/v1/chat/completions"))
      .and(header("authorization", "Bearer sk-test"))
      .respond_with(ResponseTemplate::new(200).set_body_json(json!({
        "choices": [{ "message": { "content": "hello" } }]
      })))
      .mount(&server)
      .await;
    let reply = client(&server, Some("sk-test"))
      .complete(&[Message::user("hi")], &[])
      .await
      .unwrap();
    assert_eq!(reply.text, "hello");
  }

  #[tokio::test]
  async fn a_refusal_keeps_its_status_and_message() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
      .respond_with(
        ResponseTemplate::new(401)
          .set_body_json(json!({ "error": { "message": "Incorrect API key provided" } })),
      )
      .mount(&server)
      .await;
    let error = client(&server, None)
      .complete(&[Message::user("hi")], &[])
      .await
      .unwrap_err();
    assert_eq!(
      error,
      ModelError::Refused {
        status: 401,
        detail: "Incorrect API key provided".into()
      }
    );
    assert!(error.code().contains("AGENT_MODEL_REFUSED"));
  }

  #[tokio::test]
  async fn a_rate_limit_is_retried() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
      .respond_with(ResponseTemplate::new(429).insert_header("retry-after", "0"))
      .up_to_n_times(1)
      .mount(&server)
      .await;
    Mock::given(method("POST"))
      .respond_with(ResponseTemplate::new(200).set_body_json(json!({
        "choices": [{ "message": { "content": "ok" } }]
      })))
      .mount(&server)
      .await;
    let reply = client(&server, None)
      .complete(&[Message::user("hi")], &[])
      .await
      .unwrap();
    assert_eq!(reply.text, "ok");
  }
}
