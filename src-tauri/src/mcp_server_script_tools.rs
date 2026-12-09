//! The `scripts` toolset: local automation scripts an AI writes, checks and
//! debugs on a running profile, then hands to the person to run. Scripts are
//! stored on this machine (`script_builder::store`) and run natively through
//! the same tools an agent calls (`script_builder::mcp_driver`).

use super::{McpError, McpServer, McpTool};
use crate::script_builder::service::{self, DebugRun};
use crate::script_builder::store::default_root;
use serde_json::{json, Value};

#[cfg(test)]
const SCRIPT_TOOLS: &[&str] = &[
  "list_scripts",
  "get_script",
  "get_script_schema",
  "create_script",
  "update_script",
  "delete_script",
  "validate_script",
  "debug_run_script",
  "run_script_batch",
  "get_script_batch_status",
  "list_script_batches",
  "abort_script_batch",
  "inspect_page_locators",
];

pub(super) fn tools() -> Vec<McpTool> {
  let tool = |name: &str, description: &str, input_schema: Value| McpTool {
    name: name.to_string(),
    description: description.to_string(),
    input_schema,
  };
  let script_id = json!({ "type": "string", "description": "The UUID of the script" });
  let script = json!({ "type": "object", "description": "The whole script, in the shape get_script_schema describes" });
  vec![
    tool(
      "list_scripts",
      "List the automation scripts saved on this computer: id, name, description, tags, node count, declared inputs, last edit.",
      json!({ "type": "object", "properties": {} }),
    ),
    tool(
      "get_script",
      "Read one script whole: its nodes, edges, inputs and defaults.",
      json!({ "type": "object", "properties": { "script_id": script_id }, "required": ["script_id"] }),
    ),
    tool(
      "get_script_schema",
      "How a script is written: node types and their fields, edge handles, template tokens ({{profile.*}}, {{vars.*}}, {{secrets.*}}, {{totp.*}}), defaults, and a small example. Read it before create_script.",
      json!({ "type": "object", "properties": {} }),
    ),
    tool(
      "create_script",
      "Save a new script. It is saved even when it does not validate, and the answer carries the validation report; fix the errors with update_script. Returns {script, validation}.",
      json!({ "type": "object", "properties": { "script": script }, "required": ["script"] }),
    ),
    tool(
      "update_script",
      "Replace a saved script with a new version (send the whole script, its id included). Returns {script, validation}.",
      json!({ "type": "object", "properties": { "script": script }, "required": ["script"] }),
    ),
    tool(
      "delete_script",
      "Delete a saved script.",
      json!({ "type": "object", "properties": { "script_id": script_id }, "required": ["script_id"] }),
    ),
    tool(
      "validate_script",
      "Check a script without saving or running it: a Start node, edges that point at nodes, handles each node has, no cycles without a way out, every target and template token well formed. Returns {valid, errors, warnings}.",
      json!({ "type": "object", "properties": { "script": script }, "required": ["script"] }),
    ),
    tool(
      "debug_run_script",
      "Run a saved script once on a profile whose browser is open on this computer, and return the trace: each node, how it ended, how long it took, and the edge the run followed. Typed text and secrets never appear in the trace. Stop before a node with breakpoint_node_id, or after a number of nodes with step_limit. Read the failing step, fix the script with update_script, run again.",
      json!({
        "type": "object",
        "properties": {
          "script_id": script_id,
          "profile_id": { "type": "string", "description": "The UUID of a running profile" },
          "vars": { "type": "object", "additionalProperties": { "type": "string" }, "description": "Values for {{vars.*}} tokens" },
          "breakpoint_node_id": { "type": "string", "description": "Stop before running this node" },
          "step_limit": { "type": "integer", "minimum": 1, "description": "Run at most this many nodes" }
        },
        "required": ["script_id", "profile_id"]
      }),
    ),
    tool(
      "run_script_batch",
      "Run a saved, valid script on many profiles of this computer in the background: a few at a time (concurrency, default 2, at most 10), each start after the first spaced by a random pause in [stagger_min_ms, stagger_max_ms]. A profile that is not running is launched unless launch=false; stop_after stops what the batch launched. A dataset (CSV text with a header line, or JSON rows) binds row i to profile i as {{row.<column>}}; row values of 4 characters or more are masked like secrets. Returns the batch status with its batch_id; follow it with get_script_batch_status.",
      json!({
        "type": "object",
        "properties": {
          "script_id": script_id,
          "profile_ids": { "type": "array", "items": { "type": "string" }, "minItems": 1, "maxItems": 500 },
          "vars": { "type": "object", "additionalProperties": { "type": "string" }, "description": "Values for {{vars.*}} on every profile" },
          "dataset": {
            "type": "object",
            "description": "{format: csv, text} or {format: json, rows: [object]}; at least one row per profile"
          },
          "concurrency": { "type": "integer", "minimum": 1, "maximum": 10 },
          "stagger_min_ms": { "type": "integer", "minimum": 0 },
          "stagger_max_ms": { "type": "integer", "minimum": 0, "maximum": 600000 },
          "launch": { "type": "boolean", "description": "Launch profiles that are not running (default true)" },
          "stop_after": { "type": "boolean", "description": "Stop the profiles this batch launched when their run ends (default false)" }
        },
        "required": ["script_id", "profile_ids"]
      }),
    ),
    tool(
      "get_script_batch_status",
      "Where a batch is: its state (running, finished, aborted), counts, and each profile's status and error. include_traces adds each profile's redacted run trace.",
      json!({
        "type": "object",
        "properties": {
          "batch_id": { "type": "string" },
          "include_traces": { "type": "boolean" }
        },
        "required": ["batch_id"]
      }),
    ),
    tool(
      "list_script_batches",
      "The batches of this app session, newest first, without traces.",
      json!({ "type": "object", "properties": {} }),
    ),
    tool(
      "abort_script_batch",
      "Abort a batch: runs in progress are cancelled and profiles that wait never start.",
      json!({
        "type": "object",
        "properties": { "batch_id": { "type": "string" } },
        "required": ["batch_id"]
      }),
    ),
    tool(
      "inspect_page_locators",
      "List the visible interactive elements of the page in a running profile with a ready-made target for each: a locator (role and name) and, when the element has an id or a name, a CSS selector. Paste a target into a click or type node. Field values are never read.",
      json!({
        "type": "object",
        "properties": {
          "profile_id": { "type": "string", "description": "The UUID of the running profile" },
          "limit": { "type": "integer", "minimum": 1, "maximum": 300, "description": "Most elements to list (default 150)" }
        },
        "required": ["profile_id"]
      }),
    ),
  ]
}

fn failed(err: String) -> McpError {
  super::profile_tools::failed(err)
}

fn script_arg(arguments: &Value) -> Result<crate::script_builder::model::ScriptGraph, McpError> {
  let script = arguments.get("script").cloned().ok_or_else(|| McpError {
    code: -32602,
    message: "Missing script".to_string(),
    data: None,
  })?;
  service::parse_graph(script).map_err(failed)
}

/// What `get_script_schema` answers. Kept next to the tools so a new node
/// type is described where it is offered.
pub(super) fn script_schema() -> Value {
  json!({
    "schema_version": crate::script_builder::model::SCHEMA_VERSION,
    "script": {
      "id": "UUID; leave empty in create_script",
      "name": "string, required",
      "description": "string, optional",
      "tags": "array of strings",
      "inputs": "array of {key, kind: variable|secret|dataset_column, required, description}",
      "nodes": "array of nodes; exactly one start node",
      "edges": "array of {id, source, source_handle: one of the source node type's handles (default next), target}",
      "defaults": "{node_timeout_ms (default 30000), max_steps (default 2000), humanize_typing (default true)}"
    },
    "node": {
      "id": "string, unique in the script",
      "type": "one of the node types below",
      "label": "optional display name",
      "disabled": "passed through by its next edge",
      "continue_on_error": "on failure follow next instead of ending the run",
      "timeout_ms": "overrides defaults.node_timeout_ms"
    },
    "node_types": {
      "start": { "fields": {}, "handles": ["next"] },
      "navigate": { "fields": { "url": "string, may hold tokens", "wait_until": "dom_content_loaded|load" }, "handles": ["next", "error"] },
      "click": { "fields": { "target": "target" }, "handles": ["next", "error"] },
      "type": { "fields": { "target": "target", "text": "string, may hold tokens", "clear_first": "boolean, default true" }, "handles": ["next", "error"] },
      "wait_for": { "fields": { "condition": "{text | selector, gone: boolean}" }, "handles": ["next", "error"] },
      "sleep": { "fields": { "min_ms": "integer", "max_ms": "integer" }, "handles": ["next"] },
      "if_else": { "fields": { "condition": "condition" }, "handles": ["true", "false", "error"] },
      "loop": { "fields": { "over": "{mode: count, times} | {mode: for_each, items: [string, may hold tokens]} | {mode: while, condition, max_iterations}; 1 to 10000 iterations" }, "handles": ["loop_body", "loop_done", "error"] },
      "try_catch": { "fields": {}, "handles": ["try", "catch", "next"] },
      "set_var": { "fields": { "name": "variable name", "value": "{kind: text, text (may hold tokens)} | {kind: random_int, min, max} | {kind: random_line, lines}" }, "handles": ["next", "error"] },
      "extract": { "fields": { "target": "target; leave out for the page's url or title", "source": "text|value|attribute|url|title", "attribute": "the attribute name when source is attribute", "into": "variable name", "sensitive": "boolean: mask the value like a secret" }, "handles": ["next", "error"] },
      "press_key": { "fields": { "key": "Enter, Tab, Escape, arrows, ... or one character", "modifiers": "array of alt|ctrl|meta|shift" }, "handles": ["next", "error"] },
      "scroll": { "fields": { "direction": "down|up|left|right (default down)", "pages": "viewports, 0.1 to 10 (default 1)" }, "handles": ["next", "error"] },
      "screenshot": { "fields": { "full_page": "boolean" }, "handles": ["next", "error"] },
      "hold": { "fields": { "target": "target", "duration_ms": "100 to 30000 (default 3000)" }, "handles": ["next", "error"] },
      "totp_code": { "fields": { "label": "the label of one of the profile's 2FA keys", "into": "variable name; the code is masked like a secret" }, "handles": ["next", "error"] },
      "sub_flow": { "fields": { "script_id": "the id of another stored script (list_scripts)", "vars": "object of variable name -> value (may hold tokens), the sub-flow's {{vars.*}}" }, "handles": ["next", "error"] }
    },
    "sub_flows": "A sub_flow runs another stored script on the same page and goes on by next; its failure is the node's, with the inner code. Sub-flows nest at most 8 deep and spend the caller's max_steps; values a sub-flow stores stay in it. The trace step carries the sub-flow's own trace as sub_run.",
    "variables": "set_var, extract and totp_code store a value under {{vars.<name>}} for the rest of the run, over an input of the same name. A variable name has letters, digits and _, not starting with a digit. Values never appear in a trace; a screenshot's trace step names the file it saved.",
    "branches": "A path ends at a node with no edge to follow. The end of a loop_body path runs the loop again; the end of a try or catch path goes on by the try_catch's next. A node that fails on the try path with no error edge sends the run to catch. A branch path must not join what follows its loop or try_catch, and the graph has no cycles.",
    "condition": "{kind: element, target} | {kind: text, text} | {kind: url_contains, value} | {kind: compare, left, op: equals|not_equals|contains|matches, right}, plus negate: boolean. Texts may hold tokens; matches takes a regular expression. A page test answers at once, it never waits.",
    "target": "{locator: {role, name, nameContains, text, textContains, attributes: [{name, value}]}} (preferred) or {selector: CSS}; exactly one. inspect_page_locators suggests them.",
    "tokens": {
      "{{profile.id}} {{profile.name}}": "the profile the run is on",
      "{{vars.<key>}}": "a value given to the run, or stored by set_var, extract or totp_code",
      "{{secrets.<name>}}": "a secret stored for the profile in Deiden; never shown to you",
      "{{totp.<label>}}": "the current code of the profile's 2FA key with that label",
      "{{loop.index}} {{loop.item}}": "the innermost loop's iteration (from 0) and, in a for_each loop, its item"
    },
    "example": {
      "id": "",
      "name": "Sign in",
      "nodes": [
        { "id": "start", "type": "start" },
        { "id": "open", "type": "navigate", "url": "https://example.com/login" },
        { "id": "user", "type": "type", "target": { "locator": { "role": "textbox", "name": "Email" } }, "text": "{{vars.email}}" },
        { "id": "pass", "type": "type", "target": { "selector": "#password" }, "text": "{{secrets.password}}" },
        { "id": "submit", "type": "click", "target": { "locator": { "role": "button", "name": "Sign in" } } },
        { "id": "done", "type": "wait_for", "condition": { "text": "Welcome" } }
      ],
      "edges": [
        { "id": "e1", "source": "start", "target": "open" },
        { "id": "e2", "source": "open", "target": "user" },
        { "id": "e3", "source": "user", "target": "pass" },
        { "id": "e4", "source": "pass", "target": "submit" },
        { "id": "e5", "source": "submit", "target": "done" }
      ]
    }
  })
}

/// Lists elements without reading any field's value, so a password the
/// person typed is never part of the answer.
const LOCATOR_SUGGESTIONS_JS: &str = r#"(() => {
  const LIMIT = __LIMIT__;
  const roleOf = (el) => {
    const explicit = el.getAttribute('role');
    if (explicit) return explicit;
    const tag = el.tagName;
    if (tag === 'A') return 'link';
    if (tag === 'BUTTON') return 'button';
    if (tag === 'SELECT') return 'comboBoxSelect';
    if (tag === 'TEXTAREA') return 'textbox';
    if (tag === 'INPUT') {
      const type = (el.getAttribute('type') || 'text').toLowerCase();
      if (type === 'checkbox') return 'checkBox';
      if (type === 'radio') return 'radio';
      if (['submit', 'button', 'reset', 'image'].includes(type)) return 'button';
      return 'textbox';
    }
    return tag.toLowerCase();
  };
  const clean = (s) => (s || '').replace(/\s+/g, ' ').trim().slice(0, 80);
  const nameOf = (el) => {
    const label = el.getAttribute('aria-label') || (el.labels && el.labels[0] && el.labels[0].innerText)
      || el.getAttribute('placeholder') || el.getAttribute('title') || el.getAttribute('alt');
    if (label) return clean(label);
    if (el.tagName === 'INPUT' || el.tagName === 'TEXTAREA' || el.tagName === 'SELECT') return '';
    return clean(el.innerText);
  };
  const out = [];
  const nodes = document.querySelectorAll('a[href], button, input:not([type=hidden]), select, textarea, [role], [contenteditable="true"]');
  for (const el of nodes) {
    const box = el.getBoundingClientRect();
    if (box.width === 0 && box.height === 0) continue;
    const style = getComputedStyle(el);
    if (style.visibility === 'hidden' || style.display === 'none') continue;
    const role = roleOf(el);
    const name = nameOf(el);
    let selector = null;
    if (el.id) selector = '#' + CSS.escape(el.id);
    else if (el.getAttribute('name')) selector = el.tagName.toLowerCase() + '[name="' + el.getAttribute('name').replace(/"/g, '\\"') + '"]';
    const entry = { role };
    if (name) entry.locator = { role, name };
    if (selector) entry.selector = selector;
    if (entry.locator || entry.selector) out.push(entry);
    if (out.length >= LIMIT) break;
  }
  return JSON.stringify(out);
})()"#;

impl McpServer {
  /// Runs one of [`tools`], or `None` for any other name.
  pub(super) async fn dispatch_script_tool(
    &self,
    name: &str,
    arguments: &Value,
  ) -> Option<Result<Value, McpError>> {
    let root = default_root();
    Some(match name {
      "list_scripts" => service::list(&root)
        .map_err(failed)
        .and_then(|list| Self::json_content(&list)),
      "get_script" => Self::require_str(arguments, "script_id").and_then(|id| {
        service::get(&root, id)
          .map_err(failed)
          .and_then(|graph| Self::json_content(&graph))
      }),
      "get_script_schema" => Self::json_content(&script_schema()),
      "create_script" => script_arg(arguments).and_then(|mut graph| {
        graph.id = String::new();
        service::save(&root, graph, false)
          .map_err(failed)
          .and_then(|saved| Self::json_content(&saved))
      }),
      "update_script" => script_arg(arguments).and_then(|graph| {
        if graph.id.trim().is_empty() {
          return Err(McpError {
            code: -32602,
            message: "script.id is required; use create_script for a new script".to_string(),
            data: None,
          });
        }
        service::save(&root, graph, true)
          .map_err(failed)
          .and_then(|saved| Self::json_content(&saved))
      }),
      "delete_script" => Self::require_str(arguments, "script_id").and_then(|id| {
        service::delete(&root, id).map_err(failed)?;
        Self::json_content(&json!({ "deleted": id }))
      }),
      "validate_script" => {
        script_arg(arguments).and_then(|graph| Self::json_content(&service::validate(&graph)))
      }
      "debug_run_script" => self.handle_debug_run_script(&root, arguments).await,
      "inspect_page_locators" => self.handle_inspect_page_locators(arguments).await,
      "run_script_batch" => serde_json::from_value(arguments.clone())
        .map_err(|e| McpError {
          code: -32602,
          message: format!("invalid batch request: {e}"),
          data: None,
        })
        .and_then(|request| service::start_batch(&root, request).map_err(failed))
        .and_then(|status| Self::json_content(&status)),
      "get_script_batch_status" => Self::require_str(arguments, "batch_id").and_then(|id| {
        let traces = arguments
          .get("include_traces")
          .and_then(Value::as_bool)
          .unwrap_or(false);
        service::batch_status(id, traces)
          .map_err(failed)
          .and_then(|status| Self::json_content(&status))
      }),
      "list_script_batches" => Self::json_content(&crate::script_builder::batch::list()),
      "abort_script_batch" => Self::require_str(arguments, "batch_id").and_then(|id| {
        service::abort_batch(id)
          .map_err(failed)
          .and_then(|status| Self::json_content(&status))
      }),
      _ => return None,
    })
  }

  async fn handle_debug_run_script(
    &self,
    root: &std::path::Path,
    arguments: &Value,
  ) -> Result<Value, McpError> {
    let script_id = Self::require_str(arguments, "script_id")?;
    let profile_id = Self::require_str(arguments, "profile_id")?;
    let vars = match arguments.get("vars") {
      None | Some(Value::Null) => Default::default(),
      Some(value) => serde_json::from_value(value.clone()).map_err(|_| McpError {
        code: -32602,
        message: "vars must be an object of strings".to_string(),
        data: None,
      })?,
    };
    let run = DebugRun {
      vars,
      breakpoint_node_id: arguments
        .get("breakpoint_node_id")
        .and_then(Value::as_str)
        .map(str::to_string),
      step_limit: arguments
        .get("step_limit")
        .and_then(Value::as_u64)
        .map(|n| n.min(u32::MAX as u64) as u32),
    };
    let trace = service::debug_run(root, script_id, profile_id, run)
      .await
      .map_err(failed)?;
    Self::json_content(&trace)
  }

  async fn handle_inspect_page_locators(&self, arguments: &Value) -> Result<Value, McpError> {
    let profile_id = Self::require_str(arguments, "profile_id")?;
    let limit = arguments
      .get("limit")
      .and_then(Value::as_u64)
      .unwrap_or(150)
      .clamp(1, 300);
    let expression = LOCATOR_SUGGESTIONS_JS.replace("__LIMIT__", &limit.to_string());
    let answer = self
      .call_tool_internal(
        "evaluate_javascript",
        json!({ "profile_id": profile_id, "expression": expression }),
      )
      .await
      .map_err(|(code, message)| McpError {
        code: -32000,
        data: code.map(|code| json!({ "code": code })),
        message,
      })?;
    let value = answer
      .pointer("/structuredContent/value")
      .and_then(Value::as_str)
      .unwrap_or("[]");
    let elements: Value = serde_json::from_str(value).unwrap_or(json!([]));
    Self::json_content(&json!({ "elements": elements }))
  }
}

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn every_script_tool_is_listed_once_and_the_example_validates() {
    let names: Vec<String> = tools().into_iter().map(|t| t.name).collect();
    assert_eq!(names, SCRIPT_TOOLS);
    let example: crate::script_builder::model::ScriptGraph =
      serde_json::from_value(script_schema()["example"].clone()).unwrap();
    let report = crate::script_builder::validator::validate(&example);
    assert!(report.valid, "{report:?}");
  }

  #[test]
  fn locator_listing_never_reads_a_value() {
    assert!(!LOCATOR_SUGGESTIONS_JS.contains(".value"));
  }
}
