//! Walks a `ScriptGraph` from its start node against an `AutomationDriver`
//! and records what happened in a `RunTrace`.
//!
//! Rules:
//! - From each node, follow `next` on success and `error` on failure.
//! - A failure with no `error` edge ends the run, unless the node has
//!   `continue_on_error`, which follows `next` instead.
//! - A disabled node is passed through by its `next` edge.
//! - A node runs at most `timeout_ms` (its own or the script default).
//! - A run executes at most `max_steps` nodes, and stops at once when its
//!   cancellation token fires.
//!
//! Text in a node (`Type::text`, `Navigate::url`) goes through a
//! `TemplateResolver` right before use. The trace records which node ran and
//! how it ended, never the resolved text, so a secret typed into a field never
//! lands in a trace.

use super::driver::{AutomationDriver, DriverError};
use super::model::{handle, NodeKind, ScriptGraph, ScriptNode};
use super::validator;
use serde::Serialize;
use std::time::{Duration, Instant};
use tokio_util::sync::CancellationToken;

/// Turns `{{namespace.key}}` tokens into values. `template::ProfileTemplate`
/// is the real one; `Verbatim` leaves text as written.
pub trait TemplateResolver: Send + Sync {
  /// The resolved text, or a secret-free reason it cannot be resolved.
  fn resolve(&self, text: &str) -> Result<String, String>;

  /// `text` with every value this resolver handed out masked. Applied to each
  /// error message before it enters the trace.
  fn redact(&self, text: &str) -> String {
    text.to_string()
  }
}

pub struct Verbatim;

impl TemplateResolver for Verbatim {
  fn resolve(&self, text: &str) -> Result<String, String> {
    Ok(text.to_string())
  }
}

#[derive(Debug, Clone, Default)]
pub struct RunOptions {
  /// Stop before running this node (a breakpoint for `debug_run_script`).
  pub stop_before: Option<String>,
  /// Run at most this many nodes, below the script's own `max_steps`.
  pub step_limit: Option<u32>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum RunStatus {
  Succeeded,
  Failed,
  Cancelled,
  /// Reached `max_steps` or the run's `step_limit`.
  StepLimit,
  /// Reached the `stop_before` node.
  Breakpoint,
  /// The script did not pass validation, so nothing ran.
  Invalid,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum StepStatus {
  Ok,
  Failed,
  Skipped,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct StepError {
  pub code: String,
  pub message: String,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct StepTrace {
  pub node_id: String,
  pub kind: &'static str,
  pub status: StepStatus,
  pub duration_ms: u64,
  #[serde(skip_serializing_if = "Option::is_none")]
  pub error: Option<StepError>,
  /// The handle the run left this node by, if it went on.
  #[serde(skip_serializing_if = "Option::is_none")]
  pub followed: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct RunTrace {
  pub script_id: String,
  pub status: RunStatus,
  pub steps: Vec<StepTrace>,
  /// The node the run ended at or stopped before.
  #[serde(skip_serializing_if = "Option::is_none")]
  pub ended_at: Option<String>,
  /// Why the run ended badly, when it did.
  #[serde(skip_serializing_if = "Option::is_none")]
  pub error: Option<StepError>,
  pub duration_ms: u64,
  #[serde(skip_serializing_if = "Option::is_none")]
  pub validation: Option<validator::Report>,
}

pub async fn run(
  graph: &ScriptGraph,
  driver: &mut dyn AutomationDriver,
  resolver: &dyn TemplateResolver,
  options: &RunOptions,
  cancel: &CancellationToken,
) -> RunTrace {
  let started = Instant::now();
  let mut trace = RunTrace {
    script_id: graph.id.clone(),
    status: RunStatus::Succeeded,
    steps: Vec::new(),
    ended_at: None,
    error: None,
    duration_ms: 0,
    validation: None,
  };

  let report = validator::validate(graph);
  if !report.valid {
    trace.status = RunStatus::Invalid;
    trace.error = Some(StepError {
      code: "INVALID_SCRIPT".to_string(),
      message: format!("{} validation error(s)", report.errors.len()),
    });
    trace.validation = Some(report);
    return finish(trace, started);
  }

  let step_cap = options
    .step_limit
    .map_or(graph.defaults.max_steps, |limit| {
      limit.min(graph.defaults.max_steps)
    });
  let start = graph
    .nodes
    .iter()
    .find(|node| matches!(node.kind, NodeKind::Start))
    .expect("validated: exactly one start");

  let mut current = graph.target_of(&start.id, handle::NEXT).map(str::to_string);
  let mut executed: u32 = 0;

  while let Some(node_id) = current.take() {
    let node = graph.node(&node_id).expect("validated: edges join nodes");
    if cancel.is_cancelled() {
      return end(trace, started, RunStatus::Cancelled, &node_id, cancelled());
    }
    if options.stop_before.as_deref() == Some(node_id.as_str()) {
      trace.status = RunStatus::Breakpoint;
      trace.ended_at = Some(node_id);
      return finish(trace, started);
    }
    if executed >= step_cap {
      let error = StepError {
        code: "STEP_LIMIT".to_string(),
        message: format!("stopped after {step_cap} steps"),
      };
      return end(trace, started, RunStatus::StepLimit, &node_id, error);
    }
    executed += 1;

    if node.disabled {
      let next = graph.target_of(&node.id, handle::NEXT).map(str::to_string);
      trace.steps.push(StepTrace {
        node_id: node.id.clone(),
        kind: node.kind.name(),
        status: StepStatus::Skipped,
        duration_ms: 0,
        error: None,
        followed: next.as_ref().map(|_| handle::NEXT.to_string()),
      });
      trace.ended_at = Some(node.id.clone());
      current = next;
      continue;
    }

    let node_started = Instant::now();
    let timeout = Duration::from_millis(node.timeout_ms.unwrap_or(graph.defaults.node_timeout_ms));
    let outcome = tokio::select! {
      _ = cancel.cancelled() => None,
      result = tokio::time::timeout(timeout, execute(graph, node, driver, resolver)) => Some(
        result.unwrap_or_else(|_| Err(DriverError::Timeout(format!(
          "node took longer than {} ms",
          timeout.as_millis()
        ))))
      ),
    };
    let duration_ms = node_started.elapsed().as_millis() as u64;

    let Some(result) = outcome else {
      trace.steps.push(StepTrace {
        node_id: node.id.clone(),
        kind: node.kind.name(),
        status: StepStatus::Failed,
        duration_ms,
        error: Some(cancelled()),
        followed: None,
      });
      return end(trace, started, RunStatus::Cancelled, &node.id, cancelled());
    };

    trace.ended_at = Some(node.id.clone());
    match result {
      Ok(()) => {
        let next = graph.target_of(&node.id, handle::NEXT).map(str::to_string);
        trace.steps.push(StepTrace {
          node_id: node.id.clone(),
          kind: node.kind.name(),
          status: StepStatus::Ok,
          duration_ms,
          error: None,
          followed: next.as_ref().map(|_| handle::NEXT.to_string()),
        });
        current = next;
      }
      Err(error) => {
        let step_error = StepError {
          code: error.code().to_string(),
          message: resolver.redact(&error.to_string()),
        };
        let (next, followed) = match graph.target_of(&node.id, handle::ERROR) {
          Some(target) => (Some(target.to_string()), Some(handle::ERROR)),
          None if node.continue_on_error => (
            graph.target_of(&node.id, handle::NEXT).map(str::to_string),
            Some(handle::NEXT),
          ),
          None => (None, None),
        };
        let handled = followed.is_some();
        trace.steps.push(StepTrace {
          node_id: node.id.clone(),
          kind: node.kind.name(),
          status: StepStatus::Failed,
          duration_ms,
          error: Some(step_error.clone()),
          followed: next.as_ref().and(followed).map(str::to_string),
        });
        if !handled {
          trace.status = RunStatus::Failed;
          trace.error = Some(step_error);
          return finish(trace, started);
        }
        current = next;
      }
    }
  }

  finish(trace, started)
}

fn cancelled() -> StepError {
  StepError {
    code: "CANCELLED".to_string(),
    message: "the run was cancelled".to_string(),
  }
}

fn end(
  mut trace: RunTrace,
  started: Instant,
  status: RunStatus,
  node_id: &str,
  error: StepError,
) -> RunTrace {
  trace.status = status;
  trace.ended_at = Some(node_id.to_string());
  trace.error = Some(error);
  finish(trace, started)
}

fn finish(mut trace: RunTrace, started: Instant) -> RunTrace {
  trace.duration_ms = started.elapsed().as_millis() as u64;
  trace
}

async fn execute(
  graph: &ScriptGraph,
  node: &ScriptNode,
  driver: &mut dyn AutomationDriver,
  resolver: &dyn TemplateResolver,
) -> Result<(), DriverError> {
  let resolve = |text: &str| {
    resolver
      .resolve(text)
      .map_err(|reason| DriverError::Engine(format!("template: {reason}")))
  };
  match &node.kind {
    NodeKind::Start => Ok(()),
    NodeKind::Navigate { url, wait_until } => driver.navigate(&resolve(url)?, *wait_until).await,
    NodeKind::Click { target } => driver.click(target).await,
    NodeKind::Type {
      target,
      text,
      clear_first,
    } => {
      let text = resolve(text)?;
      driver
        .type_text(target, &text, *clear_first, graph.defaults.humanize_typing)
        .await
    }
    NodeKind::WaitFor { condition } => {
      let timeout = node.timeout_ms.unwrap_or(graph.defaults.node_timeout_ms);
      driver.wait_for(condition, timeout).await
    }
    NodeKind::Sleep { min_ms, max_ms } => {
      let ms = if min_ms == max_ms {
        *min_ms
      } else {
        rand::random_range(*min_ms..=*max_ms)
      };
      tokio::time::sleep(Duration::from_millis(ms)).await;
      Ok(())
    }
  }
}

#[cfg(test)]
mod tests {
  use super::*;
  use crate::script_builder::driver::mock::{Call, MockDriver};
  use crate::script_builder::model::*;

  fn navigate(url: &str) -> NodeKind {
    NodeKind::Navigate {
      url: url.to_string(),
      wait_until: WaitUntil::Load,
    }
  }

  fn click(css: &str) -> NodeKind {
    NodeKind::Click {
      target: TargetSpec::selector(css),
    }
  }

  fn type_into(css: &str, text: &str) -> NodeKind {
    NodeKind::Type {
      target: TargetSpec::selector(css),
      text: text.to_string(),
      clear_first: true,
    }
  }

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

  async fn run_plain(graph: &ScriptGraph, driver: &mut MockDriver) -> RunTrace {
    run(
      graph,
      driver,
      &Verbatim,
      &RunOptions::default(),
      &CancellationToken::new(),
    )
    .await
  }

  fn statuses(trace: &RunTrace) -> Vec<(&str, StepStatus)> {
    trace
      .steps
      .iter()
      .map(|s| (s.node_id.as_str(), s.status))
      .collect()
  }

  #[tokio::test]
  async fn runs_the_nodes_in_edge_order() {
    let graph = chain(vec![
      ("open", navigate("https://example.com")),
      (
        "wait",
        NodeKind::WaitFor {
          condition: WaitCondition {
            text: Some("Hello".to_string()),
            selector: None,
            gone: false,
          },
        },
      ),
      ("user", type_into("#user", "alice")),
      ("go", click("#go")),
      (
        "nap",
        NodeKind::Sleep {
          min_ms: 1,
          max_ms: 3,
        },
      ),
    ]);
    let mut driver = MockDriver::default();
    let trace = run_plain(&graph, &mut driver).await;

    assert_eq!(trace.status, RunStatus::Succeeded, "{trace:?}");
    assert_eq!(
      driver.calls,
      vec![
        Call::Navigate("https://example.com".to_string()),
        Call::WaitFor("Hello".to_string()),
        Call::Type {
          target: "css \"#user\"".to_string(),
          text: "alice".to_string(),
          clear_first: true,
          humanize: true,
        },
        Call::Click("css \"#go\"".to_string()),
      ]
    );
    assert_eq!(trace.steps.len(), 5);
    assert!(trace.steps.iter().all(|s| s.status == StepStatus::Ok));
    assert_eq!(trace.ended_at.as_deref(), Some("nap"));
    assert_eq!(trace.steps.last().unwrap().followed, None);
  }

  #[tokio::test]
  async fn a_failure_follows_the_error_edge() {
    let mut graph = chain(vec![("go", click("#go")), ("after", click("#after"))]);
    graph
      .nodes
      .push(ScriptNode::new("recover", click("#retry")));
    graph
      .edges
      .push(ScriptEdge::new("err", "go", Some("error"), "recover"));
    let mut driver = MockDriver::default();
    driver
      .fail_at
      .insert(0, DriverError::NotFound("#go".to_string()));

    let trace = run_plain(&graph, &mut driver).await;
    assert_eq!(trace.status, RunStatus::Succeeded);
    assert_eq!(
      statuses(&trace),
      vec![("go", StepStatus::Failed), ("recover", StepStatus::Ok)]
    );
    assert_eq!(trace.steps[0].followed.as_deref(), Some("error"));
    assert_eq!(trace.steps[0].error.as_ref().unwrap().code, "NOT_FOUND");
  }

  #[tokio::test]
  async fn an_unhandled_failure_ends_the_run() {
    let graph = chain(vec![("go", click("#go")), ("after", click("#after"))]);
    let mut driver = MockDriver::default();
    driver
      .fail_at
      .insert(0, DriverError::Timeout("slow".to_string()));

    let trace = run_plain(&graph, &mut driver).await;
    assert_eq!(trace.status, RunStatus::Failed);
    assert_eq!(driver.calls.len(), 1, "nothing after the failure runs");
    assert_eq!(trace.ended_at.as_deref(), Some("go"));
    assert_eq!(trace.error.as_ref().unwrap().code, "TIMEOUT");
  }

  #[tokio::test]
  async fn continue_on_error_goes_on_by_next() {
    let mut graph = chain(vec![("go", click("#go")), ("after", click("#after"))]);
    graph.nodes[1].continue_on_error = true;
    let mut driver = MockDriver::default();
    driver
      .fail_at
      .insert(0, DriverError::NotFound("#go".to_string()));

    let trace = run_plain(&graph, &mut driver).await;
    assert_eq!(trace.status, RunStatus::Succeeded);
    assert_eq!(
      statuses(&trace),
      vec![("go", StepStatus::Failed), ("after", StepStatus::Ok)]
    );
  }

  #[tokio::test]
  async fn a_disabled_node_is_passed_through() {
    let mut graph = chain(vec![
      ("a", click("#a")),
      ("b", click("#b")),
      ("c", click("#c")),
    ]);
    graph.nodes[2].disabled = true;
    let mut driver = MockDriver::default();

    let trace = run_plain(&graph, &mut driver).await;
    assert_eq!(trace.status, RunStatus::Succeeded);
    assert_eq!(driver.calls.len(), 2);
    assert_eq!(trace.steps[1].status, StepStatus::Skipped);
  }

  #[tokio::test]
  async fn a_slow_node_times_out() {
    let mut graph = chain(vec![("go", click("#go"))]);
    graph.nodes[1].timeout_ms = Some(20);
    let mut driver = MockDriver {
      delay: Some(Duration::from_millis(500)),
      ..MockDriver::default()
    };

    let trace = run_plain(&graph, &mut driver).await;
    assert_eq!(trace.status, RunStatus::Failed);
    assert_eq!(trace.error.as_ref().unwrap().code, "TIMEOUT");
  }

  #[tokio::test]
  async fn cancelling_stops_the_run_mid_node() {
    let graph = chain(vec![("a", click("#a")), ("b", click("#b"))]);
    let mut driver = MockDriver {
      delay: Some(Duration::from_secs(5)),
      ..MockDriver::default()
    };
    let cancel = CancellationToken::new();
    let trigger = cancel.clone();
    tokio::spawn(async move {
      tokio::time::sleep(Duration::from_millis(20)).await;
      trigger.cancel();
    });

    let started = Instant::now();
    let trace = run(
      &graph,
      &mut driver,
      &Verbatim,
      &RunOptions::default(),
      &cancel,
    )
    .await;
    assert!(started.elapsed() < Duration::from_secs(2));
    assert_eq!(trace.status, RunStatus::Cancelled);
    assert_eq!(trace.ended_at.as_deref(), Some("a"));
    assert_eq!(trace.steps.len(), 1);
  }

  #[tokio::test]
  async fn the_step_limit_stops_a_run() {
    let mut graph = chain(vec![
      ("a", click("#a")),
      ("b", click("#b")),
      ("c", click("#c")),
    ]);
    graph.defaults.max_steps = 2;
    let mut driver = MockDriver::default();
    let trace = run_plain(&graph, &mut driver).await;
    assert_eq!(trace.status, RunStatus::StepLimit);
    assert_eq!(driver.calls.len(), 2);
    assert_eq!(trace.ended_at.as_deref(), Some("c"));

    let graph = chain(vec![
      ("a", click("#a")),
      ("b", click("#b")),
      ("c", click("#c")),
    ]);
    let mut driver = MockDriver::default();
    let options = RunOptions {
      step_limit: Some(1),
      ..RunOptions::default()
    };
    let trace = run(
      &graph,
      &mut driver,
      &Verbatim,
      &options,
      &CancellationToken::new(),
    )
    .await;
    assert_eq!(trace.status, RunStatus::StepLimit);
    assert_eq!(driver.calls.len(), 1);
  }

  #[tokio::test]
  async fn a_breakpoint_stops_before_its_node() {
    let graph = chain(vec![("a", click("#a")), ("b", click("#b"))]);
    let mut driver = MockDriver::default();
    let options = RunOptions {
      stop_before: Some("b".to_string()),
      ..RunOptions::default()
    };
    let trace = run(
      &graph,
      &mut driver,
      &Verbatim,
      &options,
      &CancellationToken::new(),
    )
    .await;
    assert_eq!(trace.status, RunStatus::Breakpoint);
    assert_eq!(trace.ended_at.as_deref(), Some("b"));
    assert_eq!(driver.calls.len(), 1);
  }

  #[tokio::test]
  async fn an_invalid_script_runs_nothing() {
    let mut graph = chain(vec![("a", click("#a"))]);
    graph.nodes.retain(|node| node.id != "start");
    let mut driver = MockDriver::default();
    let trace = run_plain(&graph, &mut driver).await;
    assert_eq!(trace.status, RunStatus::Invalid);
    assert!(driver.calls.is_empty());
    assert!(trace.validation.unwrap().has_error("MISSING_START"));
  }

  struct Secrets;

  impl TemplateResolver for Secrets {
    fn resolve(&self, text: &str) -> Result<String, String> {
      if text.contains("{{secrets.missing}}") {
        return Err("secrets.missing is not set for this profile".to_string());
      }
      Ok(text.replace("{{secrets.password}}", "hunter2"))
    }
  }

  #[tokio::test]
  async fn a_driver_error_quoting_a_typed_secret_is_masked_in_the_trace() {
    use crate::script_builder::redactor::RunRedactor;
    use crate::script_builder::template::ProfileTemplate;
    use std::collections::BTreeMap;
    use std::sync::Arc;

    let graph = chain(vec![("pw", type_into("#pw", "{{secrets.password}}"))]);
    let mut driver = MockDriver::default();
    driver.fail_at.insert(
      0,
      DriverError::Engine("the field holds \"hunter2\"".to_string()),
    );
    let template = ProfileTemplate::new(
      BTreeMap::new(),
      BTreeMap::new(),
      BTreeMap::from([("password".to_string(), "hunter2".to_string())]),
      Vec::new(),
      Arc::new(RunRedactor::new()),
    );
    let trace = run(
      &graph,
      &mut driver,
      &template,
      &RunOptions::default(),
      &CancellationToken::new(),
    )
    .await;
    assert_eq!(trace.status, RunStatus::Failed);
    let shown = serde_json::to_string(&trace).unwrap();
    assert!(!shown.contains("hunter2"), "{shown}");
    assert!(shown.contains("[redacted]"), "{shown}");
  }

  #[tokio::test]
  async fn resolved_text_reaches_the_driver_but_never_the_trace() {
    let graph = chain(vec![("pw", type_into("#pw", "{{secrets.password}}"))]);
    let mut driver = MockDriver::default();
    let trace = run(
      &graph,
      &mut driver,
      &Secrets,
      &RunOptions::default(),
      &CancellationToken::new(),
    )
    .await;
    assert_eq!(trace.status, RunStatus::Succeeded);
    assert!(matches!(&driver.calls[0], Call::Type { text, .. } if text == "hunter2"));
    let serialized = serde_json::to_string(&trace).unwrap();
    assert!(!serialized.contains("hunter2"), "{serialized}");
  }

  #[tokio::test]
  async fn an_unresolvable_token_fails_the_node() {
    let graph = chain(vec![("pw", type_into("#pw", "{{secrets.missing}}"))]);
    let mut driver = MockDriver::default();
    let trace = run(
      &graph,
      &mut driver,
      &Secrets,
      &RunOptions::default(),
      &CancellationToken::new(),
    )
    .await;
    assert_eq!(trace.status, RunStatus::Failed);
    assert!(driver.calls.is_empty());
    assert!(trace
      .error
      .unwrap()
      .message
      .contains("secrets.missing is not set"));
  }

  #[tokio::test]
  async fn an_empty_script_succeeds_without_acting() {
    let graph = ScriptGraph::new("empty");
    let mut driver = MockDriver::default();
    let trace = run_plain(&graph, &mut driver).await;
    assert_eq!(trace.status, RunStatus::Succeeded);
    assert!(trace.steps.is_empty());
  }
}
