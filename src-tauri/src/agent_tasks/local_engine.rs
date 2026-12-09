//! The agent engine Deiden runs itself, for browsers without one (Fury).
//!
//! It answers the same `Wayfern.agent*` commands and sends the same events as
//! the engine inside Wayfern, so chats, batches, approvals and host calls work
//! unchanged on top of it. Each task is a loop: the person's model (see
//! [`super::llm`]) picks a browser tool, the tool runs through the MCP tool
//! engine on the profile's own browser, and the result goes back to the model
//! until it calls `finish`.
//!
//! What reaches the model: the task, the page text and element lists the
//! tools answer with, and the names of the profile's secrets. Never a secret's
//! value: `{{secrets.name}}` in typed text is filled in here, after the model.

use super::engine::{EngineError, EngineLink, Request};
use super::llm::{self, ChatModel, Message, ToolCall, ToolSpec};
use crate::script_builder::mcp_driver::{payload, ToolCaller};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::sync::{mpsc, oneshot};

/// Model turns one task may take before it is ended as failed.
const MAX_TURNS: usize = 60;
/// Replies in a row without a tool call before the text counts as the answer.
const MAX_IDLE_TURNS: usize = 2;
/// The longest tool result the model reads; the rest is cut.
const MAX_TOOL_RESULT_CHARS: usize = 12_000;
/// Tokens per credit, the unit `maxCredits` and the task views count in.
const TOKENS_PER_CREDIT: u64 = 1_000;
/// How long a host call may wait for the person's answer in the chat.
const HOST_WAIT: Duration = Duration::from_secs(600);

/// The browser tools a task may use, all of the MCP tool engine.
const BROWSER_TOOLS: [&str; 18] = [
  "navigate",
  "go_back",
  "get_page_info",
  "get_interactive_elements",
  "click_by_index",
  "type_by_index",
  "click_locator",
  "type_locator",
  "select_option",
  "scroll",
  "press_key",
  "wait_for",
  "get_page_content",
  "extract_structured",
  "get_dialog",
  "handle_dialog",
  "list_tabs",
  "switch_tab",
];

/// Tools whose `text` may hold `{{secrets.name}}`.
const TYPING_TOOLS: [&str; 2] = ["type_by_index", "type_locator"];

enum Control {
  Pause,
  Resume,
  Stop,
  Steer(String),
  Answer(bool),
}

type HostWaits = Arc<Mutex<HashMap<String, oneshot::Sender<Value>>>>;
/// Where a task's events go: the agent store, or a test's list.
type Sink = Arc<dyn Fn(&str, &str, &Value) + Send + Sync>;

fn store_sink() -> Sink {
  Arc::new(|profile_id: &str, method: &str, params: &Value| {
    super::on_engine_event(profile_id, method, params)
  })
}
type Histories = Arc<Mutex<HashMap<String, Vec<Message>>>>;

/// A link to the local engine for one profile.
pub fn link(profile_id: &str) -> EngineLink {
  let (link, rx) = EngineLink::channel();
  tokio::spawn(pump(profile_id.to_string(), rx));
  link
}

async fn pump(profile_id: String, mut rx: mpsc::Receiver<Request>) {
  let mut control: Option<mpsc::UnboundedSender<Control>> = None;
  let mut last_task: Option<String> = None;
  let mut offered: HashMap<String, Vec<String>> = HashMap::new();
  let histories: Histories = Arc::default();
  let host_waits: HostWaits = Arc::default();
  while let Some(request) = rx.recv().await {
    let running = control.as_ref().filter(|tx| !tx.is_closed()).cloned();
    let param = |key: &str| {
      request
        .params
        .get(key)
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string()
    };
    let reply = match request.method.as_str() {
      "Wayfern.agentConfigure" => Ok(json!({})),
      "Wayfern.agentStart" | "Wayfern.agentMessage" if running.is_some() => {
        Err(EngineError::Coded("AGENT_BUSY".into()))
      }
      "Wayfern.agentStart" => match llm::configured_model() {
        Err(code) => Err(EngineError::Coded(super::error_code(&code))),
        Ok(model) => {
          let task_id = param("taskId");
          let host: Vec<String> = request
            .params
            .get("host")
            .and_then(Value::as_array)
            .map(|methods| {
              methods
                .iter()
                .filter_map(|m| m.as_str().map(str::to_string))
                .collect()
            })
            .unwrap_or_default();
          offered.insert(task_id.clone(), host.clone());
          last_task = Some(task_id.clone());
          let (tx, crx) = mpsc::unbounded_channel();
          control = Some(tx);
          let task = Task {
            profile_id: profile_id.clone(),
            task_id: task_id.clone(),
            model,
            host,
            ask_first: param("autonomy") != "auto",
            max_credits: request.params.get("maxCredits").and_then(Value::as_u64),
            control: crx,
            histories: histories.clone(),
            host_waits: host_waits.clone(),
            sink: store_sink(),
          };
          let start = Start::Fresh {
            prompt: param("prompt"),
            start_url: Some(param("startUrl")).filter(|url| !url.is_empty()),
          };
          tokio::spawn(task.run(start));
          Ok(json!({ "taskId": task_id }))
        }
      },
      "Wayfern.agentMessage" => {
        let task_id = param("taskId");
        let known = last_task.as_deref() == Some(task_id.as_str())
          && histories
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .contains_key(&task_id);
        match (known, llm::configured_model()) {
          (false, _) => Err(EngineError::Coded("AGENT_TASK_UNKNOWN".into())),
          (true, Err(code)) => Err(EngineError::Coded(super::error_code(&code))),
          (true, Ok(model)) => {
            let (tx, crx) = mpsc::unbounded_channel();
            control = Some(tx);
            let task = Task {
              profile_id: profile_id.clone(),
              task_id: task_id.clone(),
              model,
              host: offered.get(&task_id).cloned().unwrap_or_default(),
              ask_first: true,
              max_credits: None,
              control: crx,
              histories: histories.clone(),
              host_waits: host_waits.clone(),
              sink: store_sink(),
            };
            tokio::spawn(task.run(Start::FollowUp(param("text"))));
            Ok(json!({}))
          }
        }
      }
      "Wayfern.agentHostReply" => {
        let waiting = host_waits
          .lock()
          .unwrap_or_else(|p| p.into_inner())
          .remove(&param("callId"));
        match waiting {
          Some(reply) => {
            let _ = reply.send(request.params.clone());
            Ok(json!({}))
          }
          None => Err(EngineError::Coded("AGENT_CALL_UNKNOWN".into())),
        }
      }
      "Wayfern.agentControl" | "Wayfern.agentAnswer" => match running {
        None => Err(EngineError::Coded("AGENT_TASK_NOT_FOUND".into())),
        Some(tx) => {
          let params = &request.params;
          let message = if request.method == "Wayfern.agentAnswer" {
            Control::Answer(params.get("approve").and_then(Value::as_bool) == Some(true))
          } else {
            match params.get("action").and_then(Value::as_str) {
              Some("pause") => Control::Pause,
              Some("resume") => Control::Resume,
              Some("steer") => Control::Steer(
                params
                  .get("message")
                  .and_then(Value::as_str)
                  .unwrap_or_default()
                  .to_string(),
              ),
              _ => Control::Stop,
            }
          };
          let _ = tx.send(message);
          Ok(json!({}))
        }
      },
      _ => Err(EngineError::Unsupported),
    };
    let _ = request.reply.send(reply);
  }
}

enum Start {
  Fresh {
    prompt: String,
    start_url: Option<String>,
  },
  FollowUp(String),
}

/// How a task ended, as `Wayfern.agentFinished` reports it.
struct Ending {
  status: &'static str,
  result: Option<String>,
  error: Option<String>,
}

impl Ending {
  fn done(result: String) -> Self {
    Self {
      status: "done",
      result: Some(result),
      error: None,
    }
  }
  fn failed(error: String) -> Self {
    Self {
      status: "failed",
      result: None,
      error: Some(error),
    }
  }
  fn plain(status: &'static str) -> Self {
    Self {
      status,
      result: None,
      error: None,
    }
  }
}

struct Task {
  profile_id: String,
  task_id: String,
  model: ChatModel,
  host: Vec<String>,
  ask_first: bool,
  max_credits: Option<u64>,
  control: mpsc::UnboundedReceiver<Control>,
  histories: Histories,
  host_waits: HostWaits,
  sink: Sink,
}

/// What a turn of the loop came to.
enum Turn {
  Continue,
  End(Ending),
}

struct Run {
  task: Task,
  messages: Vec<Message>,
  tools: Vec<ToolSpec>,
  index: u64,
  tokens: u64,
  paused: bool,
}

impl Task {
  async fn run(self, start: Start) {
    let tools = tool_specs(&self.host);
    let mut messages = match &start {
      Start::Fresh { .. } => vec![Message::system(&system_prompt(
        &self.profile_id,
        self.ask_first,
        &self.host,
      ))],
      Start::FollowUp(_) => self
        .histories
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .get(&self.task_id)
        .cloned()
        .unwrap_or_default(),
    };
    let mut start_url = None;
    match start {
      Start::Fresh {
        prompt,
        start_url: url,
      } => {
        messages.push(Message::user(&prompt));
        start_url = url;
      }
      Start::FollowUp(text) => messages.push(Message::user(&text)),
    }
    let follow_up = messages.len() > 2;
    let mut run = Run {
      index: if follow_up {
        1_000 * messages.len() as u64
      } else {
        0
      },
      task: self,
      messages,
      tools,
      tokens: 0,
      paused: false,
    };
    log::info!(
      "Local agent task started profile={} task={} follow_up={follow_up}",
      run.task.profile_id,
      run.task.task_id
    );
    let ending = run.drive(start_url).await;
    log::info!(
      "Local agent task ended profile={} task={} status={} turns={} tokens={}",
      run.task.profile_id,
      run.task.task_id,
      ending.status,
      run.index,
      run.tokens
    );
    run
      .task
      .histories
      .lock()
      .unwrap_or_else(|p| p.into_inner())
      .insert(run.task.task_id.clone(), run.messages.clone());
    run.finish(ending);
  }
}

impl Run {
  fn emit(&self, method: &str, mut payload: Value) {
    payload["taskId"] = Value::from(self.task.task_id.as_str());
    (self.task.sink)(&self.task.profile_id, method, &payload);
  }

  fn step(&mut self, kind: &str, text: &str, tool: Option<&str>, url: Option<&str>) {
    let mut step = json!({ "index": self.index, "kind": kind, "text": text });
    if let Some(tool) = tool {
      step["tool"] = Value::from(tool);
    }
    if let Some(url) = url {
      step["url"] = Value::from(url);
    }
    self.emit("Wayfern.agentStep", step);
    self.index += 1;
  }

  fn credits(&self) -> u64 {
    self.tokens.div_ceil(TOKENS_PER_CREDIT)
  }

  fn finish(&self, ending: Ending) {
    let mut payload = json!({ "status": ending.status, "creditsUsed": self.credits() });
    if let Some(result) = ending.result {
      payload["result"] = Value::from(result);
    }
    if let Some(error) = ending.error {
      payload["error"] = Value::from(error);
    }
    self.emit("Wayfern.agentFinished", payload);
  }

  /// Take what the person sent since the last look. `Some` ends the task.
  async fn obey(&mut self) -> Option<Ending> {
    loop {
      let message = if self.paused {
        self.task.control.recv().await
      } else {
        match self.task.control.try_recv() {
          Ok(message) => Some(message),
          Err(mpsc::error::TryRecvError::Empty) => return None,
          Err(mpsc::error::TryRecvError::Disconnected) => None,
        }
      };
      match message {
        None | Some(Control::Stop) => return Some(Ending::plain("stopped")),
        Some(Control::Pause) => self.paused = true,
        Some(Control::Resume) => self.paused = false,
        Some(Control::Steer(text)) => {
          self.step("observe", &format!("Noted: {text}"), None, None);
          self
            .messages
            .push(Message::user(&format!("A note from the person: {text}")));
        }
        Some(Control::Answer(_)) => {}
      }
    }
  }

  async fn drive(&mut self, start_url: Option<String>) -> Ending {
    if let Some(url) = start_url {
      let call = ToolCall {
        id: "start".to_string(),
        name: "navigate".to_string(),
        arguments: json!({ "url": url }),
      };
      // The opening navigation is the engine's own, so the model learns of
      // it as a note rather than a call it never made.
      let outcome = self.browser_tool(&call).await;
      self.messages.push(Message::user(&format!(
        "The browser opened {url} for you. Result: {outcome}"
      )));
    }
    let mut idle = 0;
    for _ in 0..MAX_TURNS {
      if let Some(ending) = self.obey().await {
        return ending;
      }
      let reply = tokio::select! {
        reply = self.task.model.complete(&self.messages, &self.tools) => reply,
        message = self.task.control.recv() => match message {
          None | Some(Control::Stop) => return Ending::plain("stopped"),
          Some(Control::Pause) => { self.paused = true; continue; }
          Some(Control::Steer(text)) => {
            self.messages.push(Message::user(&format!("A note from the person: {text}")));
            continue;
          }
          Some(_) => continue,
        },
      };
      let reply = match reply {
        Ok(reply) => reply,
        Err(error) => return Ending::failed(error.code()),
      };
      self.tokens += reply.usage.input_tokens + reply.usage.output_tokens;
      self.emit(
        "Wayfern.agentCredits",
        json!({ "creditsUsed": self.credits() }),
      );
      self.messages.push(reply.as_message());
      let thought = reply.text.trim();
      if reply.tool_calls.is_empty() {
        idle += 1;
        if !thought.is_empty() && idle >= MAX_IDLE_TURNS {
          return Ending::done(thought.to_string());
        }
        self.messages.push(Message::user(
          "Use a tool to go on, or call finish with your answer.",
        ));
        continue;
      }
      idle = 0;
      if !thought.is_empty() {
        let short: String = thought.chars().take(400).collect();
        self.step("think", &short, None, None);
      }
      for call in &reply.tool_calls {
        match self.handle(call).await {
          Turn::Continue => {}
          Turn::End(ending) => return ending,
        }
      }
      if self
        .task
        .max_credits
        .is_some_and(|max| self.credits() >= max)
      {
        return Ending::plain("budget");
      }
    }
    Ending::failed(crate::backend_error("AGENT_STEP_LIMIT"))
  }

  async fn handle(&mut self, call: &ToolCall) -> Turn {
    if let Some(raw) = call.arguments.get("_raw") {
      self.messages.push(Message::tool_result(
        &call.id,
        &format!("The arguments were not valid JSON: {raw}"),
      ));
      return Turn::Continue;
    }
    match call.name.as_str() {
      "finish" => {
        let result = call
          .arguments
          .get("result")
          .and_then(Value::as_str)
          .unwrap_or_default()
          .to_string();
        Turn::End(Ending::done(result))
      }
      "ask_person" => {
        let question = call
          .arguments
          .get("question")
          .and_then(Value::as_str)
          .unwrap_or("May I go on?")
          .to_string();
        let approval_id = format!("{}-{}", self.task.task_id, self.index);
        self.emit(
          "Wayfern.agentApproval",
          json!({ "approvalId": approval_id, "question": question }),
        );
        loop {
          match self.task.control.recv().await {
            None | Some(Control::Stop) => return Turn::End(Ending::plain("stopped")),
            Some(Control::Answer(approve)) => {
              let answer = if approve {
                "The person approved. Go on."
              } else {
                "The person declined. Do not do it; find another way or finish."
              };
              self.messages.push(Message::tool_result(&call.id, answer));
              return Turn::Continue;
            }
            Some(Control::Steer(text)) => {
              self.messages.push(Message::tool_result(
                &call.id,
                &format!("The person answered: {text}"),
              ));
              return Turn::Continue;
            }
            Some(_) => {}
          }
        }
      }
      "call_app" => {
        let outcome = self.host_call(call).await;
        self.messages.push(Message::tool_result(&call.id, &outcome));
        Turn::Continue
      }
      name if BROWSER_TOOLS.contains(&name) => {
        let outcome = self.browser_tool(call).await;
        self.messages.push(Message::tool_result(&call.id, &outcome));
        Turn::Continue
      }
      other => {
        self.messages.push(Message::tool_result(
          &call.id,
          &format!("There is no tool named {other}."),
        ));
        Turn::Continue
      }
    }
  }

  /// Run one browser tool; the text the model reads back.
  async fn browser_tool(&mut self, call: &ToolCall) -> String {
    let url = call.arguments.get("url").and_then(Value::as_str);
    self.step("act", &describe(call), Some(&call.name), url);
    let mut arguments = call.arguments.clone();
    if !arguments.is_object() {
      arguments = json!({});
    }
    if TYPING_TOOLS.contains(&call.name.as_str()) {
      if let Some(text) = arguments.get("text").and_then(Value::as_str) {
        match fill_secrets(&self.task.profile_id, text) {
          Ok(filled) => arguments["text"] = Value::from(filled),
          Err(name) => return format!("There is no secret named {name} for this profile."),
        }
      }
    }
    arguments["profile_id"] = Value::from(self.task.profile_id.as_str());
    let server = crate::mcp_server::McpServer::instance();
    match server.call_tool(&call.name, arguments).await {
      Ok(result) => {
        let body = payload(&result);
        let text = match &body {
          Value::String(text) => text.clone(),
          other => other.to_string(),
        };
        clip(&text)
      }
      Err(failure) => {
        // A typing error can describe what the field holds: keep only the code.
        let detail = if TYPING_TOOLS.contains(&call.name.as_str()) {
          String::new()
        } else {
          format!(": {}", clip(&failure.message))
        };
        let code = failure.code.unwrap_or_else(|| "TOOL_FAILED".to_string());
        self.step(
          "observe",
          &format!("{} failed ({code})", call.name),
          None,
          None,
        );
        format!("Error {code}{detail}")
      }
    }
  }

  /// Ask the app through a host call and wait for its answer.
  async fn host_call(&mut self, call: &ToolCall) -> String {
    let method = call
      .arguments
      .get("method")
      .and_then(Value::as_str)
      .unwrap_or_default()
      .to_string();
    if !self.task.host.contains(&method) {
      return format!("The app does not offer {method} here.");
    }
    let call_id = format!("{}-h{}", self.task.task_id, self.index);
    let (tx, rx) = oneshot::channel();
    self
      .task
      .host_waits
      .lock()
      .unwrap_or_else(|p| p.into_inner())
      .insert(call_id.clone(), tx);
    self.step(
      "act",
      &format!("Asking the app: {method}"),
      Some("call_app"),
      None,
    );
    let params = call
      .arguments
      .get("params")
      .cloned()
      .unwrap_or_else(|| json!({}));
    (self.task.sink)(
      &self.task.profile_id,
      "Wayfern.agentHostCall",
      &json!({ "taskId": self.task.task_id, "callId": call_id, "method": method, "params": params }),
    );
    match tokio::time::timeout(HOST_WAIT, rx).await {
      Ok(Ok(reply)) => match (reply.get("result"), reply.get("error")) {
        (Some(result), _) => clip(&result.to_string()),
        (None, Some(error)) => format!("The app refused: {error}"),
        _ => "The app answered nothing.".to_string(),
      },
      _ => {
        self
          .task
          .host_waits
          .lock()
          .unwrap_or_else(|p| p.into_inner())
          .remove(&call_id);
        "The app did not answer in time.".to_string()
      }
    }
  }
}

/// A short line for the step list: the tool and what it was aimed at, never
/// typed text.
fn describe(call: &ToolCall) -> String {
  let args = &call.arguments;
  let target = args
    .get("url")
    .or_else(|| args.pointer("/locator/name"))
    .or_else(|| args.pointer("/locator/text"))
    .or_else(|| args.get("index"))
    .or_else(|| args.get("key"))
    .or_else(|| args.get("direction"))
    .map(|v| match v {
      Value::String(s) => s.clone(),
      other => other.to_string(),
    });
  match target {
    Some(target) => format!(
      "{} {}",
      call.name,
      target.chars().take(120).collect::<String>()
    ),
    None => call.name.clone(),
  }
}

fn clip(text: &str) -> String {
  if text.chars().count() <= MAX_TOOL_RESULT_CHARS {
    return text.to_string();
  }
  let mut cut: String = text.chars().take(MAX_TOOL_RESULT_CHARS).collect();
  cut.push_str("\n[cut: the rest is longer than this tool result may be]");
  cut
}

/// `{{secrets.name}}` filled in from the profile's sealed secrets; the name of
/// the first one that does not exist otherwise.
fn fill_secrets(profile_id: &str, text: &str) -> Result<String, String> {
  if !text.contains("{{secrets.") {
    return Ok(text.to_string());
  }
  let values = crate::profile_secrets::values(profile_id).unwrap_or_default();
  fill_from(&values, text)
}

fn fill_from(
  values: &std::collections::BTreeMap<String, String>,
  text: &str,
) -> Result<String, String> {
  let mut out = String::with_capacity(text.len());
  let mut rest = text;
  while let Some(start) = rest.find("{{secrets.") {
    out.push_str(&rest[..start]);
    let after = &rest[start + "{{secrets.".len()..];
    let Some(end) = after.find("}}") else {
      out.push_str(&rest[start..]);
      return Ok(out);
    };
    let name = after[..end].trim();
    match values.get(name) {
      Some(value) => out.push_str(value),
      None => return Err(name.to_string()),
    }
    rest = &after[end + 2..];
  }
  out.push_str(rest);
  Ok(out)
}

/// The browser tools as the MCP engine describes them, without `profile_id`
/// (the engine adds it), and the engine's own tools.
fn tool_specs(host: &[String]) -> Vec<ToolSpec> {
  let mut specs: Vec<ToolSpec> = crate::mcp_server::McpServer::instance()
    .get_tools()
    .into_iter()
    .filter(|tool| BROWSER_TOOLS.contains(&tool.name.as_str()))
    .map(|tool| ToolSpec {
      parameters: without_profile_id(tool.input_schema),
      name: tool.name,
      description: tool.description,
    })
    .collect();
  specs.push(ToolSpec {
    name: "finish".to_string(),
    description: "End the task with your answer for the person, in Markdown.".to_string(),
    parameters: json!({
      "type": "object",
      "properties": { "result": { "type": "string" } },
      "required": ["result"]
    }),
  });
  specs.push(ToolSpec {
    name: "ask_person".to_string(),
    description: "Ask the person to approve a step before you take it, and wait for the answer."
      .to_string(),
    parameters: json!({
      "type": "object",
      "properties": { "question": { "type": "string" } },
      "required": ["question"]
    }),
  });
  if !host.is_empty() {
    specs.push(ToolSpec {
      name: "call_app".to_string(),
      description: "Ask the Deiden app itself: read profiles, routines or credits, or propose a change the person confirms.".to_string(),
      parameters: json!({
        "type": "object",
        "properties": {
          "method": { "type": "string", "enum": host },
          "params": { "type": "object" }
        },
        "required": ["method"]
      }),
    });
  }
  specs
}

fn without_profile_id(mut schema: Value) -> Value {
  if let Some(properties) = schema.get_mut("properties").and_then(Value::as_object_mut) {
    properties.remove("profile_id");
  }
  if let Some(required) = schema.get_mut("required").and_then(Value::as_array_mut) {
    required.retain(|name| name != "profile_id");
  }
  schema
}

fn system_prompt(profile_id: &str, ask_first: bool, host: &[String]) -> String {
  let secrets: Vec<String> = crate::profile_secrets::list(profile_id)
    .unwrap_or_default()
    .into_iter()
    .map(|secret| secret.name)
    .collect();
  let mut prompt = String::from(
    "You are a browser agent working in one browser profile for a person. \
Do the task with the tools, one small step at a time, and check the page after each action.\n\
- Read the page with get_interactive_elements (numbered controls) or get_page_content (text); act with click_by_index or type_by_index on those numbers, or with click_locator/type_locator by role and name.\n\
- Never invent page content. If something is not on the page, say so.\n\
- When you are done, call finish with a short answer in Markdown. If the task cannot be done, call finish and say why.\n",
  );
  if ask_first {
    prompt.push_str(
      "- Before anything that cannot be undone (submitting a form, buying, sending a message, deleting, changing account settings), call ask_person and wait.\n",
    );
  }
  if !secrets.is_empty() {
    prompt.push_str(&format!(
      "- To type a stored secret, write {{{{secrets.NAME}}}} in the text; the app fills it in and you never see it. Stored secrets: {}.\n",
      secrets.join(", ")
    ));
  }
  if !host.is_empty() {
    prompt.push_str(
      "- call_app reaches the Deiden app itself (profiles, routines, credits). A change you propose waits for the person's OK.\n",
    );
  }
  prompt
}

/// Whether this browser should get the local engine: a model is set up.
pub fn wanted() -> bool {
  llm::is_configured()
}

#[cfg(test)]
mod tests {
  use super::*;
  use std::collections::BTreeMap;

  #[test]
  fn secrets_are_filled_in_and_a_missing_one_is_named() {
    let values = BTreeMap::from([("password".to_string(), "hunter2".to_string())]);
    assert_eq!(
      fill_from(&values, "{{secrets.password}}!").unwrap(),
      "hunter2!"
    );
    assert_eq!(fill_from(&values, "plain").unwrap(), "plain");
    assert_eq!(
      fill_from(&values, "a {{secrets.pin}} b").unwrap_err(),
      "pin"
    );
    assert_eq!(
      fill_from(&values, "{{secrets.open").unwrap(),
      "{{secrets.open"
    );
  }

  #[test]
  fn the_model_never_sees_profile_id_and_gets_the_engine_tools() {
    let specs = tool_specs(&["profiles.list".to_string()]);
    let names: Vec<&str> = specs.iter().map(|s| s.name.as_str()).collect();
    for name in BROWSER_TOOLS {
      assert!(names.contains(&name), "{name} is missing");
    }
    for name in ["finish", "ask_person", "call_app"] {
      assert!(names.contains(&name), "{name} is missing");
    }
    for spec in &specs {
      assert!(
        spec.parameters.pointer("/properties/profile_id").is_none(),
        "{}",
        spec.name
      );
      let required = spec.parameters.get("required").and_then(Value::as_array);
      assert!(
        !required.is_some_and(|r| r.iter().any(|n| n == "profile_id")),
        "{}",
        spec.name
      );
    }
    assert!(!tool_specs(&[]).iter().any(|s| s.name == "call_app"));
  }

  #[test]
  fn step_lines_name_the_target_but_never_typed_text() {
    let call = ToolCall {
      id: "1".into(),
      name: "type_locator".into(),
      arguments: json!({ "locator": { "role": "textField", "name": "Email" }, "text": "me@example.com" }),
    };
    let line = describe(&call);
    assert_eq!(line, "type_locator Email");
    assert!(!line.contains("example.com"));
  }

  fn scripted_model(server: &wiremock::MockServer) -> ChatModel {
    ChatModel::OpenAiCompatible(llm::OpenAiClient {
      base_url: format!("{}/v1", server.uri()),
      model: "m".into(),
      api_key: None,
    })
  }

  fn tool_reply(name: &str, arguments: Value) -> wiremock::ResponseTemplate {
    wiremock::ResponseTemplate::new(200).set_body_json(json!({
      "choices": [{ "message": { "content": "", "tool_calls": [
        { "id": format!("c-{name}"), "type": "function",
          "function": { "name": name, "arguments": arguments.to_string() } }
      ] } }],
      "usage": { "prompt_tokens": 1500, "completion_tokens": 20 }
    }))
  }

  #[tokio::test]
  async fn a_task_asks_waits_for_the_answer_and_finishes_with_the_models_answer() {
    use wiremock::{matchers::method, Mock, MockServer};
    let server = MockServer::start().await;
    Mock::given(method("POST"))
      .respond_with(tool_reply("ask_person", json!({ "question": "Submit?" })))
      .up_to_n_times(1)
      .mount(&server)
      .await;
    Mock::given(method("POST"))
      .respond_with(tool_reply("finish", json!({ "result": "**Done**" })))
      .mount(&server)
      .await;

    let events: Arc<Mutex<Vec<(String, Value)>>> = Arc::default();
    let seen = events.clone();
    let (tx, rx) = mpsc::unbounded_channel();
    let answer = tx.clone();
    let sink: Sink = Arc::new(move |_profile: &str, method: &str, params: &Value| {
      seen
        .lock()
        .unwrap()
        .push((method.to_string(), params.clone()));
      if method == "Wayfern.agentApproval" {
        let _ = answer.send(Control::Answer(true));
      }
    });
    let histories: Histories = Arc::default();
    let task = Task {
      profile_id: "p1".into(),
      task_id: "t1".into(),
      model: scripted_model(&server),
      host: Vec::new(),
      ask_first: true,
      max_credits: None,
      control: rx,
      histories: histories.clone(),
      host_waits: Arc::default(),
      sink,
    };
    task
      .run(Start::Fresh {
        prompt: "Submit the form".into(),
        start_url: None,
      })
      .await;
    drop(tx);

    let events = events.lock().unwrap();
    let methods: Vec<&str> = events.iter().map(|(m, _)| m.as_str()).collect();
    assert_eq!(
      methods,
      vec![
        "Wayfern.agentCredits",
        "Wayfern.agentApproval",
        "Wayfern.agentCredits",
        "Wayfern.agentFinished"
      ]
    );
    let (_, finished) = events.last().unwrap();
    assert_eq!(finished["status"], "done");
    assert_eq!(finished["result"], "**Done**");
    assert_eq!(finished["taskId"], "t1");
    // 2 x 1520 tokens = 4 credits.
    assert_eq!(finished["creditsUsed"], 4);
    // The history is kept for a follow-up, the approval answered in it.
    let history = histories.lock().unwrap();
    let kept = history.get("t1").unwrap();
    assert!(kept.iter().any(|m| m.content.contains("approved")));
  }

  #[tokio::test]
  async fn a_budget_ends_the_task_and_a_stop_is_obeyed() {
    use wiremock::{matchers::method, Mock, MockServer};
    let server = MockServer::start().await;
    Mock::given(method("POST"))
      .respond_with(tool_reply("no_such_tool", json!({})))
      .mount(&server)
      .await;
    let events: Arc<Mutex<Vec<(String, Value)>>> = Arc::default();
    let seen = events.clone();
    let sink: Sink = Arc::new(move |_p: &str, method: &str, params: &Value| {
      seen
        .lock()
        .unwrap()
        .push((method.to_string(), params.clone()));
    });
    let (_tx, rx) = mpsc::unbounded_channel();
    let task = Task {
      profile_id: "p1".into(),
      task_id: "t2".into(),
      model: scripted_model(&server),
      host: Vec::new(),
      ask_first: false,
      max_credits: Some(3),
      control: rx,
      histories: Arc::default(),
      host_waits: Arc::default(),
      sink: sink.clone(),
    };
    task
      .run(Start::Fresh {
        prompt: "Loop".into(),
        start_url: None,
      })
      .await;
    let last = events.lock().unwrap().last().cloned().unwrap();
    assert_eq!(last.1["status"], "budget");

    events.lock().unwrap().clear();
    let (tx, rx) = mpsc::unbounded_channel();
    tx.send(Control::Stop).unwrap();
    let task = Task {
      profile_id: "p1".into(),
      task_id: "t3".into(),
      model: scripted_model(&server),
      host: Vec::new(),
      ask_first: false,
      max_credits: None,
      control: rx,
      histories: Arc::default(),
      host_waits: Arc::default(),
      sink,
    };
    task
      .run(Start::Fresh {
        prompt: "Stop me".into(),
        start_url: None,
      })
      .await;
    let last = events.lock().unwrap().last().cloned().unwrap();
    assert_eq!(last.1["status"], "stopped");
  }

  #[test]
  fn long_results_are_cut_with_a_note() {
    let long = "x".repeat(MAX_TOOL_RESULT_CHARS + 10);
    let cut = clip(&long);
    assert!(cut.ends_with("may be]"));
    assert!(cut.chars().count() < long.chars().count() + 80);
  }
}
