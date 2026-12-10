//! One script over many profiles (Fase 5.2): a few at a time, starts spaced
//! by a random pause, each profile with its own dataset row, abortable.
//!
//! A batch lives in memory while the app runs; `status` reads it, `abort`
//! cancels what waits and what runs. Each profile's trace is redacted before
//! it is kept.

use super::executor::{RunStatus, RunTrace, StepError};
use super::model::ScriptGraph;
use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap};
use std::sync::{Arc, LazyLock, Mutex};
use std::time::Duration;
use tokio::sync::Semaphore;
use tokio_util::sync::CancellationToken;

pub const MAX_PROFILES: usize = 500;
pub const MAX_CONCURRENCY: u32 = 10;
pub const MAX_STAGGER_MS: u64 = 600_000;
/// Finished batches kept for `status`, newest first.
const KEEP_FINISHED: usize = 20;

#[derive(Debug, Clone, Deserialize)]
pub struct BatchRequest {
  pub script_id: String,
  pub profile_ids: Vec<String>,
  /// `{{vars.*}}` for every profile.
  #[serde(default)]
  pub vars: BTreeMap<String, String>,
  /// Row `i` is bound to `profile_ids[i]` as `{{row.*}}`.
  #[serde(default)]
  pub dataset: Option<Dataset>,
  #[serde(default = "default_concurrency")]
  pub concurrency: u32,
  /// The pause before each start after the first, at random in this range.
  #[serde(default)]
  pub stagger_min_ms: u64,
  #[serde(default)]
  pub stagger_max_ms: u64,
  /// Launch a profile that is not running (default), or fail it.
  #[serde(default = "yes")]
  pub launch: bool,
  /// Stop the profiles the batch launched once their run ends.
  #[serde(default)]
  pub stop_after: bool,
}

fn default_concurrency() -> u32 {
  2
}

fn yes() -> bool {
  true
}

#[derive(Debug, Clone, Deserialize)]
#[serde(tag = "format", rename_all = "snake_case")]
pub enum Dataset {
  /// Comma-separated, the first line naming the columns; quotes as in
  /// RFC 4180.
  Csv { text: String },
  /// An array of objects; numbers and booleans become their text.
  Json {
    rows: Vec<serde_json::Map<String, serde_json::Value>>,
  },
}

impl Dataset {
  pub fn rows(&self) -> Result<Vec<BTreeMap<String, String>>, String> {
    match self {
      Dataset::Csv { text } => csv_rows(text),
      Dataset::Json { rows } => rows
        .iter()
        .enumerate()
        .map(|(index, row)| {
          row
            .iter()
            .map(|(key, value)| {
              let text = match value {
                serde_json::Value::String(text) => text.clone(),
                serde_json::Value::Number(n) => n.to_string(),
                serde_json::Value::Bool(b) => b.to_string(),
                serde_json::Value::Null => String::new(),
                _ => {
                  return Err(format!(
                    "row {} column {key:?} is not a plain value",
                    index + 1
                  ))
                }
              };
              Ok((key.clone(), text))
            })
            .collect()
        })
        .collect(),
    }
  }
}

/// Records of a CSV text: fields split on commas, a quoted field may hold
/// commas, line breaks and `""` for a quote.
fn csv_records(text: &str) -> Result<Vec<Vec<String>>, String> {
  let mut records = Vec::new();
  let mut record = Vec::new();
  let mut field = String::new();
  let mut quoted = false;
  let mut chars = text.trim_start_matches('\u{feff}').chars().peekable();
  while let Some(c) = chars.next() {
    if quoted {
      match c {
        '"' if chars.peek() == Some(&'"') => {
          chars.next();
          field.push('"');
        }
        '"' => quoted = false,
        _ => field.push(c),
      }
      continue;
    }
    match c {
      '"' if field.is_empty() => quoted = true,
      ',' => record.push(std::mem::take(&mut field)),
      '\r' => {}
      '\n' => {
        record.push(std::mem::take(&mut field));
        records.push(std::mem::take(&mut record));
      }
      _ => field.push(c),
    }
  }
  if quoted {
    return Err("a quoted field is never closed".to_string());
  }
  if !field.is_empty() || !record.is_empty() {
    record.push(field);
    records.push(record);
  }
  records.retain(|record| !(record.len() == 1 && record[0].trim().is_empty()));
  Ok(records)
}

fn csv_rows(text: &str) -> Result<Vec<BTreeMap<String, String>>, String> {
  let mut records = csv_records(text)?.into_iter();
  let header: Vec<String> = records
    .next()
    .ok_or_else(|| "the CSV is empty".to_string())?
    .into_iter()
    .map(|name| name.trim().to_string())
    .collect();
  if header.iter().any(String::is_empty) {
    return Err("a CSV column has no name".to_string());
  }
  records
    .enumerate()
    .map(|(index, record)| {
      if record.len() != header.len() {
        return Err(format!(
          "CSV line {} has {} fields, the header {}",
          index + 2,
          record.len(),
          header.len()
        ));
      }
      Ok(header.iter().cloned().zip(record).collect())
    })
    .collect()
}

/// What a batch needs from the app. `LocalHost` is the real one.
#[async_trait]
pub trait BatchHost: Send + Sync {
  async fn is_running(&self, profile_id: &str) -> Result<bool, String>;
  async fn launch(&self, profile_id: &str) -> Result<(), String>;
  async fn stop(&self, profile_id: &str) -> Result<(), String>;
  /// Run the script on the profile and return its redacted trace.
  async fn run(
    &self,
    graph: &ScriptGraph,
    profile_id: &str,
    vars: BTreeMap<String, String>,
    row: BTreeMap<String, String>,
    cancel: &CancellationToken,
  ) -> Result<RunTrace, String>;
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum BatchState {
  Running,
  Finished,
  Aborted,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ItemStatus {
  Queued,
  Running,
  Succeeded,
  Failed,
  Cancelled,
}

#[derive(Debug, Clone, Serialize)]
pub struct BatchItem {
  pub profile_id: String,
  pub status: ItemStatus,
  /// The batch launched this profile's browser.
  pub launched: bool,
  #[serde(skip_serializing_if = "Option::is_none")]
  pub started_at: Option<u64>,
  #[serde(skip_serializing_if = "Option::is_none")]
  pub finished_at: Option<u64>,
  #[serde(skip_serializing_if = "Option::is_none")]
  pub error: Option<StepError>,
  #[serde(skip_serializing_if = "Option::is_none")]
  pub trace: Option<RunTrace>,
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct Counts {
  pub queued: usize,
  pub running: usize,
  pub succeeded: usize,
  pub failed: usize,
  pub cancelled: usize,
}

#[derive(Debug, Clone, Serialize)]
pub struct BatchStatus {
  pub batch_id: String,
  pub script_id: String,
  pub state: BatchState,
  pub created_at: u64,
  #[serde(skip_serializing_if = "Option::is_none")]
  pub finished_at: Option<u64>,
  pub counts: Counts,
  pub items: Vec<BatchItem>,
}

impl BatchStatus {
  fn recount(&mut self) {
    let mut counts = Counts::default();
    for item in &self.items {
      match item.status {
        ItemStatus::Queued => counts.queued += 1,
        ItemStatus::Running => counts.running += 1,
        ItemStatus::Succeeded => counts.succeeded += 1,
        ItemStatus::Failed => counts.failed += 1,
        ItemStatus::Cancelled => counts.cancelled += 1,
      }
    }
    self.counts = counts;
  }

  /// The status without the per-profile traces.
  pub fn summary(&self) -> Self {
    let mut copy = self.clone();
    for item in &mut copy.items {
      item.trace = None;
    }
    copy
  }
}

/// Why a request cannot start, before anything runs.
pub fn check(request: &BatchRequest) -> Result<Vec<BTreeMap<String, String>>, String> {
  let count = request.profile_ids.len();
  if count == 0 || count > MAX_PROFILES {
    return Err(format!("a batch runs 1 to {MAX_PROFILES} profiles"));
  }
  let mut seen = std::collections::HashSet::new();
  if let Some(twice) = request
    .profile_ids
    .iter()
    .find(|id| !seen.insert(id.as_str()))
  {
    return Err(format!("profile {twice} is listed twice"));
  }
  if request.concurrency == 0 || request.concurrency > MAX_CONCURRENCY {
    return Err(format!("concurrency is 1 to {MAX_CONCURRENCY}"));
  }
  if request.stagger_min_ms > request.stagger_max_ms || request.stagger_max_ms > MAX_STAGGER_MS {
    return Err(format!(
      "the stagger needs min <= max <= {MAX_STAGGER_MS} ms"
    ));
  }
  let rows = match &request.dataset {
    None => vec![BTreeMap::new(); count],
    Some(dataset) => {
      let rows = dataset.rows()?;
      if rows.len() < count {
        return Err(format!(
          "the dataset has {} rows for {count} profiles",
          rows.len()
        ));
      }
      rows.into_iter().take(count).collect()
    }
  };
  Ok(rows)
}

struct Batch {
  status: Arc<Mutex<BatchStatus>>,
  cancel: CancellationToken,
}

static BATCHES: LazyLock<Mutex<HashMap<String, Batch>>> = LazyLock::new(Default::default);

fn now_secs() -> u64 {
  super::model::now_secs()
}

fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
  mutex.lock().unwrap_or_else(|e| e.into_inner())
}

/// Start a batch in the background and return its first status.
pub fn start(
  host: Arc<dyn BatchHost>,
  graph: ScriptGraph,
  request: BatchRequest,
) -> Result<BatchStatus, String> {
  let rows = check(&request)?;
  let batch_id = uuid::Uuid::new_v4().to_string();
  let mut status = BatchStatus {
    batch_id: batch_id.clone(),
    script_id: graph.id.clone(),
    state: BatchState::Running,
    created_at: now_secs(),
    finished_at: None,
    counts: Counts::default(),
    items: request
      .profile_ids
      .iter()
      .map(|profile_id| BatchItem {
        profile_id: profile_id.clone(),
        status: ItemStatus::Queued,
        launched: false,
        started_at: None,
        finished_at: None,
        error: None,
        trace: None,
      })
      .collect(),
  };
  status.recount();
  let first = status.clone();
  let status = Arc::new(Mutex::new(status));
  let cancel = CancellationToken::new();
  {
    let mut batches = lock(&BATCHES);
    prune(&mut batches);
    batches.insert(
      batch_id.clone(),
      Batch {
        status: status.clone(),
        cancel: cancel.clone(),
      },
    );
  }
  log::info!(
    "Script batch started batch={batch_id} script={} profiles={} concurrency={}",
    graph.id,
    request.profile_ids.len(),
    request.concurrency
  );
  tauri::async_runtime::spawn(execute(
    host,
    Arc::new(graph),
    request,
    rows,
    status,
    cancel,
  ));
  Ok(first)
}

/// Drop the oldest finished batches beyond `KEEP_FINISHED`.
fn prune(batches: &mut HashMap<String, Batch>) {
  let mut finished: Vec<(u64, String)> = batches
    .iter()
    .filter_map(|(id, batch)| {
      let status = lock(&batch.status);
      (status.state != BatchState::Running).then(|| (status.created_at, id.clone()))
    })
    .collect();
  if finished.len() < KEEP_FINISHED {
    return;
  }
  finished.sort();
  for (_, id) in finished.iter().take(finished.len() + 1 - KEEP_FINISHED) {
    batches.remove(id);
  }
}

pub fn status(batch_id: &str, include_traces: bool) -> Option<BatchStatus> {
  let batches = lock(&BATCHES);
  let status = lock(&batches.get(batch_id)?.status).clone();
  Some(if include_traces {
    status
  } else {
    status.summary()
  })
}

pub fn list() -> Vec<BatchStatus> {
  let batches = lock(&BATCHES);
  let mut all: Vec<BatchStatus> = batches
    .values()
    .map(|batch| lock(&batch.status).summary())
    .collect();
  all.sort_by_key(|status| std::cmp::Reverse(status.created_at));
  all
}

/// Cancel what waits and what runs. `false` when there is no such batch.
pub fn abort(batch_id: &str) -> bool {
  let batches = lock(&BATCHES);
  match batches.get(batch_id) {
    Some(batch) => {
      batch.cancel.cancel();
      true
    }
    None => false,
  }
}

fn update(status: &Mutex<BatchStatus>, index: usize, change: impl FnOnce(&mut BatchItem)) {
  let mut status = lock(status);
  change(&mut status.items[index]);
  status.recount();
}

fn failure(code: &str, message: String) -> StepError {
  StepError {
    code: code.to_string(),
    message,
  }
}

async fn execute(
  host: Arc<dyn BatchHost>,
  graph: Arc<ScriptGraph>,
  request: BatchRequest,
  rows: Vec<BTreeMap<String, String>>,
  status: Arc<Mutex<BatchStatus>>,
  cancel: CancellationToken,
) {
  let permits = Arc::new(Semaphore::new(request.concurrency as usize));
  let mut tasks = tokio::task::JoinSet::new();
  for (index, (profile_id, row)) in request.profile_ids.iter().zip(rows).enumerate() {
    let permit = tokio::select! {
      _ = cancel.cancelled() => break,
      permit = permits.clone().acquire_owned() => permit.expect("the semaphore is never closed"),
    };
    if index > 0 && request.stagger_max_ms > 0 {
      let pause = if request.stagger_min_ms == request.stagger_max_ms {
        request.stagger_min_ms
      } else {
        rand::random_range(request.stagger_min_ms..=request.stagger_max_ms)
      };
      tokio::select! {
        _ = cancel.cancelled() => break,
        _ = tokio::time::sleep(Duration::from_millis(pause)) => {}
      }
    }
    let (host, graph, status, cancel) =
      (host.clone(), graph.clone(), status.clone(), cancel.clone());
    let profile_id = profile_id.clone();
    let vars = request.vars.clone();
    let (launch, stop_after) = (request.launch, request.stop_after);
    tasks.spawn(async move {
      let _permit = permit;
      run_item(
        &*host,
        &graph,
        index,
        &profile_id,
        vars,
        row,
        launch,
        stop_after,
        &status,
        &cancel,
      )
      .await;
    });
  }
  while tasks.join_next().await.is_some() {}

  let mut status = lock(&status);
  for item in &mut status.items {
    if item.status == ItemStatus::Queued {
      item.status = ItemStatus::Cancelled;
    }
  }
  status.state = if cancel.is_cancelled() {
    BatchState::Aborted
  } else {
    BatchState::Finished
  };
  status.finished_at = Some(now_secs());
  status.recount();
  log::info!(
    "Script batch ended batch={} state={:?} succeeded={} failed={} cancelled={}",
    status.batch_id,
    status.state,
    status.counts.succeeded,
    status.counts.failed,
    status.counts.cancelled
  );
}

#[allow(clippy::too_many_arguments)]
async fn run_item(
  host: &dyn BatchHost,
  graph: &ScriptGraph,
  index: usize,
  profile_id: &str,
  vars: BTreeMap<String, String>,
  row: BTreeMap<String, String>,
  launch: bool,
  stop_after: bool,
  status: &Mutex<BatchStatus>,
  cancel: &CancellationToken,
) {
  if cancel.is_cancelled() {
    return;
  }
  update(status, index, |item| {
    item.status = ItemStatus::Running;
    item.started_at = Some(now_secs());
  });

  let mut launched = false;
  let ready = match host.is_running(profile_id).await {
    Ok(true) => Ok(()),
    Ok(false) if !launch => Err(failure(
      "PROFILE_NOT_RUNNING",
      "the profile is not running and the batch does not launch profiles".to_string(),
    )),
    Ok(false) => match host.launch(profile_id).await {
      Ok(()) => {
        launched = true;
        Ok(())
      }
      Err(e) => Err(failure("LAUNCH_FAILED", e)),
    },
    Err(e) => Err(failure("PROFILE_STATUS_FAILED", e)),
  };

  let (item_status, error, trace) = match ready {
    Err(error) => (ItemStatus::Failed, Some(error), None),
    Ok(()) => match host.run(graph, profile_id, vars, row, cancel).await {
      Err(e) => (ItemStatus::Failed, Some(failure("RUN_FAILED", e)), None),
      Ok(trace) => {
        let item_status = match trace.status {
          RunStatus::Succeeded => ItemStatus::Succeeded,
          RunStatus::Cancelled => ItemStatus::Cancelled,
          _ => ItemStatus::Failed,
        };
        (item_status, trace.error.clone(), Some(trace))
      }
    },
  };

  if launched && stop_after {
    if let Err(e) = host.stop(profile_id).await {
      log::warn!("Script batch could not stop profile={profile_id} err=\"{e}\"");
    }
  }
  update(status, index, |item| {
    item.status = item_status;
    item.launched = launched;
    item.finished_at = Some(now_secs());
    item.error = error;
    item.trace = trace;
  });
}

#[cfg(test)]
mod tests {
  use super::*;
  use crate::script_builder::model::{NodeKind, ScriptEdge, ScriptNode};
  use std::sync::atomic::{AtomicUsize, Ordering};

  #[test]
  fn csv_rows_follow_rfc_4180_quotes() {
    let rows = Dataset::Csv {
      text: "\u{feff}email,password,note\r\na@x.com,\"p,1\",\"said \"\"hi\"\"\"\nb@x.com,p2,\"two\nlines\"\n\n".into(),
    }
    .rows()
    .unwrap();
    assert_eq!(rows.len(), 2);
    assert_eq!(rows[0]["password"], "p,1");
    assert_eq!(rows[0]["note"], "said \"hi\"");
    assert_eq!(rows[1]["note"], "two\nlines");

    let short = Dataset::Csv {
      text: "a,b\n1\n".into(),
    };
    assert!(short.rows().unwrap_err().contains("line 2"));
    assert!(Dataset::Csv {
      text: "a\n\"x".into()
    }
    .rows()
    .is_err());
  }

  #[test]
  fn json_rows_take_plain_values() {
    let rows: Dataset = serde_json::from_value(serde_json::json!({
      "format": "json",
      "rows": [{ "n": 1, "ok": true, "s": "x", "none": null }]
    }))
    .unwrap();
    let rows = rows.rows().unwrap();
    assert_eq!(rows[0]["n"], "1");
    assert_eq!(rows[0]["ok"], "true");
    assert_eq!(rows[0]["none"], "");
    let nested: Dataset = serde_json::from_value(serde_json::json!({
      "format": "json", "rows": [{ "o": {} }]
    }))
    .unwrap();
    assert!(nested.rows().is_err());
  }

  fn request(profiles: &[&str]) -> BatchRequest {
    serde_json::from_value(serde_json::json!({
      "script_id": "s",
      "profile_ids": profiles,
    }))
    .unwrap()
  }

  #[test]
  fn a_request_is_checked_before_it_starts() {
    let ok = request(&["a", "b"]);
    assert_eq!(ok.concurrency, 2);
    assert!(ok.launch && !ok.stop_after);
    assert_eq!(check(&ok).unwrap().len(), 2);

    assert!(check(&request(&[])).is_err());
    assert!(check(&request(&["a", "a"])).unwrap_err().contains("twice"));
    let mut bad = request(&["a"]);
    bad.concurrency = 11;
    assert!(check(&bad).is_err());
    let mut bad = request(&["a"]);
    bad.stagger_min_ms = 5;
    assert!(check(&bad).is_err());
    let mut short = request(&["a", "b"]);
    short.dataset = Some(Dataset::Csv {
      text: "x\n1\n".into(),
    });
    assert!(check(&short).unwrap_err().contains("1 rows for 2"));
  }

  #[derive(Default)]
  struct FakeHost {
    running: Mutex<std::collections::HashSet<String>>,
    launched: Mutex<Vec<String>>,
    stopped: Mutex<Vec<String>>,
    rows: Mutex<Vec<(String, BTreeMap<String, String>)>>,
    active: AtomicUsize,
    peak: AtomicUsize,
    run_ms: u64,
    fail: Option<String>,
  }

  #[async_trait]
  impl BatchHost for FakeHost {
    async fn is_running(&self, profile_id: &str) -> Result<bool, String> {
      Ok(lock(&self.running).contains(profile_id))
    }

    async fn launch(&self, profile_id: &str) -> Result<(), String> {
      if self.fail.as_deref() == Some(profile_id) {
        return Err("no browser".into());
      }
      lock(&self.launched).push(profile_id.to_string());
      lock(&self.running).insert(profile_id.to_string());
      Ok(())
    }

    async fn stop(&self, profile_id: &str) -> Result<(), String> {
      lock(&self.stopped).push(profile_id.to_string());
      Ok(())
    }

    async fn run(
      &self,
      graph: &ScriptGraph,
      profile_id: &str,
      _vars: BTreeMap<String, String>,
      row: BTreeMap<String, String>,
      cancel: &CancellationToken,
    ) -> Result<RunTrace, String> {
      let now = self.active.fetch_add(1, Ordering::SeqCst) + 1;
      self.peak.fetch_max(now, Ordering::SeqCst);
      lock(&self.rows).push((profile_id.to_string(), row));
      let cancelled = tokio::select! {
        _ = cancel.cancelled() => true,
        _ = tokio::time::sleep(Duration::from_millis(self.run_ms)) => false,
      };
      self.active.fetch_sub(1, Ordering::SeqCst);
      Ok(RunTrace {
        script_id: graph.id.clone(),
        status: if cancelled {
          RunStatus::Cancelled
        } else {
          RunStatus::Succeeded
        },
        steps: Vec::new(),
        ended_at: None,
        error: None,
        duration_ms: 0,
        validation: None,
      })
    }
  }

  fn script() -> ScriptGraph {
    let mut graph = ScriptGraph::new("batch");
    graph.nodes.push(ScriptNode::new(
      "nap",
      NodeKind::Sleep {
        min_ms: 1,
        max_ms: 1,
      },
    ));
    graph.edges.push(ScriptEdge::new("e", "start", None, "nap"));
    graph
  }

  async fn wait_done(batch_id: &str) -> BatchStatus {
    for _ in 0..500 {
      let current = status(batch_id, true).unwrap();
      if current.state != BatchState::Running {
        return current;
      }
      tokio::time::sleep(Duration::from_millis(10)).await;
    }
    panic!("the batch never ended");
  }

  #[tokio::test]
  async fn five_profiles_two_at_a_time_with_their_rows() {
    let host = Arc::new(FakeHost {
      run_ms: 40,
      fail: Some("p4".into()),
      ..FakeHost::default()
    });
    lock(&host.running).insert("p0".into());
    let mut request = request(&["p0", "p1", "p2", "p3", "p4"]);
    request.stop_after = true;
    request.stagger_max_ms = 5;
    request.dataset = Some(Dataset::Csv {
      text: "user\nu0\nu1\nu2\nu3\nu4\nu5\n".into(),
    });
    let first = start(host.clone(), script(), request).unwrap();
    assert_eq!(first.counts.queued, 5);
    let done = wait_done(&first.batch_id).await;

    assert_eq!(done.state, BatchState::Finished);
    assert_eq!(done.counts.succeeded, 4);
    assert_eq!(done.counts.failed, 1);
    assert_eq!(done.items[4].error.as_ref().unwrap().code, "LAUNCH_FAILED");
    assert_eq!(host.peak.load(Ordering::SeqCst), 2);
    assert!(!done.items[0].launched && done.items[1].launched);
    // Only what the batch launched is stopped.
    let mut stopped = lock(&host.stopped).clone();
    stopped.sort();
    assert_eq!(stopped, ["p1", "p2", "p3"]);
    let rows = lock(&host.rows).clone();
    for (profile, row) in rows {
      assert_eq!(row["user"], profile.replace('p', "u"));
    }
    assert!(status(&first.batch_id, false).unwrap().items[0]
      .trace
      .is_none());
    assert!(list().iter().any(|b| b.batch_id == first.batch_id));
  }

  #[tokio::test]
  async fn an_abort_cancels_what_runs_and_what_waits() {
    let host = Arc::new(FakeHost {
      run_ms: 5_000,
      ..FakeHost::default()
    });
    let mut request = request(&["a", "b", "c", "d"]);
    request.concurrency = 1;
    request.launch = false;
    lock(&host.running).insert("a".into());
    let first = start(host.clone(), script(), request).unwrap();
    tokio::time::sleep(Duration::from_millis(50)).await;
    assert!(abort(&first.batch_id));
    let done = wait_done(&first.batch_id).await;
    assert_eq!(done.state, BatchState::Aborted);
    assert_eq!(done.items[0].status, ItemStatus::Cancelled);
    assert!(done.items[1..]
      .iter()
      .all(|item| item.status == ItemStatus::Cancelled));
    assert!(!abort("missing"));
  }

  #[tokio::test]
  async fn a_profile_that_is_not_running_fails_without_launch() {
    let host = Arc::new(FakeHost::default());
    let mut request = request(&["x"]);
    request.launch = false;
    let first = start(host.clone(), script(), request).unwrap();
    let done = wait_done(&first.batch_id).await;
    assert_eq!(
      done.items[0].error.as_ref().unwrap().code,
      "PROFILE_NOT_RUNNING"
    );
    assert!(lock(&host.launched).is_empty());
  }
}
