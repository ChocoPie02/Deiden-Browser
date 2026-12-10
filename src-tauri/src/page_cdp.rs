//! Typed requests and results of the agent's page tools (perception,
//! locators, structured extraction, the element picker), a CDP page session
//! that sends them, and a mouse pointer driven with standard input events
//! ([`vellum`]).
//!
//! Everything here speaks to a PAGE session. A locally launched browser is
//! reached on its page socket, and a relayed one is attached flat to a page by
//! [`crate::cdp_target`].

use crate::cdp_target::{self, CdpError, CdpTarget, PooledConnection};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::time::Duration;
use utoipa::ToSchema;

/// How long an ordinary command may wait for its reply.
///
/// The perception, extraction and typing commands carry their own budgets and
/// wait longer; this covers the rest, and matches the connection layer's own
/// ceiling so a hung browser is reported rather than waited on.
const COMMAND_TIMEOUT: Duration = Duration::from_secs(60);

/// Default total byte cap for one perception call, across cursor pages.
pub const DEFAULT_PERCEPTION_BYTE_CAP: u64 = 1024 * 1024;

/// The largest total a caller may ask a perception call for.
///
/// Sits under the largest result frame the bridge will carry, with room for the
/// pretty-printed JSON envelope the tool result travels in, so a result that
/// fits here is a result that can actually be delivered.
pub const MAX_PERCEPTION_BYTE_CAP: u64 = 4 * 1024 * 1024;

/// The smallest byte cap the browser accepts for one page.
const MIN_PERCEPTION_BYTE_CAP: u64 = 1024;

/// How a tool call was answered.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "lowercase")]
pub enum Engine {
  /// Real input events (`Input.dispatch*`) on the element found.
  Input,
  /// A script in the page, over its DOM.
  Page,
}

impl Engine {
  fn page() -> Self {
    Self::Page
  }
}

/// What went wrong with a page command, beyond the transport.
///
/// The locator failures are deliberately their own variants: the browser
/// encodes the candidates in its error message, and a caller that only sees
/// "CDP error" cannot show a user what was matched.
#[derive(Debug)]
pub enum PageError {
  /// The connection layer failed, or the browser answered with an error
  /// object this module does not interpret further.
  Cdp(CdpError),
  /// Nobody picked an element before the deadline.
  PickerTimedOut { timeout_ms: u64 },
  /// The picker ended without a pick: "escape", "stopped" or "navigated".
  PickerCancelled { reason: String },
  /// The node has no box on screen to act on.
  NotVisible(String),
  /// A reply did not have the shape the protocol documents.
  Malformed(String),
}

impl std::fmt::Display for PageError {
  fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
    match self {
      Self::Cdp(e) => write!(f, "{e}"),
      Self::PickerTimedOut { timeout_ms } => {
        write!(f, "no element was picked within {timeout_ms} ms")
      }
      Self::PickerCancelled { reason } => write!(f, "the element picker was cancelled ({reason})"),
      Self::NotVisible(m) => f.write_str(m),
      Self::Malformed(m) => write!(f, "unexpected reply from the browser: {m}"),
    }
  }
}

impl From<CdpError> for PageError {
  fn from(error: CdpError) -> Self {
    Self::Cdp(error)
  }
}

/// A refusal the browser's own gate produced, told apart from a real failure.
///
/// Every command this module sends can be refused by the browser for the same
/// two reasons `Runtime.evaluate` can: no paid plan, or too many calls too
/// fast. The messages are the browser's contract, and it keeps the two
/// deliberately distinct so a client can tell "not entitled" from
/// "entitled but too fast".
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BrowserRefusal {
  /// "Browser automation requires a paid Deiden Browser plan."
  PaymentRequired,
  /// "Automation rate limit exceeded (N requests/minute). Retry shortly."
  RateLimited,
  /// The browser could not confirm this account's plan and asks for a retry
  /// rather than denying.
  AuthorizationUnavailable,
}

/// The `message` of the CDP error object a [`CdpError::Protocol`] carries.
pub fn protocol_message(error: &CdpError) -> Option<String> {
  let CdpError::Protocol(raw) = error else {
    return None;
  };
  let parsed: Value = serde_json::from_str(raw).ok()?;
  parsed
    .get("message")
    .and_then(Value::as_str)
    .map(str::to_string)
}

/// The `code` of the CDP error object a [`CdpError::Protocol`] carries.
///
/// `-32602` is the browser refusing the parameters, which is the caller's
/// problem; `-32000` is the browser failing to do what it was asked.
pub fn protocol_code(error: &CdpError) -> Option<i64> {
  let CdpError::Protocol(raw) = error else {
    return None;
  };
  let parsed: Value = serde_json::from_str(raw).ok()?;
  parsed.get("code").and_then(Value::as_i64)
}

/// Whether `error` is the browser's gate saying no, and which no it said.
pub fn classify_refusal(error: &CdpError) -> Option<BrowserRefusal> {
  let message = protocol_message(error)?;
  if message.contains("requires a paid Deiden Browser plan") {
    Some(BrowserRefusal::PaymentRequired)
  } else if message.starts_with("Automation rate limit exceeded") {
    Some(BrowserRefusal::RateLimited)
  } else if message.contains("authorization service is temporarily unavailable") {
    Some(BrowserRefusal::AuthorizationUnavailable)
  } else {
    None
  }
}

// --- Locators ---------------------------------------------------------------

/// One `name=value` pair a locator requires, or a matched node carries.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct LocatorAttribute {
  pub name: String,
  pub value: String,
}

/// How a caller names an element without a selector.
///
/// Mirrors the locator shape the browser takes. Keys are the browser's own
/// (`nameContains`, `textContains`); the snake_case spellings are accepted on
/// input so a REST body written in this API's usual style still parses.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct LocatorDescription {
  /// AX role token, matched case- and separator-insensitively.
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub role: Option<String>,
  /// Computed accessible name, exact after whitespace collapse.
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub name: Option<String>,
  /// Substring form of `name`.
  #[serde(
    default,
    skip_serializing_if = "Option::is_none",
    alias = "name_contains"
  )]
  pub name_contains: Option<String>,
  /// Visible text content, from the live layout.
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub text: Option<String>,
  /// Substring form of `text`.
  #[serde(
    default,
    skip_serializing_if = "Option::is_none",
    alias = "text_contains"
  )]
  pub text_contains: Option<String>,
  /// Attribute pairs that must all match.
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub attributes: Option<Vec<LocatorAttribute>>,
}

impl LocatorDescription {
  /// A locator with nothing in it matches everything, which is never what a
  /// caller meant; refused here before the browser is asked.
  pub fn is_empty(&self) -> bool {
    self.role.is_none()
      && self.name.is_none()
      && self.name_contains.is_none()
      && self.text.is_none()
      && self.text_contains.is_none()
      && self.attributes.as_ref().is_none_or(Vec::is_empty)
  }
}

/// Where a matched node was when it was matched, in root-document viewport
/// CSS pixels.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, ToSchema)]
pub struct LocatorBounds {
  pub x: f64,
  pub y: f64,
  pub width: f64,
  pub height: f64,
}

/// Everything a caller needs about one matched node.
///
/// `value` is omitted, never blanked, for a control the page marked protected;
/// `backendNodeId` is absent only on the fallback engine, which has no DOM
/// agent behind it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct LocatorCandidate {
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub backend_node_id: Option<i64>,
  pub role: String,
  pub name: String,
  pub text: String,
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub value: Option<String>,
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub url: Option<String>,
  /// Per-profile deterministic identifier for the node's structural position.
  pub signature: String,
  #[serde(default)]
  pub attributes: Vec<LocatorAttribute>,
  pub bounds: LocatorBounds,
}

/// A locator resolved to exactly one node.
#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct LocatorResolution {
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub backend_node_id: Option<i64>,
  /// Always 1: present so a caller can assert it rather than infer it.
  pub match_count: u64,
  #[serde(rename = "match")]
  pub matched: LocatorCandidate,
  /// The canonical form of the locator that resolved.
  pub locator: LocatorDescription,
  #[serde(skip_deserializing, default = "Engine::page")]
  pub engine: Engine,
}

// --- Perception -------------------------------------------------------------

/// What a caller may ask a perception for.
///
/// Field names are this API's snake_case; the browser's camelCase spellings
/// are accepted too.
#[derive(Debug, Clone, Default, Deserialize, ToSchema)]
pub struct PerceptionRequest {
  /// Total byte cap. Default 1 MiB, ceiling 4 MiB.
  #[serde(default, alias = "maxBytes")]
  pub max_bytes: Option<u64>,
  /// Per-frame node ceiling, counted in document order. Default 100000; 0 for
  /// no limit. With `viewport_only` it bounds the nodes returned instead.
  #[serde(default, alias = "maxNodes")]
  pub max_nodes: Option<u64>,
  /// Include readable text. Default true.
  #[serde(default, alias = "includeText")]
  pub include_text: Option<bool>,
  /// Drop nodes outside the viewport. Default false.
  #[serde(default, alias = "viewportOnly")]
  pub viewport_only: Option<bool>,
  /// "reading" (default) or "visual".
  #[serde(default, alias = "textOrder")]
  pub text_order: Option<String>,
}

impl PerceptionRequest {
  /// The total byte cap this request asks for, within the allowed range.
  pub fn byte_cap(&self) -> u64 {
    self
      .max_bytes
      .unwrap_or(DEFAULT_PERCEPTION_BYTE_CAP)
      .clamp(MIN_PERCEPTION_BYTE_CAP, MAX_PERCEPTION_BYTE_CAP)
  }
}

/// One node of a perception snapshot.
#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct PerceptionNode {
  /// Short, stable, frame-qualified handle.
  pub id: String,
  pub frame_id: String,
  pub role: String,
  /// Root-document viewport coordinates in CSS pixels, unclipped: after a
  /// scroll, what is above the window has a negative `y`.
  pub x: f64,
  pub y: f64,
  pub width: f64,
  pub height: f64,
  pub in_viewport: bool,
  pub visible: bool,
  pub focused: bool,
  pub disabled: bool,
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub parent_id: Option<String>,
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub name: Option<String>,
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub text: Option<String>,
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub value: Option<String>,
  /// "true", "false" or "mixed"; absent for anything not checkable.
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub checked: Option<String>,
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub expanded: Option<bool>,
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub scrollable: Option<bool>,
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub scroll_container_id: Option<String>,
}

/// One frame of a perception snapshot.
#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct PerceptionFrame {
  pub frame_id: String,
  pub url: String,
  pub cross_origin: bool,
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub parent_frame_id: Option<String>,
}

/// How much a capture covered, and how much it cost.
#[derive(Debug, Clone, Default, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct PerceptionStats {
  /// Nodes in the whole snapshot, not on this page.
  pub total_nodes: u64,
  pub returned_nodes: u64,
  /// Serialized size of the nodes and text returned.
  pub bytes: u64,
  pub elapsed_ms: u64,
  pub frames_visited: u64,
  /// Frames whose renderer did not answer within the budget.
  pub frames_failed: u64,
  /// Frames whose renderer stopped at the node ceiling or its time, so their
  /// trees end there. An engine that does not count them reports 0.
  #[serde(default)]
  pub frames_truncated: u64,
}

/// A perception snapshot, or as much of one as the byte cap allowed.
///
/// When `truncated` is true a `cursor` follows: pass it back to continue from
/// where this call stopped.
#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct PerceptionPage {
  pub snapshot_id: String,
  pub nodes: Vec<PerceptionNode>,
  pub frames: Vec<PerceptionFrame>,
  /// Readable text for exactly the nodes returned.
  pub text: String,
  pub truncated: bool,
  pub stats: PerceptionStats,
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub cursor: Option<String>,
  #[serde(skip_deserializing, default = "Engine::page")]
  pub engine: Engine,
}

// --- Extraction -------------------------------------------------------------

/// One output column of a structured extraction.
#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct ExtractionField {
  /// The key this column appears under in each row's values.
  pub key: String,
  /// Evaluated inside each container; the first match wins.
  pub locator: LocatorDescription,
  /// "text", "attribute" or "link".
  pub source: String,
  /// Required when `source` is "attribute".
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub attribute: Option<String>,
}

/// What a caller asks a structured extraction for.
#[derive(Debug, Clone, Deserialize, ToSchema)]
pub struct ExtractionRequest {
  /// Matches every row container; several matches are the expected case.
  pub container: LocatorDescription,
  /// The columns. The browser calls this `fieldMap`; `fields` is accepted too.
  #[serde(alias = "fieldMap", alias = "fields")]
  pub field_map: Vec<ExtractionField>,
  /// The control clicked to advance a page. Absent means one page.
  #[serde(default, alias = "nextPage")]
  pub next_page: Option<LocatorDescription>,
  /// Default 1, ceiling 200.
  #[serde(default, alias = "maxPages")]
  pub max_pages: Option<u64>,
  /// Default 1000, ceiling 100000.
  #[serde(default, alias = "maxRows")]
  pub max_rows: Option<u64>,
  /// Default 262144, ceiling 8388608.
  #[serde(default, alias = "maxBytes")]
  pub max_bytes: Option<u64>,
  /// Default 8000, ceiling 120000.
  #[serde(default, alias = "timeBudgetMs")]
  pub time_budget_ms: Option<u64>,
}

impl ExtractionRequest {}

/// One extracted row. A field that matched nothing is an absent key.
#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct ExtractionRow {
  /// Global across pages.
  pub index: u64,
  /// Zero-based page this row came from.
  pub page: u64,
  #[schema(value_type = Object)]
  pub values: serde_json::Map<String, Value>,
}

/// The rows an extraction produced and why it stopped.
#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct Extraction {
  pub rows: Vec<ExtractionRow>,
  pub row_count: u64,
  pub page_count: u64,
  /// Byte length of the compact JSON serialization of `rows`.
  pub byte_size: u64,
  pub truncated: bool,
  /// "complete", "no-container", "no-next", "page-cap", "row-cap",
  /// "byte-cap" or "time-budget".
  pub stop_reason: String,
  #[serde(skip_deserializing, default = "Engine::page")]
  pub engine: Engine,
}

// --- Picker -----------------------------------------------------------------

/// What the user clicked while the picker was armed.
#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct PickedElement {
  pub backend_node_id: i64,
  /// The smallest description that still resolves to this node.
  pub locator: LocatorDescription,
  /// How many nodes `locator` matches; more than 1 when the page genuinely
  /// holds indistinguishable elements.
  pub match_count: u64,
  pub node: LocatorCandidate,
  #[serde(skip_deserializing, default = "Engine::page")]
  pub engine: Engine,
}

// --- Session ----------------------------------------------------------------

/// One open page session, with command ids handed out in order.
///
/// A gesture sends five or more commands on one socket, and a reply matched to
/// the wrong id is a silent wrong answer, so the socket hands out the ids. The
/// socket is the page's pooled one ([`cdp_target::lease`]): the page stays the
/// one the agent drives between its commands.
pub struct PageSession {
  socket: PooledConnection,
}

impl PageSession {
  /// Open a page session on `target`.
  pub async fn open(target: &CdpTarget) -> Result<Self, PageError> {
    Ok(Self {
      socket: cdp_target::lease(target).await?,
    })
  }

  fn allocate_id(&mut self) -> u64 {
    self.socket.allocate_id()
  }

  /// Send `method` without waiting for its reply: for a command that only
  /// answers after events the caller must handle first (a navigation that a
  /// paused request holds). Its reply, when it comes, is skipped like any
  /// message that is not awaited.
  pub async fn send(&mut self, method: &str, params: Value) -> Result<u64, PageError> {
    let id = self.allocate_id();
    self
      .socket
      .connection
      .send_command(id, method, params)
      .await?;
    Ok(id)
  }

  /// Send `method` and wait for its reply within the ordinary budget.
  pub async fn call(&mut self, method: &str, params: Value) -> Result<Value, PageError> {
    self
      .call_with_timeout(method, params, COMMAND_TIMEOUT)
      .await
  }

  /// Send `method` and wait up to `timeout` for its reply.
  pub async fn call_with_timeout(
    &mut self,
    method: &str,
    params: Value,
    timeout: Duration,
  ) -> Result<Value, PageError> {
    let id = self.allocate_id();
    self
      .socket
      .connection
      .send_command(id, method, params)
      .await?;
    Ok(self.socket.connection.await_reply(id, timeout).await?)
  }

  /// Send an action that may navigate (a click), then wait as long as the
  /// page needs and no longer: for its load when it navigates, a short grace
  /// when it does not (`navigation_watch`). `Page` must be enabled.
  ///
  /// Returns the reply and whether the page navigated. An error reply is an
  /// error; a socket that dies before the reply is one too.
  pub async fn call_then_await_navigation(
    &mut self,
    method: &str,
    params: Value,
    timeout: Duration,
  ) -> Result<(Value, bool), PageError> {
    use crate::navigation_watch::{main_frame_of, NavigationWatch};
    let main_frame = self
      .call("Page.getFrameTree", serde_json::json!({}))
      .await
      .ok()
      .and_then(|tree| main_frame_of(&tree));
    let id = self.allocate_id();
    self
      .socket
      .connection
      .send_command(id, method, params)
      .await?;

    let deadline = tokio::time::Instant::now() + timeout;
    let mut watch = NavigationWatch::new(main_frame, false);
    let mut reply: Option<Value> = None;

    loop {
      let now = tokio::time::Instant::now();
      if watch.done(now) || now >= deadline {
        break;
      }
      let text =
        match tokio::time::timeout_at(watch.wake_at(deadline), self.socket.connection.next_text())
          .await
        {
          Ok(Some(Ok(text))) => text,
          Ok(Some(Err(e))) => {
            if reply.is_none() {
              return Err(e.into());
            }
            break;
          }
          Ok(None) => {
            if reply.is_none() {
              return Err(
                self
                  .socket
                  .connection
                  .closed_error("no response received from CDP")
                  .into(),
              );
            }
            break;
          }
          // Woken for the end of the grace; the loop decides.
          Err(_) => continue,
        };

      let message: Value = serde_json::from_str(&text).unwrap_or_default();
      if message.get("id") == Some(&Value::from(id)) {
        if let Some(error) = message.get("error") {
          return Err(self.socket.connection.reply_error(error).into());
        }
        reply = Some(
          message
            .get("result")
            .cloned()
            .unwrap_or_else(|| serde_json::json!({})),
        );
        watch.on_reply(tokio::time::Instant::now());
        continue;
      }
      if let Some(event) = message.get("method").and_then(Value::as_str) {
        watch.on_event(event, message.get("params"));
      }
    }

    match reply {
      Some(reply) => Ok((reply, watch.navigated())),
      None => {
        Err(CdpError::Transport(format!("timed out waiting for the reply to {method}")).into())
      }
    }
  }

  /// Wait for the first of `events`, discarding everything else.
  ///
  /// `Ok(None)` is the deadline passing; a dead socket is an error.
  pub async fn await_any_event(
    &mut self,
    events: &[&str],
    timeout: Duration,
  ) -> Result<Option<(String, Value)>, PageError> {
    let deadline = tokio::time::Instant::now() + timeout;
    loop {
      let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
      if remaining.is_zero() {
        return Ok(None);
      }
      let text = match tokio::time::timeout(remaining, self.socket.connection.next_text()).await {
        Ok(Some(Ok(text))) => text,
        Ok(Some(Err(e))) => return Err(e.into()),
        Ok(None) => {
          return Err(
            self
              .socket
              .connection
              .closed_error("the browser closed the session while an event was awaited")
              .into(),
          )
        }
        Err(_) => return Ok(None),
      };
      let message: Value = serde_json::from_str(&text).unwrap_or_default();
      let Some(method) = message.get("method").and_then(Value::as_str) else {
        continue;
      };
      if events.contains(&method) {
        let params = message
          .get("params")
          .cloned()
          .unwrap_or_else(|| serde_json::json!({}));
        return Ok(Some((method.to_string(), params)));
      }
    }
  }

  /// Done with the session: the socket goes back to the pool, or hangs up.
  pub async fn close(self) {
    cdp_target::give_back(self.socket).await;
  }
}

// --- Perception, locators, extraction, picker --------------------------------

// --- Geometry ---------------------------------------------------------------

/// Where to put the pointer for a node, in viewport CSS pixels.
///
/// `Vellum` takes the coordinates `Input.dispatchMouseEvent` takes, which are
/// relative to the viewport, as locator bounds are; but those bounds are read
/// before the node is scrolled into view. The node is scrolled into view
/// first, and the point is the centre of the part of it that is actually
/// visible, so an element taller than the window is still struck somewhere on
/// screen.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ViewportTarget {
  pub x: f64,
  pub y: f64,
  pub width: f64,
  pub height: f64,
}

/// The layout viewport's size in CSS pixels.
pub async fn layout_viewport(session: &mut PageSession) -> Result<(f64, f64), PageError> {
  let metrics = session
    .call("Page.getLayoutMetrics", serde_json::json!({}))
    .await?;
  let viewport = metrics
    .get("cssLayoutViewport")
    .or_else(|| metrics.get("layoutViewport"))
    .ok_or_else(|| PageError::Malformed("getLayoutMetrics has no layout viewport".into()))?;
  let width = viewport
    .get("clientWidth")
    .and_then(Value::as_f64)
    .unwrap_or(0.0);
  let height = viewport
    .get("clientHeight")
    .and_then(Value::as_f64)
    .unwrap_or(0.0);
  Ok((width, height))
}

/// Scroll a node into view and answer where to strike it.
pub async fn viewport_target(
  session: &mut PageSession,
  backend_node_id: i64,
) -> Result<ViewportTarget, PageError> {
  // A node that cannot be scrolled (already visible in a non-scrolling
  // container, say) still has quads; only the quads decide.
  let _ = session
    .call(
      "DOM.scrollIntoViewIfNeeded",
      serde_json::json!({ "backendNodeId": backend_node_id }),
    )
    .await;
  let quads = session
    .call(
      "DOM.getContentQuads",
      serde_json::json!({ "backendNodeId": backend_node_id }),
    )
    .await?;
  let (viewport_width, viewport_height) = layout_viewport(session).await?;
  let quads = quads
    .get("quads")
    .and_then(Value::as_array)
    .ok_or_else(|| PageError::Malformed("getContentQuads answered no quads".into()))?;
  quads
    .iter()
    .filter_map(|quad| quad_target(quad, viewport_width, viewport_height))
    .next()
    .ok_or_else(|| {
      PageError::NotVisible(
        "The element has no visible box to click or type into; it may be hidden or clipped. Open, expand or scroll to the part of the page that shows it."
          .into(),
      )
    })
}

/// The visible centre of one content quad, or `None` when nothing of it is on
/// screen.
fn quad_target(quad: &Value, viewport_width: f64, viewport_height: f64) -> Option<ViewportTarget> {
  let points: Vec<f64> = quad.as_array()?.iter().filter_map(Value::as_f64).collect();
  if points.len() < 8 {
    return None;
  }
  let xs = points.iter().step_by(2);
  let ys = points.iter().skip(1).step_by(2);
  let (mut left, mut right) = (f64::INFINITY, f64::NEG_INFINITY);
  let (mut top, mut bottom) = (f64::INFINITY, f64::NEG_INFINITY);
  for x in xs {
    left = left.min(*x);
    right = right.max(*x);
  }
  for y in ys {
    top = top.min(*y);
    bottom = bottom.max(*y);
  }
  if viewport_width > 0.0 && viewport_height > 0.0 {
    left = left.max(0.0);
    top = top.max(0.0);
    right = right.min(viewport_width);
    bottom = bottom.min(viewport_height);
  }
  let width = right - left;
  let height = bottom - top;
  if !(width > 0.0 && height > 0.0) {
    return None;
  }
  Some(ViewportTarget {
    x: left + width / 2.0,
    y: top + height / 2.0,
    width,
    height,
  })
}

/// Where a glide to `target` starts.
///
/// A pointer has to come from somewhere, and a glide of zero length is not a
/// gesture. The origin sits between the target and the middle of the window,
/// nearer the middle, which is where a hand tends to rest; when the target IS
/// the middle, the origin is pulled towards the top-left instead.
pub fn glide_origin(target: &ViewportTarget, viewport: (f64, f64)) -> (f64, f64) {
  let (width, height) = viewport;
  let (centre_x, centre_y) = (width / 2.0, height / 2.0);
  let mut x = target.x + (centre_x - target.x) * 0.7;
  let mut y = target.y + (centre_y - target.y) * 0.7;
  if (x - target.x).abs() < 12.0 && (y - target.y).abs() < 12.0 {
    x = (target.x * 0.5).max(4.0);
    y = (target.y * 0.5).max(4.0);
  }
  (x.max(0.0), y.max(0.0))
}

// --- Vellum -----------------------------------------------------------------

/// A mouse pointer driven with standard input events
/// (`Input.dispatchMouseEvent`), moved along eased paths and pressed with a
/// human dwell.
pub mod vellum {
  use super::{PageError, PageSession};
  use futures_util::future::BoxFuture;
  use serde::{Deserialize, Serialize};
  use serde_json::Value;
  use std::sync::Mutex;
  use std::time::{Duration, Instant};

  /// Pause between two moves of a glide.
  const MOVE_GAP: Duration = Duration::from_millis(8);

  /// Where a pointer is, and the button it holds down.
  #[derive(Debug, Clone)]
  struct State {
    x: f64,
    y: f64,
    held: Option<String>,
  }

  /// An acquired pointer. Release it with [`release`] (or [`with_pointer`],
  /// which does so on every path), so a held button is let go.
  #[derive(Debug)]
  pub struct VellumPointer {
    state: Mutex<State>,
  }

  impl VellumPointer {
    fn state(&self) -> State {
      self.state.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }

    fn update(&self, change: impl FnOnce(&mut State)) {
      change(&mut self.state.lock().unwrap_or_else(|e| e.into_inner()));
    }
  }

  /// The `buttons` bit mask CDP expects while `button` is down.
  fn buttons_mask(button: &str) -> u64 {
    match button {
      "right" => 2,
      "middle" => 4,
      "back" => 8,
      "forward" => 16,
      _ => 1,
    }
  }

  fn mouse_event(kind: &str, state: &State, button: Option<&str>, click_count: u32) -> Value {
    let mut params = serde_json::json!({ "type": kind, "x": state.x, "y": state.y });
    if let Some(button) = button {
      params["button"] = Value::from(button);
      params["buttons"] = Value::from(buttons_mask(button));
      params["clickCount"] = Value::from(click_count);
    }
    params
  }

  fn released_event(state: &State, button: &str, click_count: u32) -> Value {
    let mut release = mouse_event("mouseReleased", state, Some(button), click_count);
    release["buttons"] = Value::from(0);
    release
  }

  /// Ease in and out, so a glide starts and stops gently.
  fn ease(t: f64) -> f64 {
    t * t * (3.0 - 2.0 * t)
  }

  /// How many moves a glide of `distance` CSS pixels makes.
  fn glide_samples(distance: f64) -> u64 {
    ((distance / 18.0).ceil() as u64).clamp(4, 40)
  }

  /// How long a press is held, in milliseconds.
  fn dwell_ms() -> f64 {
    55.0 + rand::random::<f64>() * 55.0
  }

  /// What a glide did.
  #[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq)]
  #[serde(rename_all = "camelCase")]
  pub struct Glide {
    /// Move events dispatched.
    pub samples: u64,
    pub duration_ms: f64,
  }

  /// What a strike did.
  #[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq)]
  #[serde(rename_all = "camelCase")]
  pub struct Strike {
    /// How long the press was held, in milliseconds.
    pub dwell_ms: f64,
  }

  /// Create a pointer at (`x`, `y`) in viewport CSS pixels.
  pub async fn acquire(
    session: &mut PageSession,
    x: f64,
    y: f64,
  ) -> Result<VellumPointer, PageError> {
    let state = State { x, y, held: None };
    session
      .call(
        "Input.dispatchMouseEvent",
        mouse_event("mouseMoved", &state, None, 0),
      )
      .await?;
    Ok(VellumPointer {
      state: Mutex::new(state),
    })
  }

  /// Move the pointer to (`x`, `y`) along an eased path.
  pub async fn glide(
    session: &mut PageSession,
    pointer: &VellumPointer,
    x: f64,
    y: f64,
    _width: Option<f64>,
  ) -> Result<Glide, PageError> {
    let from = pointer.state();
    let started = Instant::now();
    let samples = glide_samples((x - from.x).hypot(y - from.y));
    let mut at = from.clone();
    for step in 1..=samples {
      let t = ease(step as f64 / samples as f64);
      at.x = from.x + (x - from.x) * t;
      at.y = from.y + (y - from.y) * t;
      session
        .call(
          "Input.dispatchMouseEvent",
          mouse_event("mouseMoved", &at, at.held.as_deref(), 0),
        )
        .await?;
      pointer.update(|state| {
        state.x = at.x;
        state.y = at.y;
      });
      if step < samples {
        tokio::time::sleep(MOVE_GAP).await;
      }
    }
    Ok(Glide {
      samples,
      duration_ms: started.elapsed().as_secs_f64() * 1000.0,
    })
  }

  /// Press where the pointer is and hold it for a human dwell, then return
  /// the release, for the caller to send.
  async fn press(
    session: &mut PageSession,
    state: &State,
    button: Option<&str>,
    click_count: Option<u32>,
  ) -> Result<(Value, f64), PageError> {
    let button = button.unwrap_or("left");
    let count = click_count.unwrap_or(1).max(1);
    let dwell_ms = dwell_ms();
    for n in 1..count {
      for kind in ["mousePressed", "mouseReleased"] {
        session
          .call(
            "Input.dispatchMouseEvent",
            mouse_event(kind, state, Some(button), n),
          )
          .await?;
      }
    }
    session
      .call(
        "Input.dispatchMouseEvent",
        mouse_event("mousePressed", state, Some(button), count),
      )
      .await?;
    tokio::time::sleep(Duration::from_secs_f64(dwell_ms / 1000.0)).await;
    Ok((released_event(state, button, count), dwell_ms))
  }

  /// Press and release where the pointer is.
  pub async fn strike(
    session: &mut PageSession,
    pointer: &VellumPointer,
    button: Option<&str>,
    click_count: Option<u32>,
  ) -> Result<Strike, PageError> {
    let (release, dwell_ms) = press(session, &pointer.state(), button, click_count).await?;
    session.call("Input.dispatchMouseEvent", release).await?;
    Ok(Strike { dwell_ms })
  }

  /// Press and release, then wait up to `load_timeout` for a page load.
  ///
  /// `Page.enable` must already be on, or the load event is never delivered.
  /// Returns the strike and whether a load was seen.
  pub async fn strike_awaiting_load(
    session: &mut PageSession,
    pointer: &VellumPointer,
    button: Option<&str>,
    click_count: Option<u32>,
    load_timeout: Duration,
  ) -> Result<(Strike, bool), PageError> {
    let (release, dwell_ms) = press(session, &pointer.state(), button, click_count).await?;
    let navigated = opened_a_dialog(
      session
        .call_then_await_navigation("Input.dispatchMouseEvent", release, load_timeout)
        .await,
    )?;
    Ok((Strike { dwell_ms }, navigated))
  }

  /// The release went out and the page answered it with a native dialog,
  /// which holds every command after it: the click happened, and the tool
  /// reports the dialog in its answer. No load follows a dialog.
  fn opened_a_dialog(result: Result<(Value, bool), PageError>) -> Result<bool, PageError> {
    match result {
      Ok((_, navigated)) => Ok(navigated),
      Err(PageError::Cdp(crate::cdp_target::CdpError::DialogOpen(_))) => Ok(false),
      Err(e) => Err(e),
    }
  }

  /// Press `button` (left by default) where the pointer is and keep it down.
  /// Glides made while it is down carry it.
  pub async fn clasp(
    session: &mut PageSession,
    pointer: &VellumPointer,
    button: Option<&str>,
  ) -> Result<(), PageError> {
    let button = button.unwrap_or("left").to_string();
    session
      .call(
        "Input.dispatchMouseEvent",
        mouse_event("mousePressed", &pointer.state(), Some(&button), 1),
      )
      .await?;
    pointer.update(|s| s.held = Some(button));
    Ok(())
  }

  /// Let go of the held button where the pointer is, then wait up to
  /// `load_timeout` for a page load. Returns whether a load was seen.
  pub async fn unclasp_awaiting_load(
    session: &mut PageSession,
    pointer: &VellumPointer,
    load_timeout: Duration,
  ) -> Result<bool, PageError> {
    let state = pointer.state();
    let button = state.held.clone().unwrap_or_else(|| "left".to_string());
    pointer.update(|s| s.held = None);
    opened_a_dialog(
      session
        .call_then_await_navigation(
          "Input.dispatchMouseEvent",
          released_event(&state, &button, 1),
          load_timeout,
        )
        .await,
    )
  }

  /// Let the pointer go: a button still down is released, so the page is not
  /// left mid-drag.
  pub async fn release(session: &mut PageSession, pointer: VellumPointer) -> Result<(), PageError> {
    let state = pointer.state();
    if let Some(button) = state.held.as_deref() {
      session
        .call(
          "Input.dispatchMouseEvent",
          released_event(&state, button, 1),
        )
        .await?;
    }
    Ok(())
  }

  /// Run `steps` against a freshly acquired pointer and release it afterwards,
  /// whether the steps succeeded or not.
  pub async fn with_pointer<T, E, F>(
    session: &mut PageSession,
    x: f64,
    y: f64,
    steps: F,
  ) -> Result<T, E>
  where
    E: From<PageError>,
    F: for<'a> FnOnce(&'a mut PageSession, &'a VellumPointer) -> BoxFuture<'a, Result<T, E>>,
  {
    let pointer = acquire(session, x, y).await?;
    let outcome = steps(session, &pointer).await;
    let released = release(session, pointer).await;
    if let (Ok(_), Err(e)) | (Err(_), Err(e)) = (&outcome, &released) {
      log::warn!("Pointer release failed after a gesture err=\"{e}\"");
    }
    outcome
  }
}

/// A stand-in for a browser page socket, for this module's tests and the
/// tool layer's.
///
/// Answers every command the wrappers send the way the browser does, records
/// each frame it receives, and serves any number of connections in turn, so a
/// tool that opens one socket per step is exercised end to end.
#[cfg(test)]
pub(crate) mod test_support {
  use crate::cdp_target::CdpTarget;
  use futures_util::sink::SinkExt;
  use futures_util::stream::StreamExt;
  use serde_json::Value;
  use std::sync::{Arc, Mutex};
  use std::time::Duration;
  use tokio_tungstenite::tungstenite::Message;

  /// How the fake browser behaves.
  #[derive(Clone, Copy, PartialEq, Eq, Debug)]
  pub(crate) enum Fake {
    /// Answer every command with a plausible result.
    Cooperative,
    /// The page's resolver finds two matches.
    AmbiguousLocator,
    /// Arm the picker and never emit anything.
    PickerSilent,
    /// The page resets the field after typing: it reads back empty.
    TypingLost,
    /// The field never takes the focus.
    FieldUnfocusable,
    /// The node has no box: the page aims at nothing and the DOM has no quads.
    HiddenControl,
    /// The node is in a frame: the page leaves its position to the DOM.
    FramedNode,
  }

  pub(crate) type Frames = Arc<Mutex<Vec<Value>>>;

  /// The candidate the fake resolves every locator to.
  fn canned_candidate() -> Value {
    serde_json::json!({
      "backendNodeId": 7, "role": "button", "name": "Save", "text": "Save",
      "signature": "s7", "attributes": [{ "name": "type", "value": "submit" }],
      "bounds": { "x": 10.0, "y": 20.0, "width": 30.0, "height": 40.0 }
    })
  }

  /// What the fallback scripts answer with, keyed off the script's own text.
  fn script_answer(expression: &str, behaviour: Fake) -> Value {
    let value = if expression.contains("\"mode\":\"pin\"") {
      serde_json::json!({ "matchCount": 1 })
    } else if expression.contains("\"mode\":\"resolve\"") {
      if expression.contains("Nowhere") {
        serde_json::json!({ "matchCount": 0, "candidates": [] })
      } else if behaviour == Fake::AmbiguousLocator {
        serde_json::json!({
          "matchCount": 2,
          "candidates": [canned_candidate(), canned_candidate()]
        })
      } else {
        serde_json::json!({
          "matchCount": 1,
          "candidates": [canned_candidate()],
          "match": canned_candidate(),
          "center": { "x": 140.0, "y": 215.0, "width": 80.0, "height": 30.0, "visible": true }
        })
      }
    } else if expression.contains("\"mode\":\"perceive\"") {
      serde_json::json!({
        "nodes": [{
          "id": "n0", "frameId": "f0", "role": "button",
          "x": 1.0, "y": 2.0, "width": 3.0, "height": 4.0,
          "inViewport": true, "visible": true, "focused": false, "disabled": false,
          "name": "Save"
        }],
        "frames": [{ "frameId": "f0", "url": "https://example.com/", "crossOrigin": false }],
        "text": "Save",
        "truncated": false,
        "stats": { "totalNodes": 5, "returnedNodes": 1, "bytes": 120, "elapsedMs": 1, "framesVisited": 1, "framesFailed": 0 }
      })
    } else if expression.contains("\"mode\":\"extract\"") {
      serde_json::json!({ "rows": [{ "title": "Save" }], "containerCount": 1, "first": "s1" })
    } else if expression.contains("\"mode\":\"pick\"") {
      serde_json::json!({ "armed": true })
    } else if expression.contains("getBoundingClientRect") {
      serde_json::json!({ "x": 140.0, "y": 215.0, "width": 80.0, "height": 30.0 })
    } else {
      Value::Bool(true)
    };
    let text = match value {
      Value::Bool(b) => return serde_json::json!({ "result": { "type": "boolean", "value": b } }),
      other => other.to_string(),
    };
    serde_json::json!({ "result": { "type": "string", "value": text } })
  }

  pub(crate) async fn fake_browser(behaviour: Fake) -> (CdpTarget, Frames) {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
      .await
      .expect("the fake browser must bind");
    let port = listener.local_addr().expect("a bound port").port();
    let frames: Frames = Arc::new(Mutex::new(Vec::new()));
    let recorded = frames.clone();
    // What the keys put in the field, across every connection: key events
    // arrive on a socket of their own.
    let typed: Arc<Mutex<String>> = Arc::new(Mutex::new(String::new()));

    tokio::spawn(async move {
      while let Ok((socket, _)) = listener.accept().await {
        let recorded = recorded.clone();
        let typed = typed.clone();
        tokio::spawn(async move {
          let Ok(mut stream) = tokio_tungstenite::accept_async(socket).await else {
            return;
          };
          let mut pair: Option<(Value, bool)> = None;

          while let Some(Ok(message)) = stream.next().await {
            let Message::Text(text) = message else {
              continue;
            };
            let Ok(request) = serde_json::from_str::<Value>(&text) else {
              continue;
            };
            recorded.lock().unwrap().push(request.clone());
            let id = request.get("id").cloned().unwrap_or(Value::Null);
            let method = request.get("method").and_then(Value::as_str).unwrap_or("");
            let params = request.get("params").cloned().unwrap_or_default();

            let error = |message: &str| serde_json::json!({ "id": id, "error": { "code": -32000, "message": message } });
            let ok = |result: Value| serde_json::json!({ "id": id, "result": result });

            let mut follow_up: Option<Value> = None;
            let reply = match method {
              "Input.insertText" => {
                let text = params.get("text").and_then(Value::as_str).unwrap_or("");
                typed.lock().unwrap().push_str(text);
                ok(serde_json::json!({}))
              }
              "Input.dispatchKeyEvent" => {
                if params["type"] == "keyDown" {
                  let mut field = typed.lock().unwrap();
                  match params.get("text").and_then(Value::as_str) {
                    Some(text) => field.push_str(text),
                    None if params["key"] == "Backspace" => {
                      field.pop();
                    }
                    None => {}
                  }
                }
                ok(serde_json::json!({}))
              }
              "Page.enable"
              | "Page.disable"
              | "DOM.scrollIntoViewIfNeeded"
              | "Runtime.enable"
              | "Runtime.addBinding"
              | "Runtime.removeBinding"
              | "Input.dispatchMouseEvent" => ok(serde_json::json!({})),
              "DOM.getContentQuads" if behaviour == Fake::HiddenControl => {
                ok(serde_json::json!({ "quads": [] }))
              }
              "DOM.getContentQuads" => ok(serde_json::json!({
                "quads": [[100.0, 200.0, 180.0, 200.0, 180.0, 230.0, 100.0, 230.0]]
              })),
              "DOM.resolveNode" => ok(serde_json::json!({
                "object": { "type": "object", "objectId": "obj-7" }
              })),
              "Runtime.callFunctionOn" if params["arguments"][0]["value"] == "field" => {
                ok(serde_json::json!({
                  "result": { "type": "object", "subtype": "node", "objectId": "field-7" }
                }))
              }
              "Runtime.callFunctionOn" => {
                let step = params["arguments"][0]["value"].as_str().unwrap_or_default();
                let value = match step {
                  "point" if behaviour == Fake::HiddenControl => {
                    serde_json::json!({ "hidden": true })
                  }
                  "point" if behaviour == Fake::FramedNode => serde_json::json!({ "frame": true }),
                  "point" => {
                    serde_json::json!({ "x": 140.0, "y": 215.0, "width": 80.0, "height": 30.0 })
                  }
                  "focus" => serde_json::json!({
                    "focused": behaviour != Fake::FieldUnfocusable, "active": "body"
                  }),
                  "prepare" => {
                    serde_json::json!({ "kind": "value", "type": "text", "value": "", "secret": false })
                  }
                  "read" => {
                    let value = if behaviour == Fake::TypingLost {
                      String::new()
                    } else {
                      typed.lock().unwrap().clone()
                    };
                    serde_json::json!({
                      "kind": "value", "type": "text", "value": value, "secret": false, "focusMoved": false,
                      "hidden": false
                    })
                  }
                  _ => Value::Bool(true),
                };
                let kind = if value.is_boolean() {
                  "boolean"
                } else {
                  "object"
                };
                ok(serde_json::json!({ "result": { "type": kind, "value": value } }))
              }
              "Page.getLayoutMetrics" => ok(serde_json::json!({
                "cssLayoutViewport": { "clientWidth": 1280.0, "clientHeight": 720.0 }
              })),
              "Runtime.evaluate"
                if params["expression"]
                  .as_str()
                  .is_some_and(|e| e.starts_with("window['__dpick") && e.ends_with(":el']")) =>
              {
                ok(serde_json::json!({
                  "result": { "type": "object", "subtype": "node", "objectId": "el-353" }
                }))
              }
              "Runtime.evaluate" => {
                let expression = params
                  .get("expression")
                  .and_then(Value::as_str)
                  .unwrap_or("");
                let answer = script_answer(expression, behaviour);
                if expression.contains("\"mode\":\"pick\"") && behaviour != Fake::PickerSilent {
                  let binding = expression
                    .split("\"binding\":\"")
                    .nth(1)
                    .and_then(|rest| rest.split('"').next())
                    .unwrap_or_default();
                  let payload = serde_json::json!({
                    "locator": { "role": "button", "name": "Save" },
                    "matchCount": 1,
                    "node": canned_candidate(),
                  });
                  follow_up = Some(serde_json::json!({
                    "method": "Runtime.bindingCalled",
                    "params": { "name": binding, "payload": payload.to_string() }
                  }));
                }
                if expression.contains("\"returnElement\":true") {
                  // Answered by reference: `[report, element]`, read back
                  // through Runtime.getProperties.
                  let report = answer["result"]["value"].clone();
                  let found = report
                    .as_str()
                    .and_then(|r| serde_json::from_str::<Value>(r).ok())
                    .is_some_and(|r| r["matchCount"] == 1);
                  pair = Some((report, found));
                  ok(serde_json::json!({
                    "result": { "type": "object", "subtype": "array", "objectId": "pair-1" }
                  }))
                } else {
                  ok(answer)
                }
              }
              "Runtime.getProperties" => {
                let (report, found) = pair.clone().unwrap_or((Value::Null, false));
                let element = if found {
                  serde_json::json!({ "type": "object", "subtype": "node", "objectId": "el-353" })
                } else {
                  serde_json::json!({ "type": "object", "subtype": "null", "value": null })
                };
                ok(serde_json::json!({ "result": [
                  { "name": "0", "value": { "type": "string", "value": report } },
                  { "name": "1", "value": element },
                  { "name": "length", "value": { "type": "number", "value": 2 } }
                ] }))
              }
              "Runtime.releaseObjectGroup" => ok(serde_json::json!({})),
              "DOM.describeNode" => {
                let text = " Save ";
                let element = |id: u64, name: &str, attributes: Value| {
                  ok(serde_json::json!({ "node": {
                    "nodeId": 0, "backendNodeId": id, "nodeType": 1,
                    "nodeName": name, "localName": name.to_ascii_lowercase(),
                    "attributes": attributes,
                    "children": [{ "nodeId": 0, "nodeType": 3, "nodeName": "#text", "nodeValue": text }]
                  } }))
                };
                if params["objectId"] == "el-353" {
                  element(353, "BUTTON", serde_json::json!(["type", "submit"]))
                } else {
                  // The id and class the index never carries do not count.
                  element(
                    7,
                    "BUTTON",
                    serde_json::json!(["id", "save", "class", "primary", "type", "submit"]),
                  )
                }
              }
              _ => error(&format!("'{method}' wasn't found")),
            };

            if stream
              .send(Message::Text(reply.to_string().into()))
              .await
              .is_err()
            {
              break;
            }
            if let Some(event) = follow_up {
              tokio::time::sleep(Duration::from_millis(50)).await;
              if stream
                .send(Message::Text(event.to_string().into()))
                .await
                .is_err()
              {
                break;
              }
            }
          }
        });
      }
    });

    (
      CdpTarget::Local {
        ws_url: format!("ws://127.0.0.1:{port}"),
      },
      frames,
    )
  }

  /// The methods the fake saw, in order.
  pub(crate) fn methods(frames: &Frames) -> Vec<String> {
    frames
      .lock()
      .unwrap()
      .iter()
      .filter_map(|f| f.get("method").and_then(Value::as_str).map(str::to_string))
      .collect()
  }
}

#[cfg(test)]
mod tests {
  use super::vellum;
  use super::*;

  #[test]
  fn the_engine_is_named_on_the_wire() {
    assert_eq!(
      serde_json::to_value(Engine::Input).unwrap(),
      Value::from("input")
    );
    assert_eq!(
      serde_json::to_value(Engine::Page).unwrap(),
      Value::from("page")
    );
  }

  #[test]
  fn a_locator_accepts_both_spellings_and_serializes_the_browsers() {
    let snake: LocatorDescription = serde_json::from_value(serde_json::json!({
      "role": "button", "name_contains": "Save", "text_contains": "Sa",
      "attributes": [{ "name": "id", "value": "save" }]
    }))
    .unwrap();
    let camel: LocatorDescription = serde_json::from_value(serde_json::json!({
      "role": "button", "nameContains": "Save", "textContains": "Sa",
      "attributes": [{ "name": "id", "value": "save" }]
    }))
    .unwrap();
    assert_eq!(snake, camel);
    let wire = serde_json::to_value(&camel).unwrap();
    assert_eq!(wire["nameContains"], "Save");
    assert_eq!(wire["textContains"], "Sa");
    assert!(wire.get("name_contains").is_none());
    assert!(
      wire.get("name").is_none(),
      "absent parts must stay absent on the wire"
    );

    assert!(LocatorDescription::default().is_empty());
    assert!(
      serde_json::from_value::<LocatorDescription>(serde_json::json!({ "attributes": [] }))
        .unwrap()
        .is_empty()
    );
    assert!(!camel.is_empty());
  }

  #[test]
  fn the_browsers_gate_is_told_apart_from_a_failure() {
    let refusal = |message: &str| {
      CdpError::Protocol(serde_json::json!({ "code": -32000, "message": message }).to_string())
    };
    assert_eq!(
      classify_refusal(&refusal(
        "Browser automation requires a paid Deiden Browser plan."
      )),
      Some(BrowserRefusal::PaymentRequired)
    );
    assert_eq!(
      classify_refusal(&refusal(
        "Automation rate limit exceeded (60 requests/minute). Retry shortly."
      )),
      Some(BrowserRefusal::RateLimited)
    );
    assert_eq!(
      classify_refusal(&refusal(
        "Browser automation authorization service is temporarily unavailable. Retry the command."
      )),
      Some(BrowserRefusal::AuthorizationUnavailable)
    );
    assert_eq!(classify_refusal(&refusal("No such pointer")), None);
    assert_eq!(classify_refusal(&CdpError::Transport("x".into())), None);
    assert_eq!(
      protocol_code(&CdpError::Protocol(
        serde_json::json!({ "code": -32602, "message": "Position must be finite" }).to_string()
      )),
      Some(-32602)
    );
  }

  #[test]
  fn a_quad_is_struck_at_the_centre_of_its_visible_part() {
    // An element taller than the window has its centre off screen; the point
    // must be inside the viewport or the strike lands on nothing.
    let quad = serde_json::json!([10.0, -500.0, 110.0, -500.0, 110.0, 900.0, 10.0, 900.0]);
    let target = quad_target(&quad, 800.0, 600.0).expect("a visible box");
    assert_eq!(target.x, 60.0);
    assert_eq!(target.y, 300.0);
    assert_eq!(target.width, 100.0);
    assert_eq!(target.height, 600.0);

    // Fully off screen is not a target.
    let hidden = serde_json::json!([900.0, 10.0, 950.0, 10.0, 950.0, 50.0, 900.0, 50.0]);
    assert!(quad_target(&hidden, 800.0, 600.0).is_none());
    assert!(quad_target(&serde_json::json!([1.0, 2.0]), 800.0, 600.0).is_none());

    // The origin of a glide is never the target itself.
    let origin = glide_origin(&target, (800.0, 600.0));
    assert!(origin != (target.x, target.y));
    let centred = ViewportTarget {
      x: 400.0,
      y: 300.0,
      width: 20.0,
      height: 20.0,
    };
    let origin = glide_origin(&centred, (800.0, 600.0));
    assert!((origin.0 - 400.0).abs() > 12.0 || (origin.1 - 300.0).abs() > 12.0);
  }

  // --- Against a fake browser ----------------------------------------------
  //
  // Everything above is pure. What follows drives the wrappers against the
  // fake browser socket in `test_support`, because the properties that
  // matter, the frames actually put on the wire and the release that has to
  // follow a failed strike, only show up when something answers.
  use super::test_support::{fake_browser, Fake};

  /// The mouse events a fake browser received, as (type, x, y, button, buttons).
  fn mouse_events(frames: &super::test_support::Frames) -> Vec<(String, f64, f64, String, u64)> {
    frames
      .lock()
      .unwrap()
      .iter()
      .filter(|f| f["method"] == "Input.dispatchMouseEvent")
      .map(|f| {
        let p = &f["params"];
        (
          p["type"].as_str().unwrap_or("").to_string(),
          p["x"].as_f64().unwrap_or(f64::NAN),
          p["y"].as_f64().unwrap_or(f64::NAN),
          p["button"].as_str().unwrap_or("").to_string(),
          p["buttons"].as_u64().unwrap_or(0),
        )
      })
      .collect()
  }

  #[tokio::test]
  async fn a_drag_holds_the_button_and_a_release_lets_go() {
    let (target, frames) = fake_browser(Fake::Cooperative).await;
    let mut session = PageSession::open(&target).await.unwrap();

    vellum::with_pointer(&mut session, 10.0, 10.0, |s, p| {
      Box::pin(async move {
        vellum::clasp(s, p, Some("right")).await?;
        vellum::glide(s, p, 100.0, 10.0, None).await?;
        vellum::unclasp_awaiting_load(s, p, Duration::from_millis(50)).await?;
        vellum::clasp(s, p, None).await?;
        Ok::<_, PageError>(())
      })
    })
    .await
    .unwrap();
    session.close().await;

    let events = mouse_events(&frames);
    let dragged: Vec<_> = events
      .iter()
      .skip(2)
      .take_while(|e| e.0 == "mouseMoved")
      .collect();
    assert!(!dragged.is_empty());
    assert!(
      dragged.iter().all(|e| e.3 == "right" && e.4 == 2),
      "moves made while the button is down carry it: {dragged:?}"
    );
    let ups: Vec<_> = events.iter().filter(|e| e.0 == "mouseReleased").collect();
    assert_eq!(
      ups.len(),
      2,
      "the unclasp, then the release of the second clasp"
    );
    assert_eq!(
      (ups[0].1, ups[0].2, ups[0].3.as_str()),
      (100.0, 10.0, "right")
    );
    assert_eq!(ups[1].3, "left", "a pointer released mid-drag lets go");
  }

  #[tokio::test]
  async fn a_gesture_is_sent_as_standard_mouse_events() {
    let (target, frames) = fake_browser(Fake::Cooperative).await;
    let mut session = PageSession::open(&target).await.unwrap();

    let (glide, strike) = vellum::with_pointer(&mut session, 5.0, 6.0, |s, p| {
      Box::pin(async move {
        let glide = vellum::glide(s, p, 140.0, 215.0, Some(30.0)).await?;
        let strike = vellum::strike(s, p, None, Some(2)).await?;
        Ok::<_, PageError>((glide, strike))
      })
    })
    .await
    .expect("the gesture completes");
    session.close().await;

    assert!(glide.samples >= 4);
    assert!(
      (55.0..=110.0).contains(&strike.dwell_ms),
      "{}",
      strike.dwell_ms
    );
    let events = mouse_events(&frames);
    assert_eq!(events[0], ("mouseMoved".into(), 5.0, 6.0, String::new(), 0));
    let moves: Vec<_> = events.iter().filter(|e| e.0 == "mouseMoved").collect();
    assert_eq!(moves.len() as u64, glide.samples + 1);
    let last = moves.last().unwrap();
    assert_eq!(
      (last.1, last.2),
      (140.0, 215.0),
      "the glide ends on the target"
    );
    let presses: Vec<_> = events.iter().filter(|e| e.0 != "mouseMoved").collect();
    assert_eq!(
      presses
        .iter()
        .map(|e| (e.0.as_str(), e.1, e.2, e.3.as_str()))
        .collect::<Vec<_>>(),
      vec![
        ("mousePressed", 140.0, 215.0, "left"),
        ("mouseReleased", 140.0, 215.0, "left"),
        ("mousePressed", 140.0, 215.0, "left"),
        ("mouseReleased", 140.0, 215.0, "left"),
      ],
      "a double click is two presses where the pointer is"
    );
    let counts: Vec<u64> = frames
      .lock()
      .unwrap()
      .iter()
      .filter(|f| f["method"] == "Input.dispatchMouseEvent" && f["params"]["type"] != "mouseMoved")
      .map(|f| f["params"]["clickCount"].as_u64().unwrap())
      .collect();
    assert_eq!(counts, vec![1, 1, 2, 2]);
  }
}
