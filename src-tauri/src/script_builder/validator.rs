//! Structural checks on a `ScriptGraph` that need no browser: run by
//! `validate_script` (MCP and the editor) and before every run.
//!
//! Errors make a script unrunnable. Warnings point at something likely wrong
//! that still runs (an unreachable node, an input nobody uses).

use super::model::{
  handle, is_var_name, CompareOp, Condition, ConditionTest, ExtractSource, LoopOver, NodeKind,
  ScriptGraph, TargetSpec, VarValue, HOLD_MS, MAX_LOOP_ITERATIONS, SCROLL_PAGES,
};
use serde::Serialize;
use std::collections::{HashMap, HashSet};

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Issue {
  /// A stable machine code, e.g. `MISSING_START`.
  pub code: &'static str,
  /// The node or edge the issue is about, when there is one.
  #[serde(skip_serializing_if = "Option::is_none")]
  pub node_id: Option<String>,
  #[serde(skip_serializing_if = "Option::is_none")]
  pub edge_id: Option<String>,
  pub message: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize)]
pub struct Report {
  pub valid: bool,
  pub errors: Vec<Issue>,
  pub warnings: Vec<Issue>,
}

impl Report {
  fn error(&mut self, code: &'static str, node: Option<&str>, edge: Option<&str>, message: String) {
    self.errors.push(Issue {
      code,
      node_id: node.map(str::to_string),
      edge_id: edge.map(str::to_string),
      message,
    });
  }

  fn warning(&mut self, code: &'static str, node: Option<&str>, message: String) {
    self.warnings.push(Issue {
      code,
      node_id: node.map(str::to_string),
      edge_id: None,
      message,
    });
  }

  pub fn has_error(&self, code: &str) -> bool {
    self.errors.iter().any(|issue| issue.code == code)
  }

  pub fn has_warning(&self, code: &str) -> bool {
    self.warnings.iter().any(|issue| issue.code == code)
  }
}

pub fn validate(graph: &ScriptGraph) -> Report {
  let mut report = Report::default();

  if graph.name.trim().is_empty() {
    report.error(
      "EMPTY_NAME",
      None,
      None,
      "The script has no name".to_string(),
    );
  }

  let mut ids = HashSet::new();
  for node in &graph.nodes {
    if node.id.trim().is_empty() {
      report.error(
        "EMPTY_NODE_ID",
        None,
        None,
        "A node has an empty id".to_string(),
      );
    } else if !ids.insert(node.id.as_str()) {
      report.error(
        "DUPLICATE_NODE_ID",
        Some(&node.id),
        None,
        format!("Two nodes share the id {:?}", node.id),
      );
    }
  }

  let starts: Vec<_> = graph
    .nodes
    .iter()
    .filter(|node| matches!(node.kind, NodeKind::Start))
    .collect();
  match starts.len() {
    0 => report.error(
      "MISSING_START",
      None,
      None,
      "The script needs one start node".to_string(),
    ),
    1 => {}
    _ => {
      for extra in &starts[1..] {
        report.error(
          "MULTIPLE_START",
          Some(&extra.id),
          None,
          "A script has exactly one start node".to_string(),
        );
      }
    }
  }

  for node in &graph.nodes {
    check_fields(&mut report, &node.id, &node.kind);
    if matches!(&node.kind, NodeKind::SubFlow { script_id, .. } if !graph.id.is_empty() && *script_id == graph.id)
    {
      report.error(
        "SUB_FLOW_SELF",
        Some(&node.id),
        None,
        "A script cannot run itself as a sub-flow".to_string(),
      );
    }
    if node.timeout_ms == Some(0) {
      report.error(
        "INVALID_TIMEOUT",
        Some(&node.id),
        None,
        "timeout_ms must be above 0".to_string(),
      );
    }
  }

  check_edges(&mut report, graph);

  if graph.defaults.max_steps == 0 {
    report.error(
      "INVALID_MAX_STEPS",
      None,
      None,
      "defaults.max_steps must be above 0".to_string(),
    );
  }
  if graph.defaults.node_timeout_ms == 0 {
    report.error(
      "INVALID_TIMEOUT",
      None,
      None,
      "defaults.node_timeout_ms must be above 0".to_string(),
    );
  }

  if let Some(start) = starts.first() {
    check_reachability(&mut report, graph, &start.id);
  }
  check_branches(&mut report, graph);

  report.valid = report.errors.is_empty();
  report
}

fn check_fields(report: &mut Report, id: &str, kind: &NodeKind) {
  match kind {
    NodeKind::Start => {}
    NodeKind::Navigate { url, .. } => {
      let url = url.trim();
      if url.is_empty() {
        report.error(
          "MISSING_URL",
          Some(id),
          None,
          "navigate needs a url".to_string(),
        );
      } else if !url.starts_with("{{")
        && !url.starts_with("http://")
        && !url.starts_with("https://")
        && !url.starts_with("about:")
      {
        report.error(
          "INVALID_URL",
          Some(id),
          None,
          "url must start with http://, https://, about: or a {{token}}".to_string(),
        );
      }
    }
    NodeKind::Click { target } => check_target(report, id, target),
    NodeKind::Type { target, .. } => check_target(report, id, target),
    NodeKind::WaitFor { condition } => {
      let has_text = condition.text.as_deref().is_some_and(|t| !t.is_empty());
      let has_selector = condition.selector.as_deref().is_some_and(|s| !s.is_empty());
      if has_text == has_selector {
        report.error(
          "INVALID_WAIT_CONDITION",
          Some(id),
          None,
          "wait_for needs exactly one of text or selector".to_string(),
        );
      }
    }
    NodeKind::Sleep { min_ms, max_ms } => {
      if min_ms > max_ms {
        report.error(
          "INVALID_SLEEP_RANGE",
          Some(id),
          None,
          "sleep needs min_ms <= max_ms".to_string(),
        );
      }
    }
    NodeKind::IfElse { condition } => check_condition(report, id, condition),
    NodeKind::Loop { over } => {
      let count = match over {
        LoopOver::Count { times } => *times as usize,
        LoopOver::ForEach { items } => items.len(),
        LoopOver::While {
          condition,
          max_iterations,
        } => {
          check_condition(report, id, condition);
          *max_iterations as usize
        }
      };
      if count == 0 || count > MAX_LOOP_ITERATIONS as usize {
        report.error(
          "INVALID_LOOP_COUNT",
          Some(id),
          None,
          format!("a loop runs 1 to {MAX_LOOP_ITERATIONS} times (times, items or max_iterations)"),
        );
      }
    }
    NodeKind::TryCatch => {}
    NodeKind::SetVar { name, value } => {
      check_var_name(report, id, name);
      let bad = match value {
        VarValue::Text { .. } => None,
        VarValue::RandomInt { min, max } => (min > max).then_some("random_int needs min <= max"),
        VarValue::RandomLine { lines } => lines
          .is_empty()
          .then_some("random_line needs at least one line"),
      };
      if let Some(message) = bad {
        report.error("INVALID_VALUE", Some(id), None, message.to_string());
      }
    }
    NodeKind::Extract {
      target,
      source,
      attribute,
      into,
      ..
    } => {
      check_var_name(report, id, into);
      match (source, target) {
        (ExtractSource::Title, Some(_)) => report.error(
          "INVALID_EXTRACT",
          Some(id),
          None,
          "title is read from the page; leave target out".to_string(),
        ),
        (ExtractSource::Text | ExtractSource::Value | ExtractSource::Attribute, None) => report
          .error(
            "INVALID_EXTRACT",
            Some(id),
            None,
            "this source reads an element; give a target".to_string(),
          ),
        (_, Some(target)) => check_target(report, id, target),
        (_, None) => {}
      }
      let has_attribute = attribute.as_deref().is_some_and(|a| !a.trim().is_empty());
      if has_attribute != (*source == ExtractSource::Attribute) {
        report.error(
          "INVALID_EXTRACT",
          Some(id),
          None,
          "attribute is given exactly when source is attribute".to_string(),
        );
      }
    }
    NodeKind::PressKey { key, .. } => {
      if key.trim().is_empty() {
        report.error(
          "MISSING_KEY",
          Some(id),
          None,
          "press_key needs a key".to_string(),
        );
      }
    }
    NodeKind::Scroll { pages, .. } => {
      if !SCROLL_PAGES.contains(pages) {
        report.error(
          "INVALID_SCROLL",
          Some(id),
          None,
          "pages must be from 0.1 to 10".to_string(),
        );
      }
    }
    NodeKind::Screenshot { .. } => {}
    NodeKind::Hold {
      target,
      duration_ms,
    } => {
      check_target(report, id, target);
      if !HOLD_MS.contains(duration_ms) {
        report.error(
          "INVALID_HOLD",
          Some(id),
          None,
          "duration_ms must be from 100 to 30000".to_string(),
        );
      }
    }
    NodeKind::SubFlow { script_id, vars } => {
      if script_id.trim().is_empty() {
        report.error(
          "MISSING_SCRIPT_ID",
          Some(id),
          None,
          "sub_flow needs the id of a stored script".to_string(),
        );
      }
      for name in vars.keys() {
        check_var_name(report, id, name);
      }
    }
    NodeKind::TotpCode { label, into } => {
      check_var_name(report, id, into);
      if label.trim().is_empty() || label.contains("{{") || label.contains("}}") {
        report.error(
          "INVALID_TOTP_LABEL",
          Some(id),
          None,
          "totp_code needs the label of one of the profile's 2FA keys".to_string(),
        );
      }
    }
  }
}

fn check_var_name(report: &mut Report, id: &str, name: &str) {
  if !is_var_name(name) {
    report.error(
      "INVALID_VAR_NAME",
      Some(id),
      None,
      "a variable name has letters, digits and _, and does not start with a digit".to_string(),
    );
  }
}

fn check_condition(report: &mut Report, id: &str, condition: &Condition) {
  let empty = |text: &str| text.trim().is_empty();
  match &condition.test {
    ConditionTest::Element { target } => check_target(report, id, target),
    ConditionTest::Text { text: value } | ConditionTest::UrlContains { value } if empty(value) => {
      report.error(
        "INVALID_CONDITION",
        Some(id),
        None,
        "the condition needs a non-empty text or value".to_string(),
      )
    }
    ConditionTest::Text { .. } | ConditionTest::UrlContains { .. } => {}
    ConditionTest::Compare { op, right, .. } => {
      if *op == CompareOp::Matches
        && !right.contains("{{")
        && regex_lite::Regex::new(right).is_err()
      {
        report.error(
          "INVALID_CONDITION",
          Some(id),
          None,
          "right is not a valid regular expression".to_string(),
        );
      }
    }
  }
}

fn check_target(report: &mut Report, id: &str, target: &TargetSpec) {
  let has_locator = target.locator.as_ref().is_some_and(|l| !l.is_empty());
  let has_selector = target
    .selector
    .as_deref()
    .is_some_and(|s| !s.trim().is_empty());
  if has_locator == has_selector {
    report.error(
      "INVALID_TARGET",
      Some(id),
      None,
      "target needs exactly one of locator or selector".to_string(),
    );
  }
}

fn check_edges(report: &mut Report, graph: &ScriptGraph) {
  let kinds: HashMap<&str, &NodeKind> = graph
    .nodes
    .iter()
    .map(|node| (node.id.as_str(), &node.kind))
    .collect();
  let mut edge_ids = HashSet::new();
  let mut used_handles = HashSet::new();

  for edge in &graph.edges {
    if !edge_ids.insert(edge.id.as_str()) {
      report.error(
        "DUPLICATE_EDGE_ID",
        None,
        Some(&edge.id),
        format!("Two edges share the id {:?}", edge.id),
      );
    }
    let Some(source_kind) = kinds.get(edge.source.as_str()) else {
      report.error(
        "UNKNOWN_EDGE_SOURCE",
        None,
        Some(&edge.id),
        format!("Edge leaves a node that does not exist: {:?}", edge.source),
      );
      continue;
    };
    match kinds.get(edge.target.as_str()) {
      None => report.error(
        "UNKNOWN_EDGE_TARGET",
        Some(&edge.source),
        Some(&edge.id),
        format!(
          "Edge points to a node that does not exist: {:?}",
          edge.target
        ),
      ),
      Some(NodeKind::Start) => report.error(
        "EDGE_INTO_START",
        Some(&edge.source),
        Some(&edge.id),
        "No edge may enter the start node".to_string(),
      ),
      Some(_) => {}
    }
    if !source_kind.handles().contains(&edge.handle()) {
      report.error(
        "INVALID_HANDLE",
        Some(&edge.source),
        Some(&edge.id),
        format!(
          "A {} node has no {:?} output (it has: {})",
          source_kind.name(),
          edge.handle(),
          source_kind.handles().join(", ")
        ),
      );
    }
    if !used_handles.insert((edge.source.as_str(), edge.handle())) {
      report.error(
        "DUPLICATE_HANDLE",
        Some(&edge.source),
        Some(&edge.id),
        format!("The {:?} output already has an edge", edge.handle()),
      );
    }
    if edge.source == edge.target {
      report.error(
        "SELF_LOOP",
        Some(&edge.source),
        Some(&edge.id),
        "A node cannot lead to itself".to_string(),
      );
    }
  }

  if has_cycle(graph) {
    report.error(
      "CYCLE",
      None,
      None,
      "The graph has a cycle; repeat work with a loop node, whose body path returns to it when it ends"
        .to_string(),
    );
  }
}

/// Iterative three-colour DFS over the edges whose ends exist.
fn has_cycle(graph: &ScriptGraph) -> bool {
  let mut adjacency: HashMap<&str, Vec<&str>> = HashMap::new();
  for edge in &graph.edges {
    adjacency
      .entry(edge.source.as_str())
      .or_default()
      .push(edge.target.as_str());
  }
  #[derive(Clone, Copy, PartialEq)]
  enum Mark {
    Open,
    Done,
  }
  let mut marks: HashMap<&str, Mark> = HashMap::new();
  for node in &graph.nodes {
    if marks.contains_key(node.id.as_str()) {
      continue;
    }
    let mut stack: Vec<(&str, usize)> = vec![(node.id.as_str(), 0)];
    marks.insert(node.id.as_str(), Mark::Open);
    while let Some((current, next_child)) = stack.pop() {
      let children = adjacency.get(current).map(Vec::as_slice).unwrap_or(&[]);
      if let Some(&child) = children.get(next_child) {
        stack.push((current, next_child + 1));
        match marks.get(child) {
          Some(Mark::Open) => return true,
          Some(Mark::Done) => {}
          None => {
            marks.insert(child, Mark::Open);
            stack.push((child, 0));
          }
        }
      } else {
        marks.insert(current, Mark::Done);
      }
    }
  }
  false
}

fn reachable_from<'a>(graph: &'a ScriptGraph, from: Option<&'a str>) -> HashSet<&'a str> {
  let mut seen = HashSet::new();
  let mut queue: Vec<&str> = from.into_iter().collect();
  while let Some(id) = queue.pop() {
    if seen.insert(id) {
      queue.extend(graph.edges_from(id).map(|edge| edge.target.as_str()));
    }
  }
  seen
}

/// A branch's path must stay inside it: the end of a loop body returns to the
/// loop, so a body node that also comes after the loop would run in the wrong
/// place. The same holds for a try_catch's `try` and `catch` paths and what
/// follows it.
fn check_branches(report: &mut Report, graph: &ScriptGraph) {
  for node in &graph.nodes {
    let (inside, outside, what): (&[&str], &str, &str) = match node.kind {
      NodeKind::Loop { .. } => (&[handle::LOOP_BODY], handle::LOOP_DONE, "loop body"),
      NodeKind::TryCatch => (
        &[handle::TRY, handle::CATCH],
        handle::NEXT,
        "try and catch paths",
      ),
      _ => continue,
    };
    let mut branch = HashSet::new();
    for inside in inside {
      branch.extend(reachable_from(graph, graph.target_of(&node.id, inside)));
    }
    if branch.is_empty() {
      report.warning(
        "EMPTY_BRANCH",
        Some(&node.id),
        format!("The {what} of {:?} hold no node", node.id),
      );
      continue;
    }
    let after = reachable_from(graph, graph.target_of(&node.id, outside));
    let mut shared: Vec<&str> = branch.intersection(&after).copied().collect();
    shared.sort_unstable();
    if let Some(first) = shared.first() {
      report.error(
        "BRANCH_LEAKS",
        Some(&node.id),
        None,
        format!(
          "Node {first:?} is on the {what} of {:?} and also after it; end the branch path instead of joining it to what follows",
          node.id
        ),
      );
    }
  }
}

fn check_reachability(report: &mut Report, graph: &ScriptGraph, start: &str) {
  let mut seen: HashSet<&str> = HashSet::from([start]);
  let mut queue = vec![start];
  while let Some(id) = queue.pop() {
    for edge in graph.edges_from(id) {
      if seen.insert(edge.target.as_str()) {
        queue.push(edge.target.as_str());
      }
    }
  }
  for node in &graph.nodes {
    if !seen.contains(node.id.as_str()) {
      report.warning(
        "UNREACHABLE_NODE",
        Some(&node.id),
        format!("Node {:?} is never reached from start", node.id),
      );
    }
  }
  if graph.target_of(start, handle::NEXT).is_none() {
    report.warning(
      "EMPTY_SCRIPT",
      Some(start),
      "The start node leads nowhere, so a run does nothing".to_string(),
    );
  }
}

#[cfg(test)]
mod tests {
  use super::*;
  use crate::script_builder::model::*;

  fn chain(kinds: Vec<(&str, NodeKind)>) -> ScriptGraph {
    let mut graph = ScriptGraph::new("test");
    let mut previous = "start".to_string();
    for (index, (id, kind)) in kinds.into_iter().enumerate() {
      graph.nodes.push(ScriptNode::new(id, kind));
      graph.edges.push(ScriptEdge::new(
        format!("e{index}"),
        previous.clone(),
        None,
        id,
      ));
      previous = id.to_string();
    }
    graph
  }

  fn sleep() -> NodeKind {
    NodeKind::Sleep {
      min_ms: 1,
      max_ms: 2,
    }
  }

  fn click_css(css: &str) -> NodeKind {
    NodeKind::Click {
      target: TargetSpec::selector(css),
    }
  }

  #[test]
  fn a_well_formed_chain_is_valid() {
    let graph = chain(vec![
      (
        "open",
        NodeKind::Navigate {
          url: "https://example.com".to_string(),
          wait_until: WaitUntil::Load,
        },
      ),
      (
        "wait",
        NodeKind::WaitFor {
          condition: WaitCondition {
            text: Some("Welcome".to_string()),
            selector: None,
            gone: false,
          },
        },
      ),
      ("go", click_css("#go")),
      ("nap", sleep()),
    ]);
    let report = validate(&graph);
    assert!(report.valid, "{report:?}");
    assert!(report.warnings.is_empty(), "{report:?}");
  }

  #[test]
  fn start_must_exist_exactly_once() {
    let mut graph = chain(vec![("nap", sleep())]);
    graph.nodes.retain(|n| n.id != "start");
    graph.edges.clear();
    assert!(validate(&graph).has_error("MISSING_START"));

    let mut graph = chain(vec![("nap", sleep())]);
    graph.nodes.push(ScriptNode::new("start2", NodeKind::Start));
    assert!(validate(&graph).has_error("MULTIPLE_START"));
  }

  #[test]
  fn node_and_edge_ids_are_unique() {
    let mut graph = chain(vec![("a", sleep()), ("b", sleep())]);
    graph.nodes[2].id = "a".to_string();
    assert!(validate(&graph).has_error("DUPLICATE_NODE_ID"));

    let mut graph = chain(vec![("a", sleep()), ("b", sleep())]);
    graph.edges[1].id = graph.edges[0].id.clone();
    assert!(validate(&graph).has_error("DUPLICATE_EDGE_ID"));
  }

  #[test]
  fn edges_must_join_existing_nodes() {
    let mut graph = chain(vec![("a", sleep())]);
    graph.edges.push(ScriptEdge::new("x", "ghost", None, "a"));
    assert!(validate(&graph).has_error("UNKNOWN_EDGE_SOURCE"));

    let mut graph = chain(vec![("a", sleep())]);
    graph.edges[0].target = "ghost".to_string();
    assert!(validate(&graph).has_error("UNKNOWN_EDGE_TARGET"));
  }

  #[test]
  fn nothing_enters_start() {
    let mut graph = chain(vec![("a", click_css("#a"))]);
    graph
      .edges
      .push(ScriptEdge::new("back", "a", Some("error"), "start"));
    assert!(validate(&graph).has_error("EDGE_INTO_START"));
  }

  #[test]
  fn an_edge_leaves_by_a_handle_the_node_has() {
    let mut graph = chain(vec![("a", sleep()), ("b", click_css("#b"))]);
    graph.edges[1].source_handle = Some("error".to_string());
    let report = validate(&graph);
    assert!(
      report.has_error("INVALID_HANDLE"),
      "sleep has no error output"
    );

    let mut graph = chain(vec![("a", click_css("#a")), ("b", sleep()), ("c", sleep())]);
    graph
      .edges
      .push(ScriptEdge::new("dup", "a", Some("next"), "c"));
    assert!(validate(&graph).has_error("DUPLICATE_HANDLE"));
  }

  #[test]
  fn the_error_handle_is_allowed_on_browser_nodes() {
    let mut graph = chain(vec![("a", click_css("#a")), ("b", sleep())]);
    graph.nodes.push(ScriptNode::new("recover", sleep()));
    graph
      .edges
      .push(ScriptEdge::new("err", "a", Some("error"), "recover"));
    let report = validate(&graph);
    assert!(report.valid, "{report:?}");
  }

  #[test]
  fn cycles_and_self_loops_are_refused() {
    let mut graph = chain(vec![("a", sleep()), ("b", click_css("#b"))]);
    graph
      .edges
      .push(ScriptEdge::new("back", "b", Some("error"), "a"));
    assert!(validate(&graph).has_error("CYCLE"));

    let mut graph = chain(vec![("a", click_css("#a"))]);
    graph
      .edges
      .push(ScriptEdge::new("me", "a", Some("error"), "a"));
    let report = validate(&graph);
    assert!(report.has_error("SELF_LOOP"));
    assert!(report.has_error("CYCLE"));
  }

  #[test]
  fn required_fields_are_checked() {
    let cases: Vec<(NodeKind, &str)> = vec![
      (
        NodeKind::Navigate {
          url: " ".to_string(),
          wait_until: WaitUntil::default(),
        },
        "MISSING_URL",
      ),
      (
        NodeKind::Navigate {
          url: "javascript:alert(1)".to_string(),
          wait_until: WaitUntil::default(),
        },
        "INVALID_URL",
      ),
      (
        NodeKind::Click {
          target: TargetSpec::default(),
        },
        "INVALID_TARGET",
      ),
      (
        NodeKind::Type {
          target: TargetSpec {
            locator: Some(Locator {
              role: Some("button".to_string()),
              ..Locator::default()
            }),
            selector: Some("#both".to_string()),
          },
          text: "x".to_string(),
          clear_first: true,
        },
        "INVALID_TARGET",
      ),
      (
        NodeKind::WaitFor {
          condition: WaitCondition {
            text: None,
            selector: None,
            gone: false,
          },
        },
        "INVALID_WAIT_CONDITION",
      ),
      (
        NodeKind::Sleep {
          min_ms: 5,
          max_ms: 1,
        },
        "INVALID_SLEEP_RANGE",
      ),
    ];
    for (kind, code) in cases {
      let graph = chain(vec![("n", kind)]);
      let report = validate(&graph);
      assert!(report.has_error(code), "expected {code}: {report:?}");
      assert!(!report.valid);
    }
  }

  #[test]
  fn a_url_may_be_a_template_token() {
    let graph = chain(vec![(
      "open",
      NodeKind::Navigate {
        url: "{{vars.start_url}}".to_string(),
        wait_until: WaitUntil::default(),
      },
    )]);
    assert!(validate(&graph).valid);
  }

  #[test]
  fn unreachable_nodes_and_empty_scripts_only_warn() {
    let mut graph = chain(vec![("a", sleep())]);
    graph.nodes.push(ScriptNode::new("island", sleep()));
    let report = validate(&graph);
    assert!(report.valid);
    assert!(report.has_warning("UNREACHABLE_NODE"));

    let report = validate(&ScriptGraph::new("empty"));
    assert!(report.valid);
    assert!(report.has_warning("EMPTY_SCRIPT"));
  }

  #[test]
  fn limits_must_be_positive() {
    let mut graph = chain(vec![("a", sleep())]);
    graph.defaults.max_steps = 0;
    graph.nodes[1].timeout_ms = Some(0);
    let report = validate(&graph);
    assert!(report.has_error("INVALID_MAX_STEPS"));
    assert!(report.has_error("INVALID_TIMEOUT"));
  }

  fn wired(nodes: Vec<(&str, NodeKind)>, edges: &[(&str, &str, &str)]) -> ScriptGraph {
    let mut graph = ScriptGraph::new("flow");
    for (id, kind) in nodes {
      graph.nodes.push(ScriptNode::new(id, kind));
    }
    for (index, (source, handle, target)) in edges.iter().enumerate() {
      graph.edges.push(ScriptEdge::new(
        format!("e{index}"),
        *source,
        Some(handle),
        *target,
      ));
    }
    graph
  }

  fn count(times: u32) -> NodeKind {
    NodeKind::Loop {
      over: LoopOver::Count { times },
    }
  }

  fn exists(css: &str) -> Condition {
    Condition {
      test: ConditionTest::Element {
        target: TargetSpec::selector(css),
      },
      negate: false,
    }
  }

  #[test]
  fn control_nodes_leave_by_their_own_handles() {
    let graph = wired(
      vec![
        (
          "if",
          NodeKind::IfElse {
            condition: exists("#x"),
          },
        ),
        ("guard", NodeKind::TryCatch),
        ("rows", count(3)),
        ("row", click_css("#row")),
        ("no", sleep()),
        ("oops", sleep()),
        ("end", sleep()),
      ],
      &[
        ("start", "next", "if"),
        ("if", "true", "guard"),
        ("if", "false", "no"),
        ("guard", "try", "rows"),
        ("rows", "loop_body", "row"),
        ("guard", "catch", "oops"),
        ("guard", "next", "end"),
      ],
    );
    let report = validate(&graph);
    assert!(report.valid, "{report:?}");
    assert!(report.warnings.is_empty(), "{report:?}");

    let graph = wired(
      vec![
        (
          "if",
          NodeKind::IfElse {
            condition: exists("#x"),
          },
        ),
        ("a", sleep()),
      ],
      &[("start", "next", "if"), ("if", "next", "a")],
    );
    assert!(validate(&graph).has_error("INVALID_HANDLE"));
  }

  #[test]
  fn loops_and_conditions_check_their_fields() {
    let bad = [
      count(0),
      count(MAX_LOOP_ITERATIONS + 1),
      NodeKind::Loop {
        over: LoopOver::ForEach { items: Vec::new() },
      },
      NodeKind::Loop {
        over: LoopOver::While {
          condition: exists("#more"),
          max_iterations: 0,
        },
      },
    ];
    for kind in bad {
      let graph = chain(vec![("l", kind)]);
      assert!(validate(&graph).has_error("INVALID_LOOP_COUNT"));
    }

    let conditions = [
      ConditionTest::Text { text: " ".into() },
      ConditionTest::UrlContains {
        value: String::new(),
      },
      ConditionTest::Compare {
        left: "a".into(),
        op: CompareOp::Matches,
        right: "(unclosed".into(),
      },
    ];
    for test in conditions {
      let graph = chain(vec![(
        "if",
        NodeKind::IfElse {
          condition: Condition {
            test,
            negate: false,
          },
        },
      )]);
      assert!(validate(&graph).has_error("INVALID_CONDITION"));
    }

    let graph = chain(vec![(
      "if",
      NodeKind::IfElse {
        condition: Condition {
          test: ConditionTest::Element {
            target: TargetSpec::default(),
          },
          negate: true,
        },
      },
    )]);
    assert!(validate(&graph).has_error("INVALID_TARGET"));

    // A pattern from a token is only known at run time.
    let graph = chain(vec![(
      "if",
      NodeKind::IfElse {
        condition: Condition {
          test: ConditionTest::Compare {
            left: "a".into(),
            op: CompareOp::Matches,
            right: "{{vars.pattern}}".into(),
          },
          negate: false,
        },
      },
    )]);
    assert!(validate(&graph).valid);
  }

  #[test]
  fn a_branch_path_may_not_join_what_follows_it() {
    let graph = wired(
      vec![
        ("rows", count(2)),
        ("row", click_css("#row")),
        ("after", sleep()),
      ],
      &[
        ("start", "next", "rows"),
        ("rows", "loop_body", "row"),
        ("row", "next", "after"),
        ("rows", "loop_done", "after"),
      ],
    );
    assert!(validate(&graph).has_error("BRANCH_LEAKS"));

    let graph = wired(
      vec![
        ("guard", NodeKind::TryCatch),
        ("work", click_css("#w")),
        ("after", sleep()),
      ],
      &[
        ("start", "next", "guard"),
        ("guard", "catch", "work"),
        ("work", "next", "after"),
        ("guard", "next", "after"),
      ],
    );
    assert!(validate(&graph).has_error("BRANCH_LEAKS"));

    let graph = wired(
      vec![("rows", count(2)), ("after", sleep())],
      &[("start", "next", "rows"), ("rows", "loop_done", "after")],
    );
    let report = validate(&graph);
    assert!(report.valid);
    assert!(report.has_warning("EMPTY_BRANCH"));
  }

  #[test]
  fn data_nodes_check_their_fields() {
    let cases: Vec<(NodeKind, &str)> = vec![
      (
        NodeKind::SetVar {
          name: "1st".into(),
          value: VarValue::Text { text: "x".into() },
        },
        "INVALID_VAR_NAME",
      ),
      (
        NodeKind::SetVar {
          name: "n".into(),
          value: VarValue::RandomInt { min: 5, max: 1 },
        },
        "INVALID_VALUE",
      ),
      (
        NodeKind::SetVar {
          name: "line".into(),
          value: VarValue::RandomLine { lines: Vec::new() },
        },
        "INVALID_VALUE",
      ),
      (
        NodeKind::Extract {
          target: None,
          source: ExtractSource::Text,
          attribute: None,
          into: "t".into(),
          sensitive: false,
        },
        "INVALID_EXTRACT",
      ),
      (
        NodeKind::Extract {
          target: Some(TargetSpec::selector("a")),
          source: ExtractSource::Title,
          attribute: None,
          into: "t".into(),
          sensitive: false,
        },
        "INVALID_EXTRACT",
      ),
      (
        NodeKind::Extract {
          target: Some(TargetSpec::selector("a")),
          source: ExtractSource::Attribute,
          attribute: None,
          into: "t".into(),
          sensitive: false,
        },
        "INVALID_EXTRACT",
      ),
      (
        NodeKind::PressKey {
          key: " ".into(),
          modifiers: Vec::new(),
        },
        "MISSING_KEY",
      ),
      (
        NodeKind::Scroll {
          direction: ScrollDirection::Up,
          pages: 11.0,
        },
        "INVALID_SCROLL",
      ),
      (
        NodeKind::Hold {
          target: TargetSpec::selector("#h"),
          duration_ms: 50,
        },
        "INVALID_HOLD",
      ),
      (
        NodeKind::TotpCode {
          label: "x}}".into(),
          into: "otp".into(),
        },
        "INVALID_TOTP_LABEL",
      ),
    ];
    for (kind, code) in cases {
      let graph = chain(vec![("n", kind)]);
      assert!(validate(&graph).has_error(code), "expected {code}");
    }

    let graph = chain(vec![
      (
        "url",
        NodeKind::Extract {
          target: None,
          source: ExtractSource::Url,
          attribute: None,
          into: "here".into(),
          sensitive: false,
        },
      ),
      (
        "href",
        NodeKind::Extract {
          target: Some(TargetSpec::selector("a.next")),
          source: ExtractSource::Attribute,
          attribute: Some("href".into()),
          into: "_next".into(),
          sensitive: false,
        },
      ),
      (
        "otp",
        NodeKind::TotpCode {
          label: "Shop A".into(),
          into: "otp".into(),
        },
      ),
    ]);
    let report = validate(&graph);
    assert!(report.valid, "{report:?}");
  }

  #[test]
  fn a_sub_flow_names_another_script() {
    let mut graph = chain(vec![(
      "call",
      NodeKind::SubFlow {
        script_id: String::new(),
        vars: Default::default(),
      },
    )]);
    assert!(validate(&graph).has_error("MISSING_SCRIPT_ID"));
    graph.nodes[1].kind = NodeKind::SubFlow {
      script_id: graph.id.clone(),
      vars: [("bad-name".to_string(), "x".to_string())].into(),
    };
    let report = validate(&graph);
    assert!(report.has_error("SUB_FLOW_SELF"));
    assert!(report.has_error("INVALID_VAR_NAME"));
    graph.nodes[1].kind = NodeKind::SubFlow {
      script_id: "other".into(),
      vars: [("user".to_string(), "{{vars.user}}".to_string())].into(),
    };
    assert!(validate(&graph).valid);
  }
}
