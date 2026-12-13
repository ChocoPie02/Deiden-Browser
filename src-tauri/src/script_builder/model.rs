//! The data model of a script: a directed graph of nodes joined by edges.
//!
//! The shape is what is stored in `<data_dir>/scripts/<id>.json`, what the MCP
//! `scripts` toolset reads and writes, and what the visual editor draws, so a
//! field renamed here is a stored-format change: bump `SCHEMA_VERSION` and
//! keep reading the old name with `#[serde(alias)]`.

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// The stored-format version this build writes.
pub const SCHEMA_VERSION: u32 = 2;

/// Handle names an edge may leave a node by.
pub mod handle {
  pub const NEXT: &str = "next";
  pub const ERROR: &str = "error";
  pub const TRUE: &str = "true";
  pub const FALSE: &str = "false";
  pub const LOOP_BODY: &str = "loop_body";
  pub const LOOP_DONE: &str = "loop_done";
  pub const TRY: &str = "try";
  pub const CATCH: &str = "catch";
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ScriptGraph {
  pub id: String,
  #[serde(default = "default_schema_version")]
  pub schema_version: u32,
  pub name: String,
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub description: Option<String>,
  #[serde(default)]
  pub tags: Vec<String>,
  /// Parameters a run supplies: plain variables, per-profile secrets, dataset
  /// columns. Declared up front so a caller (and the AI) knows what a script
  /// needs without reading every node.
  #[serde(default)]
  pub inputs: Vec<ScriptInputParam>,
  pub nodes: Vec<ScriptNode>,
  #[serde(default)]
  pub edges: Vec<ScriptEdge>,
  #[serde(default)]
  pub defaults: ExecutionDefaults,
  #[serde(default)]
  pub created_at: u64,
  #[serde(default)]
  pub updated_at: u64,
}

fn default_schema_version() -> u32 {
  SCHEMA_VERSION
}

impl ScriptGraph {
  /// An empty script holding only its `Start` node.
  pub fn new(name: impl Into<String>) -> Self {
    let now = now_secs();
    Self {
      id: uuid::Uuid::new_v4().to_string(),
      schema_version: SCHEMA_VERSION,
      name: name.into(),
      description: None,
      tags: Vec::new(),
      inputs: Vec::new(),
      nodes: vec![ScriptNode::new("start", NodeKind::Start)],
      edges: Vec::new(),
      defaults: ExecutionDefaults::default(),
      created_at: now,
      updated_at: now,
    }
  }

  pub fn node(&self, id: &str) -> Option<&ScriptNode> {
    self.nodes.iter().find(|node| node.id == id)
  }

  /// The edges that leave `node_id`, in stored order.
  pub fn edges_from<'a>(&'a self, node_id: &'a str) -> impl Iterator<Item = &'a ScriptEdge> + 'a {
    self.edges.iter().filter(move |edge| edge.source == node_id)
  }

  /// Where `node_id` goes on `handle`, if anywhere.
  pub fn target_of<'a>(&'a self, node_id: &'a str, handle: &str) -> Option<&'a str> {
    self
      .edges_from(node_id)
      .find(|edge| edge.handle() == handle)
      .map(|edge| edge.target.as_str())
  }
}

pub fn now_secs() -> u64 {
  std::time::SystemTime::now()
    .duration_since(std::time::UNIX_EPOCH)
    .map(|d| d.as_secs())
    .unwrap_or(0)
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ScriptInputParam {
  pub key: String,
  pub kind: InputKind,
  #[serde(default)]
  pub required: bool,
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub description: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum InputKind {
  /// `{{vars.<key>}}`: a value the caller passes in, visible in traces.
  Var,
  /// `{{secrets.<key>}}`: a per-profile sealed secret. Only its name is ever
  /// shown; the value is resolved at the moment of use and redacted.
  Secret,
  /// `{{row.<key>}}`: a column of the dataset bound to each profile in a batch.
  Row,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(from = "StoredNode")]
pub struct ScriptNode {
  pub id: String,
  #[serde(flatten)]
  pub kind: NodeKind,
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub label: Option<String>,
  #[serde(default)]
  pub position: NodePosition,
  /// A disabled node is passed through: the run follows its `next` edge
  /// without acting.
  #[serde(default)]
  pub disabled: bool,
  /// On failure, follow `next` instead of stopping when there is no `error`
  /// edge.
  #[serde(default)]
  pub continue_on_error: bool,
  /// Overrides `ExecutionDefaults::node_timeout_ms` for this node.
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub timeout_ms: Option<u64>,
}

/// A node as read. Schema 1 named a `totp_code` node's 2FA key `label`, the
/// same key as the node's own label, so the node took it: such a node's
/// label is its key.
#[derive(Deserialize)]
struct StoredNode {
  id: String,
  #[serde(flatten)]
  kind: NodeKind,
  #[serde(default)]
  label: Option<String>,
  #[serde(default)]
  position: NodePosition,
  #[serde(default)]
  disabled: bool,
  #[serde(default)]
  continue_on_error: bool,
  #[serde(default)]
  timeout_ms: Option<u64>,
}

impl From<StoredNode> for ScriptNode {
  fn from(stored: StoredNode) -> Self {
    let mut kind = stored.kind;
    let mut label = stored.label;
    if let NodeKind::TotpCode { key, .. } = &mut kind {
      if key.is_empty() {
        if let Some(old) = label.take() {
          *key = old;
        }
      }
    }
    Self {
      id: stored.id,
      kind,
      label,
      position: stored.position,
      disabled: stored.disabled,
      continue_on_error: stored.continue_on_error,
      timeout_ms: stored.timeout_ms,
    }
  }
}

impl ScriptNode {
  pub fn new(id: impl Into<String>, kind: NodeKind) -> Self {
    Self {
      id: id.into(),
      kind,
      label: None,
      position: NodePosition::default(),
      disabled: false,
      continue_on_error: false,
      timeout_ms: None,
    }
  }
}

#[derive(Debug, Clone, Copy, PartialEq, Default, Serialize, Deserialize)]
pub struct NodePosition {
  pub x: f64,
  pub y: f64,
}

/// What a node does. Stored flattened into the node as `"type": "<kind>"` plus
/// the kind's own fields.
///
/// Control nodes open a branch whose path ends where its last node has no
/// edge to follow: the end of a `loop_body` path runs the loop again, the end
/// of a `try` or `catch` path goes on by the `try_catch` node's `next`.
///
/// Data nodes (`set_var`, `extract`, `totp_code`) store a value under
/// `{{vars.<into>}}` for the rest of the run; it replaces an input of the same
/// name.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum NodeKind {
  /// The single entry point of a script.
  Start,
  Navigate {
    url: String,
    #[serde(default)]
    wait_until: WaitUntil,
  },
  Click {
    target: TargetSpec,
  },
  Type {
    target: TargetSpec,
    /// May hold template tokens such as `{{secrets.password}}`.
    text: String,
    /// Replace what the field holds (default) instead of appending.
    #[serde(default = "yes")]
    clear_first: bool,
  },
  WaitFor {
    condition: WaitCondition,
  },
  /// Pause for a random time in `[min_ms, max_ms]`.
  Sleep {
    min_ms: u64,
    max_ms: u64,
  },
  /// Follow `true` or `false` by what the condition finds.
  IfElse {
    condition: Condition,
  },
  /// Run the `loop_body` path once per iteration, then follow `loop_done`.
  /// `{{loop.index}}` (from 0) and `{{loop.item}}` name the innermost
  /// loop's current iteration.
  Loop {
    over: LoopOver,
  },
  /// Run the `try` path; when a node on it fails and nothing handles the
  /// failure, run the `catch` path instead. Either way go on by `next`.
  TryCatch,
  /// Store a value in `{{vars.<name>}}`.
  SetVar {
    name: String,
    value: VarValue,
  },
  /// Read something from the page into `{{vars.<into>}}`.
  Extract {
    /// The element to read; absent for `url` (the page's) and `title`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    target: Option<TargetSpec>,
    source: ExtractSource,
    /// The attribute to read when `source` is `attribute`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    attribute: Option<String>,
    into: String,
    /// Mask the value wherever the run reports, as a secret is.
    #[serde(default)]
    sensitive: bool,
  },
  /// Press one key in the focused element, with modifiers held.
  PressKey {
    key: String,
    #[serde(default)]
    modifiers: Vec<KeyModifier>,
  },
  /// Scroll the page with the mouse wheel.
  Scroll {
    #[serde(default)]
    direction: ScrollDirection,
    /// How far, in viewports.
    #[serde(default = "one_page")]
    pages: f64,
  },
  /// Capture the page for the run's trace.
  Screenshot {
    #[serde(default)]
    full_page: bool,
  },
  /// Press and hold an element with a human hand's small movements.
  Hold {
    target: TargetSpec,
    #[serde(default = "default_hold_ms")]
    duration_ms: u64,
  },
  /// Store the current code of the profile's 2FA key whose label is `key`
  /// in `{{vars.<into>}}`, masked like a secret.
  TotpCode {
    #[serde(default)]
    key: String,
    into: String,
  },
  /// Run another stored script on the same page, then go on by `next`; its
  /// failure is this node's. `vars` (values may hold tokens) are its
  /// `{{vars.*}}`; its own stored values stay in it.
  SubFlow {
    script_id: String,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    vars: BTreeMap<String, String>,
  },
}

/// How deep `sub_flow` nodes nest, the top script not counted.
pub const MAX_SUB_FLOW_DEPTH: u32 = 8;

fn one_page() -> f64 {
  1.0
}

fn default_hold_ms() -> u64 {
  3_000
}

pub const HOLD_MS: std::ops::RangeInclusive<u64> = 100..=30_000;
pub const SCROLL_PAGES: std::ops::RangeInclusive<f64> = 0.1..=10.0;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum VarValue {
  /// The text, tokens resolved.
  Text { text: String },
  /// A whole number in `[min, max]`.
  RandomInt { min: i64, max: i64 },
  /// One of the lines, at random, tokens resolved.
  RandomLine { lines: Vec<String> },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ExtractSource {
  /// The element's visible text.
  Text,
  /// A form field's value.
  Value,
  Attribute,
  /// The element's link, or without a target the page's URL.
  Url,
  /// The page's title.
  Title,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum KeyModifier {
  Alt,
  Ctrl,
  Meta,
  Shift,
}

impl KeyModifier {
  pub fn name(self) -> &'static str {
    match self {
      KeyModifier::Alt => "alt",
      KeyModifier::Ctrl => "ctrl",
      KeyModifier::Meta => "meta",
      KeyModifier::Shift => "shift",
    }
  }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ScrollDirection {
  #[default]
  Down,
  Up,
  Left,
  Right,
}

impl ScrollDirection {
  pub fn name(self) -> &'static str {
    match self {
      ScrollDirection::Down => "down",
      ScrollDirection::Up => "up",
      ScrollDirection::Left => "left",
      ScrollDirection::Right => "right",
    }
  }
}

/// Whether `name` can follow `vars.` in a token: letters, digits and `_`,
/// not starting with a digit.
pub fn is_var_name(name: &str) -> bool {
  let mut chars = name.chars();
  chars
    .next()
    .is_some_and(|first| first.is_ascii_alphabetic() || first == '_')
    && chars.all(|c| c.is_ascii_alphanumeric() || c == '_')
}

fn yes() -> bool {
  true
}

impl NodeKind {
  /// The stored `type` tag, for messages.
  pub fn name(&self) -> &'static str {
    match self {
      NodeKind::Start => "start",
      NodeKind::Navigate { .. } => "navigate",
      NodeKind::Click { .. } => "click",
      NodeKind::Type { .. } => "type",
      NodeKind::WaitFor { .. } => "wait_for",
      NodeKind::Sleep { .. } => "sleep",
      NodeKind::IfElse { .. } => "if_else",
      NodeKind::Loop { .. } => "loop",
      NodeKind::TryCatch => "try_catch",
      NodeKind::SetVar { .. } => "set_var",
      NodeKind::Extract { .. } => "extract",
      NodeKind::PressKey { .. } => "press_key",
      NodeKind::Scroll { .. } => "scroll",
      NodeKind::Screenshot { .. } => "screenshot",
      NodeKind::Hold { .. } => "hold",
      NodeKind::TotpCode { .. } => "totp_code",
      NodeKind::SubFlow { .. } => "sub_flow",
    }
  }

  /// The handles an edge may leave this kind of node by.
  pub fn handles(&self) -> &'static [&'static str] {
    match self {
      NodeKind::Start | NodeKind::Sleep { .. } => &[handle::NEXT],
      NodeKind::Navigate { .. }
      | NodeKind::Click { .. }
      | NodeKind::Type { .. }
      | NodeKind::WaitFor { .. }
      | NodeKind::SetVar { .. }
      | NodeKind::Extract { .. }
      | NodeKind::PressKey { .. }
      | NodeKind::Scroll { .. }
      | NodeKind::Screenshot { .. }
      | NodeKind::Hold { .. }
      | NodeKind::TotpCode { .. }
      | NodeKind::SubFlow { .. } => &[handle::NEXT, handle::ERROR],
      NodeKind::IfElse { .. } => &[handle::TRUE, handle::FALSE, handle::ERROR],
      NodeKind::Loop { .. } => &[handle::LOOP_BODY, handle::LOOP_DONE, handle::ERROR],
      NodeKind::TryCatch => &[handle::TRY, handle::CATCH, handle::NEXT],
    }
  }

  /// The handle a run leaves by when the node is disabled, or failed with
  /// `continue_on_error`: past the node without its work.
  pub fn skip_handle(&self) -> &'static str {
    match self {
      NodeKind::IfElse { .. } => handle::FALSE,
      NodeKind::Loop { .. } => handle::LOOP_DONE,
      _ => handle::NEXT,
    }
  }
}

/// The most iterations one `loop` node runs each time it is entered.
pub const MAX_LOOP_ITERATIONS: u32 = 10_000;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "mode", rename_all = "snake_case")]
pub enum LoopOver {
  /// `times` iterations.
  Count { times: u32 },
  /// One iteration per item; each item may hold tokens.
  ForEach { items: Vec<String> },
  /// Iterate while the condition holds, at most `max_iterations` times.
  While {
    condition: Condition,
    max_iterations: u32,
  },
}

/// A test on the page or on values, for `if_else` and `while` loops.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Condition {
  #[serde(flatten)]
  pub test: ConditionTest,
  /// Holds when the test does not.
  #[serde(default)]
  pub negate: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ConditionTest {
  /// The target names an element on the page now.
  Element { target: TargetSpec },
  /// The page shows this text now.
  Text { text: String },
  /// The page's URL holds this text (may hold tokens).
  UrlContains { value: String },
  /// Compare two texts after their tokens are resolved.
  Compare {
    left: String,
    op: CompareOp,
    right: String,
  },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CompareOp {
  Equals,
  NotEquals,
  Contains,
  /// `right` is a regular expression `left` must match.
  Matches,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WaitUntil {
  /// The document has been parsed.
  #[default]
  DomContentLoaded,
  /// The `load` event has fired.
  Load,
}

/// How a node names an element: a semantic locator (preferred, it survives
/// markup changes) or a CSS selector. Exactly one of the two.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct TargetSpec {
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub locator: Option<Locator>,
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub selector: Option<String>,
}

impl TargetSpec {
  pub fn selector(css: impl Into<String>) -> Self {
    Self {
      locator: None,
      selector: Some(css.into()),
    }
  }

  pub fn locator(locator: Locator) -> Self {
    Self {
      locator: Some(locator),
      selector: None,
    }
  }

  /// A short, secret-free description for traces and messages.
  pub fn describe(&self) -> String {
    match (&self.locator, &self.selector) {
      (Some(locator), _) => locator.describe(),
      (None, Some(css)) => format!("css {css:?}"),
      (None, None) => "nothing".to_string(),
    }
  }
}

/// The same fields as the MCP tools' `locator` argument (`click_locator`,
/// `type_locator`), so a node maps onto those tools one to one.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Locator {
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub role: Option<String>,
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub name: Option<String>,
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub name_contains: Option<String>,
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub text: Option<String>,
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub text_contains: Option<String>,
  #[serde(default, skip_serializing_if = "Vec::is_empty")]
  pub attributes: Vec<LocatorAttribute>,
}

impl Locator {
  pub fn is_empty(&self) -> bool {
    self.role.is_none()
      && self.name.is_none()
      && self.name_contains.is_none()
      && self.text.is_none()
      && self.text_contains.is_none()
      && self.attributes.is_empty()
  }

  pub fn describe(&self) -> String {
    let mut parts = Vec::new();
    if let Some(role) = &self.role {
      parts.push(format!("role={role}"));
    }
    if let Some(name) = &self.name {
      parts.push(format!("name={name:?}"));
    }
    if let Some(name) = &self.name_contains {
      parts.push(format!("name~{name:?}"));
    }
    if let Some(text) = &self.text {
      parts.push(format!("text={text:?}"));
    }
    if let Some(text) = &self.text_contains {
      parts.push(format!("text~{text:?}"));
    }
    for attribute in &self.attributes {
      parts.push(format!("[{}={:?}]", attribute.name, attribute.value));
    }
    parts.join(" ")
  }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LocatorAttribute {
  pub name: String,
  pub value: String,
}

/// What a `wait_for` node waits for. Mirrors the MCP `wait_for` tool.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct WaitCondition {
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub text: Option<String>,
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub selector: Option<String>,
  /// Wait for the text or element to go away instead.
  #[serde(default)]
  pub gone: bool,
}

/// One directed edge: leave `source` by `source_handle`, go to `target`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ScriptEdge {
  pub id: String,
  pub source: String,
  /// `next` when absent.
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub source_handle: Option<String>,
  pub target: String,
}

impl ScriptEdge {
  pub fn new(
    id: impl Into<String>,
    source: impl Into<String>,
    source_handle: Option<&str>,
    target: impl Into<String>,
  ) -> Self {
    Self {
      id: id.into(),
      source: source.into(),
      source_handle: source_handle.map(str::to_string),
      target: target.into(),
    }
  }

  pub fn handle(&self) -> &str {
    self.source_handle.as_deref().unwrap_or(handle::NEXT)
  }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ExecutionDefaults {
  /// How long one node may take before it fails with a timeout.
  #[serde(default = "default_node_timeout_ms")]
  pub node_timeout_ms: u64,
  /// The most nodes one run executes, a guard against a graph that never ends.
  #[serde(default = "default_max_steps")]
  pub max_steps: u32,
  /// Type with human key timing (default) instead of pasting.
  #[serde(default = "yes")]
  pub humanize_typing: bool,
}

pub const DEFAULT_NODE_TIMEOUT_MS: u64 = 30_000;
pub const DEFAULT_MAX_STEPS: u32 = 2_000;

fn default_node_timeout_ms() -> u64 {
  DEFAULT_NODE_TIMEOUT_MS
}

fn default_max_steps() -> u32 {
  DEFAULT_MAX_STEPS
}

impl Default for ExecutionDefaults {
  fn default() -> Self {
    Self {
      node_timeout_ms: DEFAULT_NODE_TIMEOUT_MS,
      max_steps: DEFAULT_MAX_STEPS,
      humanize_typing: true,
    }
  }
}

#[cfg(test)]
mod tests {
  use super::*;

  pub(crate) fn login_script() -> ScriptGraph {
    let mut graph = ScriptGraph::new("login");
    graph.inputs.push(ScriptInputParam {
      key: "password".to_string(),
      kind: InputKind::Secret,
      required: true,
      description: None,
    });
    graph.nodes.extend([
      ScriptNode::new(
        "open",
        NodeKind::Navigate {
          url: "https://example.com/login".to_string(),
          wait_until: WaitUntil::Load,
        },
      ),
      ScriptNode::new(
        "pw",
        NodeKind::Type {
          target: TargetSpec::locator(Locator {
            role: Some("textField".to_string()),
            name: Some("Password".to_string()),
            ..Locator::default()
          }),
          text: "{{secrets.password}}".to_string(),
          clear_first: true,
        },
      ),
    ]);
    graph.edges.extend([
      ScriptEdge::new("e1", "start", None, "open"),
      ScriptEdge::new("e2", "open", Some("next"), "pw"),
    ]);
    graph
  }

  #[test]
  fn a_graph_round_trips_through_json() {
    let graph = login_script();
    let json = serde_json::to_string(&graph).unwrap();
    let back: ScriptGraph = serde_json::from_str(&json).unwrap();
    assert_eq!(graph, back);
  }

  #[test]
  fn a_node_is_stored_flat_with_its_type_tag() {
    let graph = login_script();
    let value = serde_json::to_value(&graph).unwrap();
    let pw = &value["nodes"][2];
    assert_eq!(pw["type"], "type");
    assert_eq!(pw["id"], "pw");
    assert_eq!(pw["text"], "{{secrets.password}}");
    assert_eq!(pw["target"]["locator"]["role"], "textField");
    assert_eq!(value["schema_version"], SCHEMA_VERSION);
  }

  #[test]
  fn a_minimal_stored_script_fills_its_defaults() {
    let json = r#"{
      "id": "s1",
      "name": "minimal",
      "nodes": [
        { "id": "start", "type": "start" },
        { "id": "nap", "type": "sleep", "min_ms": 10, "max_ms": 20 }
      ],
      "edges": [{ "id": "e", "source": "start", "target": "nap" }]
    }"#;
    let graph: ScriptGraph = serde_json::from_str(json).unwrap();
    assert_eq!(graph.schema_version, SCHEMA_VERSION);
    assert_eq!(graph.defaults, ExecutionDefaults::default());
    assert_eq!(graph.target_of("start", handle::NEXT), Some("nap"));
    assert!(!graph.nodes[1].disabled);
  }

  #[test]
  fn a_type_node_clears_the_field_unless_told_not_to() {
    let node: ScriptNode = serde_json::from_str(
      r##"{ "id": "t", "type": "type", "target": { "selector": "#q" }, "text": "x" }"##,
    )
    .unwrap();
    assert!(matches!(
      node.kind,
      NodeKind::Type {
        clear_first: true,
        ..
      }
    ));
  }

  #[test]
  fn the_locator_uses_the_mcp_tools_field_names() {
    let target = TargetSpec::locator(Locator {
      name_contains: Some("Sign".to_string()),
      text_contains: Some("in".to_string()),
      ..Locator::default()
    });
    let value = serde_json::to_value(&target).unwrap();
    assert_eq!(value["locator"]["nameContains"], "Sign");
    assert_eq!(value["locator"]["textContains"], "in");
  }

  #[test]
  fn an_unknown_node_type_is_refused() {
    let result: Result<ScriptNode, _> =
      serde_json::from_str(r#"{ "id": "x", "type": "teleport" }"#);
    assert!(result.is_err());
  }

  #[test]
  fn control_nodes_are_stored_flat_too() {
    let json = r##"[
      { "id": "if", "type": "if_else", "condition": { "kind": "element", "target": { "selector": "#x" }, "negate": true } },
      { "id": "cmp", "type": "if_else", "condition": { "kind": "compare", "left": "{{vars.a}}", "op": "matches", "right": "^b" } },
      { "id": "n", "type": "loop", "over": { "mode": "count", "times": 3 } },
      { "id": "each", "type": "loop", "over": { "mode": "for_each", "items": ["a", "b"] } },
      { "id": "w", "type": "loop", "over": { "mode": "while", "condition": { "kind": "url_contains", "value": "/feed" }, "max_iterations": 5 } },
      { "id": "t", "type": "try_catch" }
    ]"##;
    let nodes: Vec<ScriptNode> = serde_json::from_str(json).unwrap();
    assert!(matches!(
      &nodes[0].kind,
      NodeKind::IfElse { condition } if condition.negate
    ));
    assert!(matches!(
      &nodes[4].kind,
      NodeKind::Loop {
        over: LoopOver::While {
          max_iterations: 5,
          ..
        }
      }
    ));
    assert_eq!(nodes[5].kind, NodeKind::TryCatch);
    let back: Vec<ScriptNode> =
      serde_json::from_value(serde_json::to_value(&nodes).unwrap()).unwrap();
    assert_eq!(nodes, back);
    assert_eq!(
      nodes[2].kind.handles(),
      &["loop_body", "loop_done", "error"]
    );
  }

  #[test]
  fn data_nodes_fill_their_defaults() {
    let json = r##"[
      { "id": "s", "type": "scroll" },
      { "id": "h", "type": "hold", "target": { "selector": "#h" } },
      { "id": "k", "type": "press_key", "key": "Enter" },
      { "id": "v", "type": "set_var", "name": "n", "value": { "kind": "random_int", "min": 1, "max": 3 } },
      { "id": "x", "type": "extract", "source": "url", "into": "here" }
    ]"##;
    let nodes: Vec<ScriptNode> = serde_json::from_str(json).unwrap();
    assert_eq!(
      nodes[0].kind,
      NodeKind::Scroll {
        direction: ScrollDirection::Down,
        pages: 1.0
      }
    );
    assert!(matches!(
      nodes[1].kind,
      NodeKind::Hold {
        duration_ms: 3_000,
        ..
      }
    ));
    assert!(matches!(&nodes[2].kind, NodeKind::PressKey { modifiers, .. } if modifiers.is_empty()));
    assert!(matches!(
      &nodes[4].kind,
      NodeKind::Extract {
        target: None,
        sensitive: false,
        ..
      }
    ));
    let back: Vec<ScriptNode> =
      serde_json::from_value(serde_json::to_value(&nodes).unwrap()).unwrap();
    assert_eq!(nodes, back);
    assert!(is_var_name("_a1") && !is_var_name("a-b") && !is_var_name(""));
  }

  #[test]
  fn a_totp_code_node_keeps_its_key_and_its_label() {
    let mut node = ScriptNode::new(
      "otp",
      NodeKind::TotpCode {
        key: "GitHub".into(),
        into: "code".into(),
      },
    );
    node.label = Some("Read the code".into());
    let back: ScriptNode = serde_json::from_value(serde_json::to_value(&node).unwrap()).unwrap();
    assert_eq!(back, node);
  }

  #[test]
  fn a_schema_1_totp_code_node_reads_its_key_from_label() {
    let node: ScriptNode = serde_json::from_str(
      r#"{ "id": "otp", "type": "totp_code", "label": "GitHub", "into": "code" }"#,
    )
    .unwrap();
    assert_eq!(
      node.kind,
      NodeKind::TotpCode {
        key: "GitHub".into(),
        into: "code".into(),
      }
    );
    assert_eq!(node.label, None);
  }
}
