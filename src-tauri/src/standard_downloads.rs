//! Downloads of the profile's browser, seen over standard CDP.
//!
//! Standard Chromium saves a download where its settings say, so here the agent can only see them and
//! cancel one that is still running. One browser-level socket per profile
//! turns the events on (`Browser.setDownloadBehavior` with `eventsEnabled`)
//! and keeps the list in memory, in the shape `mcp_views::downloads` reads. It ends with the browser, and the
//! list with it. Paths on this computer are never kept.

use crate::cdp_target::CdpConnection;
use crate::profile::BrowserProfile;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{LazyLock, Mutex};
use std::time::Duration;

/// Downloads kept per profile; the oldest go first.
const MAX_KEPT: usize = 500;
/// How long the browser has to accept the event switch.
const ENABLE_TIMEOUT: Duration = Duration::from_secs(10);
/// Attempts to reach a browser that was just launched, and the pause between.
const LAUNCH_ATTEMPTS: u32 = 10;
const LAUNCH_RETRY: Duration = Duration::from_secs(1);

/// The downloads of one browser, oldest first.
#[derive(Debug, Default)]
pub(crate) struct DownloadList {
  entries: Vec<Value>,
}

impl DownloadList {
  /// Take in one event of the `Browser` domain; others are ignored.
  pub(crate) fn apply(&mut self, method: &str, params: &Value) {
    let Some(guid) = params.get("guid").and_then(Value::as_str) else {
      return;
    };
    match method {
      "Browser.downloadWillBegin" => {
        if self.entries.len() >= MAX_KEPT {
          self.entries.remove(0);
        }
        let mut entry = json!({
          "id": guid,
          "url": params.get("url").cloned().unwrap_or(Value::Null),
          "fileName": params.get("suggestedFilename").cloned().unwrap_or(Value::Null),
          "state": "inProgress",
          "receivedBytes": 0,
        });
        // A tab's main frame carries the tab's target id, so a download
        // started by a page names its tab.
        if let Some(frame) = params.get("frameId").filter(|v| v.is_string()) {
          entry["targetId"] = frame.clone();
        }
        self.entries.push(entry);
      }
      "Browser.downloadProgress" => {
        let Some(entry) = self
          .entries
          .iter_mut()
          .rev()
          .find(|entry| entry["id"] == guid)
        else {
          return;
        };
        for key in ["receivedBytes", "totalBytes"] {
          if let Some(value) = params.get(key).filter(|v| v.is_number()) {
            entry[key] = value.clone();
          }
        }
        if let Some(state) = params.get("state").and_then(Value::as_str) {
          entry["state"] = Value::from(state);
        }
      }
      _ => {}
    }
  }

  /// The list in the shape `mcp_views::downloads` reads.
  pub(crate) fn reply(&self) -> Value {
    json!({ "downloads": self.entries })
  }

  fn state_of(&self, guid: &str) -> Option<&str> {
    self
      .entries
      .iter()
      .rev()
      .find(|entry| entry["id"] == guid)
      .and_then(|entry| entry["state"].as_str())
  }
}

struct Watch {
  generation: u64,
  list: DownloadList,
}

static WATCHES: LazyLock<Mutex<HashMap<String, Watch>>> = LazyLock::new(Default::default);
static GENERATION: AtomicU64 = AtomicU64::new(0);

fn watches() -> std::sync::MutexGuard<'static, HashMap<String, Watch>> {
  WATCHES.lock().unwrap_or_else(|e| e.into_inner())
}

/// Why the downloads of a profile cannot be watched.
#[derive(Debug)]
pub(crate) enum WatchError {
  /// The browser is not running on this computer.
  NotLocal,
  /// The browser refused the events or did not answer.
  Refused(String),
}

impl std::fmt::Display for WatchError {
  fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
    match self {
      Self::NotLocal => f.write_str("the browser is not running on this computer"),
      Self::Refused(reason) => f.write_str(reason),
    }
  }
}

/// Watch the downloads of `profile`'s browser, unless that already happens.
pub(crate) async fn ensure(profile: &BrowserProfile) -> Result<(), WatchError> {
  let profile_id = profile.id.to_string();
  if watches().contains_key(&profile_id) {
    return Ok(());
  }
  let connection = crate::cdp_target::connect_local_browser(profile)
    .await
    .ok_or(WatchError::NotLocal)?;
  start(profile_id, connection).await
}

async fn start(profile_id: String, mut connection: CdpConnection) -> Result<(), WatchError> {
  connection
    .send_command(
      1,
      "Browser.setDownloadBehavior",
      json!({ "behavior": "default", "eventsEnabled": true }),
    )
    .await
    .map_err(|e| WatchError::Refused(e.to_string()))?;
  connection
    .await_reply(1, ENABLE_TIMEOUT)
    .await
    .map_err(|e| WatchError::Refused(e.to_string()))?;

  let generation = GENERATION.fetch_add(1, Ordering::Relaxed) + 1;
  let (go, wait_for_go) = tokio::sync::oneshot::channel::<()>();
  let pump_profile = profile_id.clone();
  let task = tokio::spawn(async move {
    if wait_for_go.await.is_ok() {
      pump(pump_profile, generation, connection).await;
    }
  });
  {
    let mut watches = watches();
    if watches.contains_key(&profile_id) {
      // Another call started one while this one dialed.
      task.abort();
      return Ok(());
    }
    watches.insert(
      profile_id.clone(),
      Watch {
        generation,
        list: DownloadList::default(),
      },
    );
  }
  let _ = go.send(());
  log::info!("Download watch started profile={profile_id}");
  Ok(())
}

async fn pump(profile_id: String, generation: u64, mut connection: CdpConnection) {
  let reason = loop {
    let text = match connection.next_text().await {
      Some(Ok(text)) => text,
      Some(Err(e)) => break e.to_string(),
      None => break "the browser closed the connection".to_string(),
    };
    let message: Value = serde_json::from_str(&text).unwrap_or_default();
    let Some(method) = message.get("method").and_then(Value::as_str) else {
      continue;
    };
    if !method.starts_with("Browser.download") {
      continue;
    }
    let params = message.get("params").cloned().unwrap_or_default();
    let mut watches = watches();
    match watches.get_mut(&profile_id) {
      Some(watch) if watch.generation == generation => watch.list.apply(method, &params),
      _ => return,
    }
  };
  let mut watches = watches();
  if watches
    .get(&profile_id)
    .is_some_and(|watch| watch.generation == generation)
  {
    let watch = watches.remove(&profile_id);
    log::info!(
      "Download watch ended profile={profile_id} downloads={} reason=\"{reason}\"",
      watch.map(|w| w.list.entries.len()).unwrap_or(0)
    );
  }
}

/// Start watching a Fury browser that was just launched, once its debug port
/// answers. A miss is logged; `list_downloads` tries again.
pub(crate) fn watch_after_launch(profile: BrowserProfile) {
  tokio::spawn(async move {
    let mut last = WatchError::NotLocal;
    for _ in 0..LAUNCH_ATTEMPTS {
      match ensure(&profile).await {
        Ok(()) => return,
        Err(e) => last = e,
      }
      tokio::time::sleep(LAUNCH_RETRY).await;
    }
    log::warn!(
      "Download watch not started profile={} err=\"{last}\"",
      profile.id
    );
  });
}

/// The downloads seen in `profile`'s browser, in the shape
/// `mcp_views::downloads` reads. Starts the watch when none runs, so the first call lists nothing
/// begun before it.
pub(crate) async fn list(profile: &BrowserProfile) -> Result<Value, WatchError> {
  ensure(profile).await?;
  Ok(
    watches()
      .get(&profile.id.to_string())
      .map(|watch| watch.list.reply())
      .unwrap_or_else(|| json!({ "downloads": [] })),
  )
}

/// What cancelling download `guid` came to.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Cancel {
  Cancelled,
  /// The download already ended: completed, or cancelled before.
  AlreadyEnded,
  Unknown,
}

/// Cancel download `guid` while it runs.
pub(crate) async fn cancel(profile: &BrowserProfile, guid: &str) -> Result<Cancel, WatchError> {
  ensure(profile).await?;
  let state = watches()
    .get(&profile.id.to_string())
    .and_then(|watch| watch.list.state_of(guid).map(str::to_owned));
  match state.as_deref() {
    None => return Ok(Cancel::Unknown),
    Some("inProgress") => {}
    Some(_) => return Ok(Cancel::AlreadyEnded),
  }
  let mut connection = crate::cdp_target::connect_local_browser(profile)
    .await
    .ok_or(WatchError::NotLocal)?;
  let outcome = connection
    .call(1, "Browser.cancelDownload", json!({ "guid": guid }))
    .await
    .map_err(|e| WatchError::Refused(e.to_string()));
  connection.close().await;
  outcome.map(|_| Cancel::Cancelled)
}

#[cfg(test)]
fn stop(profile_id: &str) {
  watches().remove(profile_id);
}

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn events_build_the_download_list() {
    let mut list = DownloadList::default();
    list.apply(
      "Browser.downloadWillBegin",
      &json!({
        "frameId": "F", "guid": "g1", "url": "https://example.com/a.pdf",
        "suggestedFilename": "a.pdf"
      }),
    );
    list.apply(
      "Browser.downloadProgress",
      &json!({ "guid": "g1", "totalBytes": 10, "receivedBytes": 4, "state": "inProgress" }),
    );
    list.apply("Browser.downloadProgress", &json!({ "guid": "nobody" }));
    list.apply("Page.frameNavigated", &json!({ "guid": "g1" }));

    let reply = list.reply();
    assert_eq!(
      reply,
      json!({ "downloads": [{
        "id": "g1", "url": "https://example.com/a.pdf", "fileName": "a.pdf",
        "state": "inProgress", "receivedBytes": 4, "totalBytes": 10, "targetId": "F"
      }] })
    );
    let view = crate::mcp_views::downloads(&reply, false);
    assert_eq!(view["downloads"][0]["file_name"], "a.pdf");
    assert_eq!(view["downloads"][0]["state"], "in_progress");
    assert_eq!(view["downloads"][0]["tab_id"], "F");
    assert_eq!(view["awaiting"], 0, "nothing waits for a decision on Fury");

    list.apply(
      "Browser.downloadProgress",
      &json!({ "guid": "g1", "totalBytes": 10, "receivedBytes": 10, "state": "completed" }),
    );
    assert_eq!(list.state_of("g1"), Some("completed"));
    assert_eq!(list.state_of("g2"), None);
  }

  #[test]
  fn the_list_keeps_the_newest() {
    let mut list = DownloadList::default();
    for n in 0..=MAX_KEPT {
      list.apply(
        "Browser.downloadWillBegin",
        &json!({ "guid": format!("g{n}"), "url": "u", "suggestedFilename": "f" }),
      );
    }
    assert_eq!(list.entries.len(), MAX_KEPT);
    assert_eq!(list.entries[0]["id"], "g1");
  }

  /// A browser socket that accepts the event switch, then sends a download.
  async fn fake_browser() -> CdpConnection {
    use futures_util::{SinkExt, StreamExt};
    use tokio_tungstenite::tungstenite::Message;
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    tokio::spawn(async move {
      let (socket, _) = listener.accept().await.unwrap();
      let mut stream = tokio_tungstenite::accept_async(socket).await.unwrap();
      while let Some(Ok(Message::Text(text))) = stream.next().await {
        let request: Value = serde_json::from_str(&text).unwrap();
        assert_eq!(request["method"], "Browser.setDownloadBehavior");
        assert_eq!(request["params"]["eventsEnabled"], true);
        let reply = json!({ "id": request["id"], "result": {} });
        stream
          .send(Message::Text(reply.to_string().into()))
          .await
          .unwrap();
        let event = json!({
          "method": "Browser.downloadWillBegin",
          "params": { "guid": "g9", "url": "https://example.com/z.zip", "suggestedFilename": "z.zip" }
        });
        stream
          .send(Message::Text(event.to_string().into()))
          .await
          .unwrap();
      }
    });
    crate::cdp_target::CdpTarget::Local {
      ws_url: format!("ws://127.0.0.1:{port}"),
    }
    .connect()
    .await
    .unwrap()
  }

  #[tokio::test]
  async fn a_watch_turns_the_events_on_and_keeps_what_comes() {
    let profile_id = "standard-downloads-test".to_string();
    start(profile_id.clone(), fake_browser().await)
      .await
      .unwrap();
    let mut listed = Value::Null;
    for _ in 0..50 {
      listed = watches()
        .get(&profile_id)
        .map(|w| w.list.reply())
        .unwrap_or_default();
      if listed["downloads"]
        .as_array()
        .is_some_and(|d| !d.is_empty())
      {
        break;
      }
      tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert_eq!(listed["downloads"][0]["id"], "g9");
    stop(&profile_id);
    assert!(!watches().contains_key(&profile_id));
  }
}
