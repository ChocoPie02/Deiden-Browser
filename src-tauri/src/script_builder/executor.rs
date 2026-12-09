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
use super::model::{
  handle, CompareOp, Condition, ConditionTest, LoopOver, NodeKind, ScriptGraph, ScriptNode,
  VarValue, MAX_SUB_FLOW_DEPTH,
};
use super::store;
use super::validator;
use serde::Serialize;
use std::collections::BTreeMap;
use std::future::Future;
use std::pin::Pin;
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

  /// Treat `value` as a secret from now on: `redact` masks it.
  fn hide(&self, _value: &str) {}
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
  /// Where `screenshot` nodes save their pictures. Without one a picture is
  /// taken and dropped.
  pub artifact_dir: Option<std::path::PathBuf>,
  /// The script store `sub_flow` nodes load from.
  pub library: Option<std::path::PathBuf>,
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
  /// For a `loop` node: the iteration it decided on, from 0.
  #[serde(skip_serializing_if = "Option::is_none")]
  pub iteration: Option<u32>,
  /// The `try_catch` node whose `catch` path took this node's failure.
  #[serde(skip_serializing_if = "Option::is_none")]
  pub caught_by: Option<String>,
  /// The file a `screenshot` node saved.
  #[serde(skip_serializing_if = "Option::is_none")]
  pub artifact: Option<String>,
  /// What a `sub_flow` node's script did.
  #[serde(skip_serializing_if = "Option::is_none")]
  pub sub_run: Option<Box<RunTrace>>,
}

fn step_trace(node: &ScriptNode, status: StepStatus, duration_ms: u64) -> StepTrace {
  StepTrace {
    node_id: node.id.clone(),
    kind: node.kind.name(),
    status,
    duration_ms,
    error: None,
    followed: None,
    iteration: None,
    caught_by: None,
    artifact: None,
    sub_run: None,
  }
}

/// A branch the run is inside, and where the end of its path leads.
enum Frame<'g> {
  /// Back to the loop node, which decides on its next iteration.
  Loop {
    node: &'g ScriptNode,
    index: u32,
    /// The `for_each` item, resolved.
    item: Option<String>,
  },
  /// On by the try_catch node's `next`. `catching` once the `catch` path
  /// runs, so a failure there goes to an outer try.
  Try {
    node: &'g ScriptNode,
    catching: bool,
  },
}

fn innermost_loop(frames: &[Frame]) -> Option<(u32, Option<String>)> {
  frames.iter().rev().find_map(|frame| match frame {
    Frame::Loop { index, item, .. } => Some((*index, item.clone())),
    Frame::Try { .. } => None,
  })
}

/// The steps a run took, its sub-flows' included.
fn steps_run(trace: &RunTrace) -> u32 {
  trace
    .steps
    .iter()
    .map(|step| 1 + step.sub_run.as_deref().map_or(0, steps_run))
    .sum()
}

fn step_error(code: &str, message: String) -> StepError {
  StepError {
    code: code.to_string(),
    message,
  }
}

/// The script a `sub_flow` node runs and the values it passes in, or why it
/// cannot run.
fn sub_flow_start(
  options: &RunOptions,
  script_id: &str,
  depth: u32,
  given: &BTreeMap<String, String>,
  texts: &Texts<'_>,
) -> Result<(ScriptGraph, BTreeMap<String, String>), StepError> {
  if depth + 1 > MAX_SUB_FLOW_DEPTH {
    return Err(step_error(
      "SUB_FLOW_TOO_DEEP",
      format!("sub-flows nest at most {MAX_SUB_FLOW_DEPTH} deep"),
    ));
  }
  let Some(library) = &options.library else {
    return Err(step_error(
      "SUB_FLOW_UNAVAILABLE",
      "this run has no script library to load sub-flows from".to_string(),
    ));
  };
  let sub = store::load(library, script_id).map_err(|error| match error {
    store::StoreError::NotFound | store::StoreError::InvalidId => {
      step_error("SUB_FLOW_NOT_FOUND", format!("no script {script_id:?}"))
    }
    other => step_error("SUB_FLOW_UNREADABLE", format!("{other:?}")),
  })?;
  let mut vars = BTreeMap::new();
  for (name, value) in given {
    let value = texts.resolve(value).map_err(|error| StepError {
      code: error.code().to_string(),
      message: texts.resolver.redact(&error.to_string()),
    })?;
    vars.insert(name.clone(), value);
  }
  Ok((sub, vars))
}

/// How a `sub_flow` node ended, from its script's run. `None` when it was
/// cancelled.
fn sub_flow_result(script_id: &str, sub: &RunTrace) -> Option<Result<Act, StepError>> {
  match sub.status {
    RunStatus::Succeeded => Some(Ok(Act::Follow(handle::NEXT))),
    RunStatus::Cancelled => None,
    _ => {
      let inner = sub
        .error
        .clone()
        .unwrap_or_else(|| step_error("SUB_FLOW_FAILED", "the sub-flow stopped".to_string()));
      Some(Err(StepError {
        code: inner.code,
        message: format!("in sub-flow {script_id:?}: {}", inner.message),
      }))
    }
  }
}

/// What a node's work decided.
enum Act {
  Follow(&'static str),
  /// Run the loop body once more, with this `for_each` item.
  Iterate(Option<String>),
  EnterTry,
  /// Set `{{vars.<name>}}` and go on by `next`.
  Store(String, String),
  /// Keep this picture and go on by `next`.
  Picture(Vec<u8>),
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
  let top = Nest {
    depth: 0,
    vars: BTreeMap::new(),
    budget: None,
  };
  run_at(graph, driver, resolver, options, cancel, top).await
}

/// Where a run sits: the top script, or a `sub_flow` of one.
struct Nest {
  /// 0 for the top script.
  depth: u32,
  /// The values the `sub_flow` node passed in.
  vars: BTreeMap<String, String>,
  /// The steps the calling runs have left.
  budget: Option<u32>,
}

fn run_at<'a>(
  graph: &'a ScriptGraph,
  driver: &'a mut dyn AutomationDriver,
  resolver: &'a dyn TemplateResolver,
  options: &'a RunOptions,
  cancel: &'a CancellationToken,
  nest: Nest,
) -> Pin<Box<dyn Future<Output = RunTrace> + Send + 'a>> {
  Box::pin(async move {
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
      .into_iter()
      .chain(nest.budget)
      .fold(graph.defaults.max_steps, u32::min);
    let start = graph
      .nodes
      .iter()
      .find(|node| matches!(node.kind, NodeKind::Start))
      .expect("validated: exactly one start");

    let mut current = graph.target_of(&start.id, handle::NEXT).map(str::to_string);
    let mut frames: Vec<Frame> = Vec::new();
    let mut executed: u32 = 0;
    let mut vars = nest.vars;

    loop {
      // When a path ends, the innermost branch decides where the run goes on.
      let (node, repeat) = match current.take() {
        Some(node_id) => (
          graph.node(&node_id).expect("validated: edges join nodes"),
          false,
        ),
        None => match frames.last() {
          None => break,
          Some(Frame::Try { node, .. }) => {
            let node: &ScriptNode = node;
            frames.pop();
            current = graph.target_of(&node.id, handle::NEXT).map(str::to_string);
            continue;
          }
          Some(Frame::Loop { node, .. }) => (*node, true),
        },
      };
      if cancel.is_cancelled() {
        return end(trace, started, RunStatus::Cancelled, &node.id, cancelled());
      }
      if !repeat && options.stop_before.as_deref() == Some(node.id.as_str()) {
        trace.status = RunStatus::Breakpoint;
        trace.ended_at = Some(node.id.clone());
        return finish(trace, started);
      }
      if executed >= step_cap {
        let error = StepError {
          code: "STEP_LIMIT".to_string(),
          message: format!("stopped after {step_cap} steps"),
        };
        return end(trace, started, RunStatus::StepLimit, &node.id, error);
      }
      executed += 1;

      if node.disabled {
        let skip = node.kind.skip_handle();
        let next = graph.target_of(&node.id, skip).map(str::to_string);
        let mut step = step_trace(node, StepStatus::Skipped, 0);
        step.followed = next.as_ref().map(|_| skip.to_string());
        trace.steps.push(step);
        trace.ended_at = Some(node.id.clone());
        current = next;
        continue;
      }

      let iteration = match (repeat, frames.last_mut()) {
        (true, Some(Frame::Loop { index, .. })) => {
          *index += 1;
          *index
        }
        _ => 0,
      };
      let is_loop = matches!(node.kind, NodeKind::Loop { .. });
      let texts = Texts {
        resolver,
        vars: &vars,
        loop_vars: if is_loop {
          Some((iteration, None))
        } else {
          innermost_loop(&frames)
        },
      };

      let node_started = Instant::now();
      let timeout =
        Duration::from_millis(node.timeout_ms.unwrap_or(graph.defaults.node_timeout_ms));
      let mut sub_run = None;
      let outcome = if let NodeKind::SubFlow {
        script_id,
        vars: given,
      } = &node.kind
      {
        // Each node of the sub-flow keeps its own timeout.
        match sub_flow_start(options, script_id, nest.depth, given, &texts) {
          Err(error) => Some(Err(error)),
          Ok((sub, sub_vars)) => {
            let sub_options = RunOptions {
              stop_before: None,
              step_limit: None,
              ..options.clone()
            };
            let inner = Nest {
              depth: nest.depth + 1,
              vars: sub_vars,
              budget: Some(step_cap - executed),
            };
            let sub_trace = run_at(&sub, &mut *driver, resolver, &sub_options, cancel, inner).await;
            executed += steps_run(&sub_trace);
            let result = sub_flow_result(script_id, &sub_trace);
            sub_run = Some(Box::new(sub_trace));
            result
          }
        }
      } else {
        tokio::select! {
          _ = cancel.cancelled() => None,
          result = tokio::time::timeout(timeout, act(graph, node, iteration, driver, &texts)) => Some(
            result
              .unwrap_or_else(|_| Err(DriverError::Timeout(format!(
                "node took longer than {} ms",
                timeout.as_millis()
              ))))
              .map_err(|error| StepError {
                code: error.code().to_string(),
                message: resolver.redact(&error.to_string()),
              })
          ),
        }
      };
      let duration_ms = node_started.elapsed().as_millis() as u64;
      let Some(result) = outcome else {
        let mut step = step_trace(node, StepStatus::Failed, duration_ms);
        step.error = Some(cancelled());
        step.sub_run = sub_run;
        trace.steps.push(step);
        return end(trace, started, RunStatus::Cancelled, &node.id, cancelled());
      };

      trace.ended_at = Some(node.id.clone());
      let mut step = step_trace(node, StepStatus::Ok, duration_ms);
      step.sub_run = sub_run;
      if is_loop {
        step.iteration = Some(iteration);
      }
      match result {
        Ok(act) => {
          let taken = match act {
            Act::Follow(taken) => {
              if repeat {
                frames.pop();
              }
              taken
            }
            Act::Iterate(item) => {
              match frames.last_mut() {
                Some(Frame::Loop { item: current, .. }) if repeat => *current = item,
                _ => frames.push(Frame::Loop {
                  node,
                  index: 0,
                  item,
                }),
              }
              handle::LOOP_BODY
            }
            Act::EnterTry => {
              frames.push(Frame::Try {
                node,
                catching: false,
              });
              handle::TRY
            }
            Act::Store(name, value) => {
              vars.insert(name, value);
              handle::NEXT
            }
            Act::Picture(bytes) => {
              if let Some(dir) = &options.artifact_dir {
                match save_picture(dir, &node.id, executed, &bytes) {
                  Ok(path) => step.artifact = Some(path),
                  Err(e) => log::warn!(
                    "Script screenshot not saved script={} node={} err=\"{e}\"",
                    graph.id,
                    node.id
                  ),
                }
              }
              handle::NEXT
            }
          };
          let next = graph.target_of(&node.id, taken).map(str::to_string);
          step.followed = next.as_ref().map(|_| taken.to_string());
          trace.steps.push(step);
          current = next;
        }
        Err(step_error) => {
          if repeat {
            frames.pop();
          }
          let (next, followed) = match graph.target_of(&node.id, handle::ERROR) {
            Some(target) => (Some(target.to_string()), Some(handle::ERROR)),
            None if node.continue_on_error => {
              let skip = node.kind.skip_handle();
              (
                graph.target_of(&node.id, skip).map(str::to_string),
                Some(skip),
              )
            }
            None => (None, None),
          };
          step.status = StepStatus::Failed;
          step.error = Some(step_error.clone());
          step.followed = next.as_ref().and(followed).map(str::to_string);
          if followed.is_some() {
            trace.steps.push(step);
            current = next;
            continue;
          }
          let catcher = frames.iter().rposition(|frame| {
            matches!(
              frame,
              Frame::Try {
                catching: false,
                ..
              }
            )
          });
          let Some(position) = catcher else {
            trace.steps.push(step);
            trace.status = RunStatus::Failed;
            trace.error = Some(step_error);
            return finish(trace, started);
          };
          frames.truncate(position + 1);
          let Some(Frame::Try {
            node: try_node,
            catching,
          }) = frames.last_mut()
          else {
            unreachable!("the catcher is a try frame");
          };
          *catching = true;
          step.caught_by = Some(try_node.id.clone());
          trace.steps.push(step);
          current = graph
            .target_of(&try_node.id, handle::CATCH)
            .map(str::to_string);
        }
      }
    }

    finish(trace, started)
  })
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

/// Node text with its tokens resolved in one pass: `{{loop.*}}` from the
/// innermost loop, every other token by the run's resolver. A value put in
/// is never read for tokens again, so text a page supplied cannot name a
/// secret.
struct Texts<'a> {
  resolver: &'a dyn TemplateResolver,
  /// Values `set_var`, `extract` and `totp_code` stored, over the inputs.
  vars: &'a BTreeMap<String, String>,
  /// The innermost loop's iteration and its resolved `for_each` item.
  loop_vars: Option<(u32, Option<String>)>,
}

impl Texts<'_> {
  fn resolve(&self, text: &str) -> Result<String, DriverError> {
    let fail = |reason: String| DriverError::Engine(format!("template: {reason}"));
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(start) = rest.find("{{") {
      out.push_str(&rest[..start]);
      let after = &rest[start + 2..];
      let end = after
        .find("}}")
        .ok_or_else(|| fail("a {{ is never closed".to_string()))?;
      let token = &rest[start..start + end + 4];
      let inner = after[..end].trim();
      let stored = inner
        .strip_prefix("vars.")
        .and_then(|key| self.vars.get(key));
      let value = match (inner.strip_prefix("loop."), stored) {
        (Some(key), _) => self.loop_value(key).map_err(fail)?,
        (None, Some(value)) => value.clone(),
        (None, None) => self.resolver.resolve(token).map_err(fail)?,
      };
      out.push_str(&value);
      rest = &after[end + 2..];
    }
    out.push_str(rest);
    Ok(out)
  }

  fn loop_value(&self, key: &str) -> Result<String, String> {
    match (key, &self.loop_vars) {
      ("index", Some((index, _))) => Ok(index.to_string()),
      ("item", Some((_, Some(item)))) => Ok(item.clone()),
      ("index" | "item", None) => Err(format!("{{{{loop.{key}}}}} is only set inside a loop")),
      ("item", Some(_)) => Err("{{loop.item}} is only set inside a for_each loop".to_string()),
      (other, _) => Err(format!(
        "{{{{loop.{other}}}}} is not a loop value (index, item)"
      )),
    }
  }
}

async fn act(
  graph: &ScriptGraph,
  node: &ScriptNode,
  iteration: u32,
  driver: &mut dyn AutomationDriver,
  texts: &Texts<'_>,
) -> Result<Act, DriverError> {
  match &node.kind {
    NodeKind::Start => {}
    NodeKind::Navigate { url, wait_until } => {
      driver.navigate(&texts.resolve(url)?, *wait_until).await?
    }
    NodeKind::Click { target } => driver.click(target).await?,
    NodeKind::Type {
      target,
      text,
      clear_first,
    } => {
      let text = texts.resolve(text)?;
      driver
        .type_text(target, &text, *clear_first, graph.defaults.humanize_typing)
        .await?
    }
    NodeKind::WaitFor { condition } => {
      let timeout = node.timeout_ms.unwrap_or(graph.defaults.node_timeout_ms);
      driver.wait_for(condition, timeout).await?
    }
    NodeKind::Sleep { min_ms, max_ms } => {
      let ms = if min_ms == max_ms {
        *min_ms
      } else {
        rand::random_range(*min_ms..=*max_ms)
      };
      tokio::time::sleep(Duration::from_millis(ms)).await;
    }
    NodeKind::IfElse { condition } => {
      let holds = holds(condition, driver, texts).await?;
      return Ok(Act::Follow(if holds {
        handle::TRUE
      } else {
        handle::FALSE
      }));
    }
    NodeKind::Loop { over } => {
      let again = match over {
        LoopOver::Count { times } => (iteration < *times).then_some(None),
        LoopOver::ForEach { items } => match items.get(iteration as usize) {
          Some(item) => Some(Some(texts.resolve(item)?)),
          None => None,
        },
        LoopOver::While {
          condition,
          max_iterations,
        } => {
          (iteration < *max_iterations && holds(condition, driver, texts).await?).then_some(None)
        }
      };
      return Ok(match again {
        Some(item) => Act::Iterate(item),
        None => Act::Follow(handle::LOOP_DONE),
      });
    }
    NodeKind::TryCatch => return Ok(Act::EnterTry),
    NodeKind::SetVar { name, value } => {
      let value = match value {
        VarValue::Text { text } => texts.resolve(text)?,
        VarValue::RandomInt { min, max } => rand::random_range(*min..=*max).to_string(),
        VarValue::RandomLine { lines } => {
          let line = &lines[rand::random_range(0..lines.len())];
          texts.resolve(line)?
        }
      };
      return Ok(Act::Store(name.clone(), value));
    }
    NodeKind::Extract {
      target,
      source,
      attribute,
      into,
      sensitive,
    } => {
      let value = driver
        .extract(target.as_ref(), *source, attribute.as_deref())
        .await?;
      if *sensitive {
        texts.resolver.hide(&value);
      }
      return Ok(Act::Store(into.clone(), value));
    }
    NodeKind::PressKey { key, modifiers } => driver.press_key(key, modifiers).await?,
    NodeKind::Scroll { direction, pages } => driver.scroll(*direction, *pages).await?,
    NodeKind::Hold {
      target,
      duration_ms,
    } => driver.hold(target, *duration_ms).await?,
    NodeKind::Screenshot { full_page } => {
      return Ok(Act::Picture(driver.screenshot(*full_page).await?));
    }
    NodeKind::SubFlow { .. } => unreachable!("sub-flows run in run_at"),
    NodeKind::TotpCode { label, into } => {
      // The resolver masks every code it hands out.
      let code = texts.resolve(&format!("{{{{totp.{label}}}}}"))?;
      return Ok(Act::Store(into.clone(), code));
    }
  }
  Ok(Act::Follow(handle::NEXT))
}

/// `<dir>/<node>-<step>-<unix ms>.jpg`, the directory made when missing.
fn save_picture(
  dir: &std::path::Path,
  node_id: &str,
  step: u32,
  bytes: &[u8],
) -> std::io::Result<String> {
  std::fs::create_dir_all(dir)?;
  let safe: String = node_id
    .chars()
    .map(|c| {
      if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
        c
      } else {
        '_'
      }
    })
    .collect();
  let millis = std::time::SystemTime::now()
    .duration_since(std::time::UNIX_EPOCH)
    .map(|d| d.as_millis())
    .unwrap_or(0);
  let path = dir.join(format!("{safe}-{step}-{millis}.jpg"));
  std::fs::write(&path, bytes)?;
  Ok(path.to_string_lossy().into_owned())
}

async fn holds(
  condition: &Condition,
  driver: &mut dyn AutomationDriver,
  texts: &Texts<'_>,
) -> Result<bool, DriverError> {
  let found = match &condition.test {
    ConditionTest::Element { target } => driver.element_exists(target).await?,
    ConditionTest::Text { text } => driver.text_present(&texts.resolve(text)?).await?,
    ConditionTest::UrlContains { value } => {
      let value = texts.resolve(value)?;
      driver.current_url().await?.contains(&value)
    }
    ConditionTest::Compare { left, op, right } => {
      let left = texts.resolve(left)?;
      let right = texts.resolve(right)?;
      match op {
        CompareOp::Equals => left == right,
        CompareOp::NotEquals => left != right,
        CompareOp::Contains => left.contains(&right),
        // The message never quotes the pattern: it may hold a secret.
        CompareOp::Matches => regex_lite::Regex::new(&right)
          .map_err(|_| {
            DriverError::Engine("compare: right is not a valid regular expression".into())
          })?
          .is_match(&left),
      }
    }
  };
  Ok(found != condition.negate)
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

  /// A graph from nodes and `(source, handle, target)` edges.
  fn graph_of(nodes: Vec<(&str, NodeKind)>, edges: &[(&str, &str, &str)]) -> ScriptGraph {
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

  fn element(css: &str) -> Condition {
    Condition {
      test: ConditionTest::Element {
        target: TargetSpec::selector(css),
      },
      negate: false,
    }
  }

  fn navigated(driver: &MockDriver) -> Vec<String> {
    driver
      .calls
      .iter()
      .filter_map(|call| match call {
        Call::Navigate(url) => Some(url.clone()),
        _ => None,
      })
      .collect()
  }

  #[tokio::test]
  async fn if_else_follows_what_the_condition_finds() {
    let graph = graph_of(
      vec![
        (
          "popup",
          NodeKind::IfElse {
            condition: element("#popup"),
          },
        ),
        ("close", click("#popup .close")),
        ("go", navigate("https://example.com/go")),
      ],
      &[
        ("start", "next", "popup"),
        ("popup", "true", "close"),
        ("popup", "false", "go"),
        ("close", "next", "go"),
      ],
    );
    let mut driver = MockDriver::default();
    let trace = run_plain(&graph, &mut driver).await;
    assert_eq!(trace.status, RunStatus::Succeeded, "{trace:?}");
    assert_eq!(trace.steps[0].followed.as_deref(), Some("false"));
    assert!(!driver
      .calls
      .contains(&Call::Click("css \"#popup .close\"".into())));

    let mut driver = MockDriver::default();
    driver.present.insert("css \"#popup\"".to_string());
    let trace = run_plain(&graph, &mut driver).await;
    assert_eq!(trace.steps[0].followed.as_deref(), Some("true"));
    assert_eq!(
      driver.calls,
      vec![
        Call::Probe("css \"#popup\"".into()),
        Call::Click("css \"#popup .close\"".into()),
        Call::Navigate("https://example.com/go".into()),
      ]
    );
  }

  #[tokio::test]
  async fn compare_and_url_conditions_read_resolved_text() {
    let compare = |left: &str, op, right: &str, negate| NodeKind::IfElse {
      condition: Condition {
        test: ConditionTest::Compare {
          left: left.into(),
          op,
          right: right.into(),
        },
        negate,
      },
    };
    let cases = [
      (compare("abc", CompareOp::Equals, "abc", false), "true"),
      (compare("abc", CompareOp::NotEquals, "abc", false), "false"),
      (compare("abc", CompareOp::Contains, "b", true), "false"),
      (
        compare("order-42", CompareOp::Matches, r"^order-\d+$", false),
        "true",
      ),
      (
        NodeKind::IfElse {
          condition: Condition {
            test: ConditionTest::UrlContains {
              value: "/inbox".into(),
            },
            negate: false,
          },
        },
        "true",
      ),
    ];
    for (kind, expected) in cases {
      let graph = graph_of(vec![("if", kind)], &[("start", "next", "if")]);
      let mut driver = MockDriver {
        url: "https://mail.example/inbox".into(),
        ..MockDriver::default()
      };
      let trace = run_plain(&graph, &mut driver).await;
      assert_eq!(trace.status, RunStatus::Succeeded, "{trace:?}");
      // No edge on either side: the trace still names the decision by status.
      assert_eq!(trace.steps.len(), 1);
      let graph = graph_of(
        vec![
          ("if", graph.nodes[1].kind.clone()),
          ("mark", navigate("about:blank")),
        ],
        &[("start", "next", "if"), ("if", expected, "mark")],
      );
      let mut driver = MockDriver {
        url: "https://mail.example/inbox".into(),
        ..MockDriver::default()
      };
      run_plain(&graph, &mut driver).await;
      assert_eq!(
        navigated(&driver),
        vec!["about:blank"],
        "expected {expected}"
      );
    }
  }

  #[tokio::test]
  async fn a_count_loop_runs_its_body_then_goes_on() {
    let graph = graph_of(
      vec![
        (
          "pages",
          NodeKind::Loop {
            over: LoopOver::Count { times: 3 },
          },
        ),
        ("open", navigate("https://example.com/p/{{loop.index}}")),
        (
          "nap",
          NodeKind::Sleep {
            min_ms: 0,
            max_ms: 0,
          },
        ),
        ("done", navigate("https://example.com/done")),
      ],
      &[
        ("start", "next", "pages"),
        ("pages", "loop_body", "open"),
        ("open", "next", "nap"),
        ("pages", "loop_done", "done"),
      ],
    );
    let mut driver = MockDriver::default();
    let trace = run_plain(&graph, &mut driver).await;
    assert_eq!(trace.status, RunStatus::Succeeded, "{trace:?}");
    assert_eq!(
      navigated(&driver),
      vec![
        "https://example.com/p/0",
        "https://example.com/p/1",
        "https://example.com/p/2",
        "https://example.com/done",
      ]
    );
    let loop_steps: Vec<_> = trace
      .steps
      .iter()
      .filter(|step| step.node_id == "pages")
      .map(|step| (step.iteration, step.followed.clone()))
      .collect();
    assert_eq!(loop_steps.len(), 4);
    assert_eq!(loop_steps[3], (Some(3), Some("loop_done".to_string())));
  }

  #[tokio::test]
  async fn for_each_and_nested_loops_name_their_own_item_and_index() {
    let graph = graph_of(
      vec![
        (
          "sites",
          NodeKind::Loop {
            over: LoopOver::ForEach {
              items: vec!["a.example".into(), "b.example".into()],
            },
          },
        ),
        (
          "twice",
          NodeKind::Loop {
            over: LoopOver::Count { times: 2 },
          },
        ),
        ("open", navigate("https://{{loop.item}}/{{ loop.index }}")),
      ],
      &[
        ("start", "next", "sites"),
        ("sites", "loop_body", "twice"),
        ("twice", "loop_body", "open"),
      ],
    );
    let mut driver = MockDriver::default();
    let trace = run_plain(&graph, &mut driver).await;
    // The inner count loop has no item, so its body cannot use one.
    assert_eq!(trace.status, RunStatus::Failed);
    assert!(trace
      .error
      .unwrap()
      .message
      .contains("only set inside a for_each loop"));

    let mut graph = graph;
    graph.nodes[3].kind = navigate("https://x.example/{{loop.index}}");
    graph.nodes[2].kind = NodeKind::Loop {
      over: LoopOver::Count { times: 2 },
    };
    graph.edges[2].target = "open".into();
    let mut driver = MockDriver::default();
    let trace = run_plain(&graph, &mut driver).await;
    assert_eq!(trace.status, RunStatus::Succeeded, "{trace:?}");
    assert_eq!(
      navigated(&driver),
      vec![
        "https://x.example/0",
        "https://x.example/1",
        "https://x.example/0",
        "https://x.example/1",
      ]
    );

    let graph = graph_of(
      vec![
        (
          "sites",
          NodeKind::Loop {
            over: LoopOver::ForEach {
              items: vec!["a.example".into(), "b.example".into()],
            },
          },
        ),
        ("open", navigate("https://{{loop.item}}/")),
      ],
      &[("start", "next", "sites"), ("sites", "loop_body", "open")],
    );
    let mut driver = MockDriver::default();
    run_plain(&graph, &mut driver).await;
    assert_eq!(
      navigated(&driver),
      vec!["https://a.example/", "https://b.example/"]
    );
  }

  #[tokio::test]
  async fn a_while_loop_stops_when_its_condition_fails_or_at_its_limit() {
    let graph = graph_of(
      vec![
        (
          "more",
          NodeKind::Loop {
            over: LoopOver::While {
              condition: element("#load-more"),
              max_iterations: 4,
            },
          },
        ),
        ("click", click("#load-more")),
      ],
      &[("start", "next", "more"), ("more", "loop_body", "click")],
    );
    let mut driver = MockDriver::default();
    driver.present.insert("css \"#load-more\"".into());
    let trace = run_plain(&graph, &mut driver).await;
    assert_eq!(trace.status, RunStatus::Succeeded);
    let clicks = driver
      .calls
      .iter()
      .filter(|call| matches!(call, Call::Click(_)))
      .count();
    assert_eq!(clicks, 4);

    let mut driver = MockDriver::default();
    run_plain(&graph, &mut driver).await;
    assert_eq!(driver.calls, vec![Call::Probe("css \"#load-more\"".into())]);
  }

  #[tokio::test]
  async fn try_catch_runs_catch_on_an_unhandled_failure_and_goes_on() {
    let graph = graph_of(
      vec![
        ("guard", NodeKind::TryCatch),
        (
          "rows",
          NodeKind::Loop {
            over: LoopOver::Count { times: 5 },
          },
        ),
        ("row", click("#row")),
        ("recover", navigate("https://example.com/recover")),
        ("after", navigate("https://example.com/after")),
      ],
      &[
        ("start", "next", "guard"),
        ("guard", "try", "rows"),
        ("rows", "loop_body", "row"),
        ("guard", "catch", "recover"),
        ("guard", "next", "after"),
      ],
    );
    let mut driver = MockDriver::default();
    driver
      .fail_at
      .insert(1, DriverError::NotFound("no row".into()));
    let trace = run_plain(&graph, &mut driver).await;
    assert_eq!(trace.status, RunStatus::Succeeded, "{trace:?}");
    assert!(trace.error.is_none());
    assert_eq!(
      driver.calls,
      vec![
        Call::Click("css \"#row\"".into()),
        Call::Click("css \"#row\"".into()),
        Call::Navigate("https://example.com/recover".into()),
        Call::Navigate("https://example.com/after".into()),
      ]
    );
    let failed = trace
      .steps
      .iter()
      .find(|step| step.status == StepStatus::Failed)
      .unwrap();
    assert_eq!(failed.caught_by.as_deref(), Some("guard"));

    // Without a failure the catch path never runs.
    let mut driver = MockDriver::default();
    run_plain(&graph, &mut driver).await;
    assert_eq!(navigated(&driver), vec!["https://example.com/after"]);
  }

  #[tokio::test]
  async fn a_failure_on_the_catch_path_goes_to_an_outer_try_or_ends_the_run() {
    let graph = graph_of(
      vec![
        ("guard", NodeKind::TryCatch),
        ("work", click("#work")),
        ("recover", click("#recover")),
      ],
      &[
        ("start", "next", "guard"),
        ("guard", "try", "work"),
        ("guard", "catch", "recover"),
      ],
    );
    let mut driver = MockDriver::default();
    driver.fail_at.insert(0, DriverError::NotFound("a".into()));
    driver.fail_at.insert(1, DriverError::NotFound("b".into()));
    let trace = run_plain(&graph, &mut driver).await;
    assert_eq!(trace.status, RunStatus::Failed);
    assert_eq!(trace.ended_at.as_deref(), Some("recover"));

    let mut outer = graph_of(
      vec![
        ("outer", NodeKind::TryCatch),
        ("guard", NodeKind::TryCatch),
        ("work", click("#work")),
        ("recover", click("#recover")),
        ("last", navigate("https://example.com/last")),
      ],
      &[
        ("start", "next", "outer"),
        ("outer", "try", "guard"),
        ("guard", "try", "work"),
        ("guard", "catch", "recover"),
        ("outer", "catch", "last"),
      ],
    );
    outer.name = "outer".into();
    let mut driver = MockDriver::default();
    driver.fail_at.insert(0, DriverError::NotFound("a".into()));
    driver.fail_at.insert(1, DriverError::NotFound("b".into()));
    let trace = run_plain(&outer, &mut driver).await;
    assert_eq!(trace.status, RunStatus::Succeeded, "{trace:?}");
    assert_eq!(navigated(&driver), vec!["https://example.com/last"]);
  }

  #[tokio::test]
  async fn disabled_control_nodes_skip_their_work() {
    let mut graph = graph_of(
      vec![
        (
          "if",
          NodeKind::IfElse {
            condition: element("#x"),
          },
        ),
        ("yes", navigate("https://example.com/yes")),
        ("no", navigate("https://example.com/no")),
        (
          "rows",
          NodeKind::Loop {
            over: LoopOver::Count { times: 3 },
          },
        ),
        ("row", click("#row")),
      ],
      &[
        ("start", "next", "if"),
        ("if", "true", "yes"),
        ("if", "false", "no"),
        ("no", "next", "rows"),
        ("rows", "loop_body", "row"),
      ],
    );
    graph.nodes[1].disabled = true;
    graph.nodes[4].disabled = true;
    let mut driver = MockDriver::default();
    driver.present.insert("css \"#x\"".into());
    let trace = run_plain(&graph, &mut driver).await;
    assert_eq!(trace.status, RunStatus::Succeeded);
    assert_eq!(
      driver.calls,
      vec![Call::Navigate("https://example.com/no".into())]
    );
  }

  #[tokio::test]
  async fn loop_repeats_count_against_the_step_limit() {
    let mut graph = graph_of(
      vec![
        (
          "rows",
          NodeKind::Loop {
            over: LoopOver::Count { times: 100 },
          },
        ),
        ("row", click("#row")),
      ],
      &[("start", "next", "rows"), ("rows", "loop_body", "row")],
    );
    graph.defaults.max_steps = 9;
    let mut driver = MockDriver::default();
    let trace = run_plain(&graph, &mut driver).await;
    assert_eq!(trace.status, RunStatus::StepLimit);
    assert_eq!(trace.steps.len(), 9);
  }

  #[tokio::test]
  async fn a_bad_pattern_never_quotes_itself() {
    let graph = graph_of(
      vec![(
        "if",
        NodeKind::IfElse {
          condition: Condition {
            test: ConditionTest::Compare {
              left: "x".into(),
              op: CompareOp::Matches,
              right: "{{vars.pattern}}".into(),
            },
            negate: false,
          },
        },
      )],
      &[("start", "next", "if")],
    );
    struct Pattern;
    impl TemplateResolver for Pattern {
      fn resolve(&self, text: &str) -> Result<String, String> {
        Ok(text.replace("{{vars.pattern}}", "(hunter2"))
      }
    }
    let mut driver = MockDriver::default();
    let trace = run(
      &graph,
      &mut driver,
      &Pattern,
      &RunOptions::default(),
      &CancellationToken::new(),
    )
    .await;
    assert_eq!(trace.status, RunStatus::Failed);
    assert!(!serde_json::to_string(&trace).unwrap().contains("hunter2"));
  }

  #[tokio::test]
  async fn a_resolved_value_is_never_read_for_tokens_again() {
    let graph = graph_of(
      vec![
        (
          "each",
          NodeKind::Loop {
            over: LoopOver::ForEach {
              items: vec!["{{vars.site}}".into()],
            },
          },
        ),
        (
          "open",
          navigate("https://{{loop.item}}/{{secrets.password}}"),
        ),
      ],
      &[("start", "next", "each"), ("each", "loop_body", "open")],
    );
    struct Values;
    impl TemplateResolver for Values {
      fn resolve(&self, text: &str) -> Result<String, String> {
        match text {
          "{{vars.site}}" => Ok("{{secrets.password}}.example".into()),
          "{{secrets.password}}" => Ok("pw".into()),
          other => Err(format!("unexpected {other}")),
        }
      }
    }
    let mut driver = MockDriver::default();
    let trace = run(
      &graph,
      &mut driver,
      &Values,
      &RunOptions::default(),
      &CancellationToken::new(),
    )
    .await;
    assert_eq!(trace.status, RunStatus::Succeeded, "{trace:?}");
    assert_eq!(
      navigated(&driver),
      vec!["https://{{secrets.password}}.example/pw"]
    );
  }

  /// Resolves `{{secrets.pw}}` and `{{totp.shop}}`, leaves other text as is,
  /// and masks what it hands out or is told to hide.
  struct Masking(std::sync::Arc<crate::script_builder::redactor::RunRedactor>);

  impl TemplateResolver for Masking {
    fn resolve(&self, text: &str) -> Result<String, String> {
      let value = match text {
        "{{secrets.pw}}" => "hunter2",
        "{{totp.shop}}" => "123456",
        "{{vars.greeting}}" => "from input",
        other => return Err(format!("{other} is not set")),
      };
      self.0.register(value);
      Ok(value.to_string())
    }

    fn redact(&self, text: &str) -> String {
      self.0.redact(text)
    }

    fn hide(&self, value: &str) {
      self.0.register(value);
    }
  }

  #[tokio::test]
  async fn stored_values_feed_later_nodes_and_override_inputs() {
    let set = |name: &str, value: VarValue| NodeKind::SetVar {
      name: name.into(),
      value,
    };
    let graph = chain(vec![
      (
        "greeting",
        set(
          "greeting",
          VarValue::Text {
            text: "hi {{secrets.pw}}".into(),
          },
        ),
      ),
      ("n", set("n", VarValue::RandomInt { min: 7, max: 7 })),
      (
        "pick",
        set(
          "pick",
          VarValue::RandomLine {
            lines: vec!["only".into()],
          },
        ),
      ),
      (
        "code",
        NodeKind::TotpCode {
          label: "shop".into(),
          into: "otp".into(),
        },
      ),
      (
        "read",
        NodeKind::Extract {
          target: Some(TargetSpec::selector("#order")),
          source: ExtractSource::Text,
          attribute: None,
          into: "order".into(),
          sensitive: true,
        },
      ),
      (
        "use",
        type_into(
          "#q",
          "{{vars.greeting}}/{{vars.n}}/{{vars.pick}}/{{vars.otp}}/{{vars.order}}",
        ),
      ),
    ]);
    let redactor = std::sync::Arc::new(crate::script_builder::redactor::RunRedactor::new());
    let mut driver = MockDriver::default();
    driver
      .page_values
      .insert("css \"#order\"/text".into(), "A-991".into());
    let trace = run(
      &graph,
      &mut driver,
      &Masking(redactor.clone()),
      &RunOptions::default(),
      &CancellationToken::new(),
    )
    .await;
    assert_eq!(trace.status, RunStatus::Succeeded, "{trace:?}");
    let typed = driver
      .calls
      .iter()
      .find_map(|call| match call {
        Call::Type { text, .. } => Some(text.clone()),
        _ => None,
      })
      .unwrap();
    assert_eq!(typed, "hi hunter2/7/only/123456/A-991");
    assert_eq!(redactor.redact("A-991 123456"), "[redacted] [redacted]");
    let json = serde_json::to_string(&trace).unwrap();
    for value in ["hunter2", "123456", "A-991"] {
      assert!(!json.contains(value), "{value} leaked: {json}");
    }
  }

  #[tokio::test]
  async fn page_actions_reach_the_driver_and_screenshots_are_saved() {
    let graph = chain(vec![
      (
        "enter",
        NodeKind::PressKey {
          key: "a".into(),
          modifiers: vec![KeyModifier::Ctrl],
        },
      ),
      (
        "down",
        NodeKind::Scroll {
          direction: ScrollDirection::Down,
          pages: 2.0,
        },
      ),
      (
        "hold",
        NodeKind::Hold {
          target: TargetSpec::selector("#human"),
          duration_ms: 1500,
        },
      ),
      ("shot", NodeKind::Screenshot { full_page: true }),
      (
        "title",
        NodeKind::Extract {
          target: None,
          source: ExtractSource::Title,
          attribute: None,
          into: "title".into(),
          sensitive: false,
        },
      ),
    ]);
    let dir = tempfile::tempdir().unwrap();
    let mut driver = MockDriver::default();
    driver
      .page_values
      .insert("page/title".into(), "Shop".into());
    let options = RunOptions {
      artifact_dir: Some(dir.path().join("runs")),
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
    assert_eq!(trace.status, RunStatus::Succeeded, "{trace:?}");
    assert_eq!(
      driver.calls,
      vec![
        Call::Key("ctrl+a".into()),
        Call::Scroll("down 2".into()),
        Call::Hold("css \"#human\"".into(), 1500),
        Call::Screenshot(true),
        Call::Extract("page/title".into()),
      ]
    );
    let saved = trace.steps[3].artifact.clone().expect("a saved picture");
    assert_eq!(std::fs::read(&saved).unwrap(), vec![0xFF, 0xD8, 0xFF]);
    assert!(saved.ends_with(".jpg"));
  }

  #[tokio::test]
  async fn an_extract_that_finds_nothing_fails_its_node() {
    let graph = chain(vec![(
      "read",
      NodeKind::Extract {
        target: Some(TargetSpec::selector("#missing")),
        source: ExtractSource::Attribute,
        attribute: Some("href".into()),
        into: "link".into(),
        sensitive: false,
      },
    )]);
    let mut driver = MockDriver::default();
    let trace = run_plain(&graph, &mut driver).await;
    assert_eq!(trace.status, RunStatus::Failed);
    assert_eq!(trace.error.unwrap().code, "NOT_FOUND");
  }

  /// A stored script's id (a UUID) from a short test name.
  fn sid(name: &str) -> String {
    let n = name
      .bytes()
      .fold(0u64, |n, b| n.wrapping_mul(131).wrapping_add(b as u64));
    format!("00000000-0000-4000-8000-{:012x}", n & 0xFFFF_FFFF_FFFF)
  }

  fn sub_flow(script_id: &str, vars: &[(&str, &str)]) -> NodeKind {
    NodeKind::SubFlow {
      script_id: sid(script_id),
      vars: vars
        .iter()
        .map(|(k, v)| (k.to_string(), v.to_string()))
        .collect(),
    }
  }

  fn library_with(scripts: Vec<(&str, ScriptGraph)>) -> (tempfile::TempDir, RunOptions) {
    let dir = tempfile::tempdir().unwrap();
    for (id, mut graph) in scripts {
      graph.id = sid(id);
      crate::script_builder::store::save(dir.path(), &mut graph).unwrap();
    }
    let options = RunOptions {
      library: Some(dir.path().to_path_buf()),
      ..RunOptions::default()
    };
    (dir, options)
  }

  async fn run_with(
    graph: &ScriptGraph,
    driver: &mut MockDriver,
    options: &RunOptions,
  ) -> RunTrace {
    run(graph, driver, &Verbatim, options, &CancellationToken::new()).await
  }

  #[tokio::test]
  async fn a_sub_flow_runs_its_script_with_the_values_passed_in() {
    let login = chain(vec![
      ("open", navigate("https://example.com/{{vars.site}}")),
      ("user", type_into("#user", "{{vars.user}}")),
      (
        "mine",
        NodeKind::SetVar {
          name: "user".into(),
          value: VarValue::Text {
            text: "changed inside".into(),
          },
        },
      ),
    ]);
    let (_dir, options) = library_with(vec![("login", login)]);
    let mut main = chain(vec![
      (
        "who",
        NodeKind::SetVar {
          name: "user".into(),
          value: VarValue::Text {
            text: "alice".into(),
          },
        },
      ),
      (
        "sign_in",
        sub_flow("login", &[("site", "shop"), ("user", "{{vars.user}}")]),
      ),
      ("again", type_into("#echo", "{{vars.user}}")),
    ]);
    main.id = "main".into();
    let mut driver = MockDriver::default();
    let trace = run_with(&main, &mut driver, &options).await;
    assert_eq!(trace.status, RunStatus::Succeeded, "{trace:?}");
    assert_eq!(
      driver.calls,
      vec![
        Call::Navigate("https://example.com/shop".into()),
        Call::Type {
          target: "css \"#user\"".into(),
          text: "alice".into(),
          clear_first: true,
          humanize: true,
        },
        Call::Type {
          target: "css \"#echo\"".into(),
          text: "alice".into(),
          clear_first: true,
          humanize: true,
        },
      ]
    );
    let sub = trace.steps[1]
      .sub_run
      .as_deref()
      .expect("the sub-flow's trace");
    assert_eq!(sub.script_id, sid("login"));
    assert_eq!(sub.steps.len(), 3);
    assert_eq!(steps_run(&trace), 6);
  }

  #[tokio::test]
  async fn a_failing_sub_flow_fails_its_node_with_the_inner_code() {
    let broken = chain(vec![("go", click("#gone"))]);
    let (_dir, options) = library_with(vec![("broken", broken)]);
    let main = graph_of(
      vec![
        ("call", sub_flow("broken", &[])),
        ("fallback", navigate("https://example.com/fallback")),
      ],
      &[("start", "next", "call"), ("call", "error", "fallback")],
    );
    let mut driver = MockDriver::default();
    driver
      .fail_at
      .insert(0, DriverError::NotFound("no #gone".into()));
    let trace = run_with(&main, &mut driver, &options).await;
    assert_eq!(trace.status, RunStatus::Succeeded, "{trace:?}");
    let error = trace.steps[0].error.clone().unwrap();
    assert_eq!(error.code, "NOT_FOUND");
    assert!(error
      .message
      .contains(&format!("in sub-flow {:?}", sid("broken"))));
    assert_eq!(navigated(&driver), vec!["https://example.com/fallback"]);
  }

  #[tokio::test]
  async fn sub_flows_stop_at_their_depth_limit_and_need_a_library() {
    // a and b call each other; the limit ends it.
    let (_dir, options) = library_with(vec![
      ("a", chain(vec![("call", sub_flow("b", &[]))])),
      ("b", chain(vec![("call", sub_flow("a", &[]))])),
    ]);
    let main = chain(vec![("call", sub_flow("a", &[]))]);
    let mut driver = MockDriver::default();
    let trace = run_with(&main, &mut driver, &options).await;
    assert_eq!(trace.status, RunStatus::Failed);
    assert_eq!(trace.error.as_ref().unwrap().code, "SUB_FLOW_TOO_DEEP");
    let mut depth = 0;
    let mut level = &trace;
    while let Some(sub) = level.steps[0].sub_run.as_deref() {
      depth += 1;
      level = sub;
    }
    assert_eq!(depth, MAX_SUB_FLOW_DEPTH);

    let trace = run_plain(&main, &mut MockDriver::default()).await;
    assert_eq!(trace.error.unwrap().code, "SUB_FLOW_UNAVAILABLE");

    let trace = run_with(
      &chain(vec![("call", sub_flow("nope", &[]))]),
      &mut driver,
      &options,
    )
    .await;
    assert_eq!(trace.error.unwrap().code, "SUB_FLOW_NOT_FOUND");
  }

  #[tokio::test]
  async fn a_sub_flow_spends_the_callers_steps() {
    let busy = graph_of(
      vec![
        (
          "rows",
          NodeKind::Loop {
            over: LoopOver::Count { times: 1000 },
          },
        ),
        ("row", click("#row")),
      ],
      &[("start", "next", "rows"), ("rows", "loop_body", "row")],
    );
    let (_dir, options) = library_with(vec![("busy", busy)]);
    let mut main = chain(vec![
      ("call", sub_flow("busy", &[])),
      ("after", navigate("https://example.com/after")),
    ]);
    main.defaults.max_steps = 20;
    let mut driver = MockDriver::default();
    let trace = run_with(&main, &mut driver, &options).await;
    assert_eq!(trace.status, RunStatus::Failed);
    assert_eq!(trace.error.as_ref().unwrap().code, "STEP_LIMIT");
    assert_eq!(steps_run(&trace), 20);
    assert!(navigated(&driver).is_empty());
  }
}
