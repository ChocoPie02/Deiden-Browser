//! The registry of running browsers (Fury cores): what was started for which
//! profile, on which DevTools port, and how to find, open a URL in and stop
//! one, including a browser an earlier run of the app left behind.

use crate::chromium_common::{force_kill_process, terminate_process, wait_for_exit, StopOutcome};
use crate::profile::BrowserProfile;
use reqwest::Client;
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::collections::HashMap;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::Mutex as AsyncMutex;
use tokio_tungstenite::{connect_async, tungstenite::Message};

#[derive(Debug, Clone, Serialize, Deserialize)]
#[allow(non_snake_case)]
pub struct BrowserLaunchResult {
  pub id: String,
  #[serde(alias = "process_id")]
  pub processId: Option<u32>,
  #[serde(alias = "profile_path")]
  pub profilePath: Option<String>,
  pub url: Option<String>,
  pub cdp_port: Option<u16>,
}

/// How long a started browser has to open its DevTools port.
const CDP_READY_LIMIT: Duration = Duration::from_secs(90);
/// How long one DevTools command may take to answer.
const CDP_COMMAND_LIMIT: Duration = Duration::from_secs(60);

struct BrowserInstance {
  process_id: Option<u32>,
  profile_path: Option<String>,
  url: Option<String>,
  cdp_port: Option<u16>,
}

struct RegistryInner {
  instances: HashMap<String, BrowserInstance>,
}

pub struct BrowserRegistry {
  inner: Arc<AsyncMutex<RegistryInner>>,
  http_client: Client,
}

#[derive(Debug, Deserialize)]
pub(crate) struct CdpTarget {
  #[serde(rename = "type")]
  target_type: String,
  #[serde(rename = "webSocketDebuggerUrl")]
  websocket_debugger_url: Option<String>,
}

impl BrowserRegistry {
  fn new() -> Self {
    Self {
      inner: Arc::new(AsyncMutex::new(RegistryInner {
        instances: HashMap::new(),
      })),
      // CDP is always on loopback. Disable env/system proxies so a Windows
      // WinHTTP/IE proxy (or HTTP_PROXY) cannot intercept /json/version and
      // return 502 Bad Gateway while the browser is actually listening.
      http_client: Client::builder()
        .timeout(Duration::from_secs(2))
        .no_proxy()
        .build()
        .expect("Failed to build reqwest client for browser_registry"),
    }
  }

  pub fn instance() -> &'static BrowserRegistry {
    &REGISTRY
  }

  /// Wait until the browser of `profile_id` answers CDP with a page.
  pub(crate) async fn wait_for_cdp_ready_while_running(
    &self,
    port: u16,
    child: &mut tokio::process::Child,
    profile_id: &uuid::Uuid,
  ) -> Result<Vec<CdpTarget>, Box<dyn std::error::Error + Send + Sync>> {
    self
      .wait_for_cdp_ready_within(port, child, profile_id, CDP_READY_LIMIT)
      .await
  }

  async fn wait_for_cdp_ready_within(
    &self,
    port: u16,
    child: &mut tokio::process::Child,
    profile_id: &uuid::Uuid,
    limit: Duration,
  ) -> Result<Vec<CdpTarget>, Box<dyn std::error::Error + Send + Sync>> {
    let url = format!("http://127.0.0.1:{port}/json/version");
    let delay = Duration::from_millis(500);
    // A refused connection can take seconds on Windows, so the wait is bounded
    // by time, not by a count of tries.
    let deadline = std::time::Instant::now() + limit;

    let pid = child.id().unwrap_or_default();
    let mut last_error: Option<String> = None;
    let mut attempt = 0u32;
    while std::time::Instant::now() < deadline {
      attempt += 1;
      if let Ok(Some(status)) = child.try_wait() {
        log::warn!(
          "Browser exited before CDP was ready profile={profile_id} pid={pid} cdp_port={port} status=\"{status}\""
        );
        return Err(
          crate::backend_error_with_detail("WAYFERN_BROWSER_EXITED", status.to_string()).into(),
        );
      }
      match self.http_client.get(&url).send().await {
        Ok(resp) if resp.status().is_success() => {
          log::debug!("CDP port open pid={pid} cdp_port={port} attempts={attempt}");
          return self
            .wait_for_page_targets_while_running(port, child, profile_id)
            .await;
        }
        Ok(resp) => {
          last_error = Some(format!("HTTP {} from {url}", resp.status()));
          tokio::time::sleep(delay).await;
        }
        Err(e) => {
          last_error = Some(format!("request failed: {e}"));
          tokio::time::sleep(delay).await;
        }
      }
    }

    let detail = last_error.unwrap_or_else(|| "no attempts completed".to_string());
    log::warn!(
      "Browser did not answer CDP pid={pid} cdp_port={port} attempts={attempt} err=\"{detail}\""
    );
    Err(
      serde_json::json!({
        "code": "WAYFERN_NOT_RESPONDING",
        "params": {
          "seconds": limit.as_secs().to_string(),
          "detail": format!("CDP not ready on port {port}: {detail}"),
        }
      })
      .to_string()
      .into(),
    )
  }

  // The control port can open before the first tab: wait for a page socket.
  async fn wait_for_page_targets_while_running(
    &self,
    port: u16,
    child: &mut tokio::process::Child,
    profile_id: &uuid::Uuid,
  ) -> Result<Vec<CdpTarget>, Box<dyn std::error::Error + Send + Sync>> {
    let deadline = std::time::Instant::now() + Duration::from_secs(30);
    let pid = child.id().unwrap_or_default();
    loop {
      if let Ok(Some(status)) = child.try_wait() {
        log::warn!(
          "Browser exited before a page was ready profile={profile_id} pid={pid} cdp_port={port} status=\"{status}\""
        );
        return Err(
          crate::backend_error_with_detail("WAYFERN_BROWSER_EXITED", status.to_string()).into(),
        );
      }
      let detail = match self.get_cdp_targets(port).await {
        Ok(mut targets) => {
          targets.retain(|target| {
            target.target_type == "page"
              && target
                .websocket_debugger_url
                .as_ref()
                .is_some_and(|url| !url.is_empty())
          });
          if !targets.is_empty() {
            return Ok(targets);
          }
          "the browser reported no page target with a socket".to_string()
        }
        Err(e) => e.to_string(),
      };
      if std::time::Instant::now() >= deadline {
        return Err(
          crate::backend_error_with_detail(
            "FURY_LAUNCH_FAILED",
            format!("No page target found for CDP: {detail}"),
          )
          .into(),
        );
      }
      tokio::time::sleep(Duration::from_millis(100)).await;
    }
  }

  async fn get_cdp_targets(
    &self,
    port: u16,
  ) -> Result<Vec<CdpTarget>, Box<dyn std::error::Error + Send + Sync>> {
    let url = format!("http://127.0.0.1:{port}/json");
    let resp = self
      .http_client
      .get(&url)
      .send()
      .await?
      .error_for_status()?;
    let targets: Vec<CdpTarget> = resp.json().await?;
    Ok(targets)
  }

  pub(crate) async fn send_cdp_command(
    &self,
    ws_url: &str,
    method: &str,
    params: serde_json::Value,
  ) -> Result<serde_json::Value, Box<dyn std::error::Error + Send + Sync>> {
    match tokio::time::timeout(CDP_COMMAND_LIMIT, self.cdp_exchange(ws_url, method, params)).await {
      Ok(result) => result,
      Err(_) => Err(
        format!(
          "CDP command {method} got no answer in {} s",
          CDP_COMMAND_LIMIT.as_secs()
        )
        .into(),
      ),
    }
  }

  async fn cdp_exchange(
    &self,
    ws_url: &str,
    method: &str,
    params: serde_json::Value,
  ) -> Result<serde_json::Value, Box<dyn std::error::Error + Send + Sync>> {
    let (mut ws_stream, _) = connect_async(ws_url).await?;

    let command = json!({
      "id": 1,
      "method": method,
      "params": params
    });

    use futures_util::sink::SinkExt;
    use futures_util::stream::StreamExt;

    ws_stream
      .send(Message::Text(command.to_string().into()))
      .await?;

    while let Some(msg) = ws_stream.next().await {
      match msg? {
        Message::Text(text) => {
          let response: serde_json::Value = serde_json::from_str(text.as_str())?;
          if response.get("id") == Some(&json!(1)) {
            if let Some(error) = response.get("error") {
              return Err(format!("CDP error: {}", error).into());
            }
            return Ok(response.get("result").cloned().unwrap_or(json!({})));
          }
        }
        Message::Close(_) => break,
        _ => {}
      }
    }

    Err("No response received from CDP".into())
  }

  /// Tracks a started browser, so status, stop and the CDP tools find it.
  pub(crate) async fn register_instance(
    &self,
    process_id: Option<u32>,
    profile_path: &str,
    url: Option<&str>,
    cdp_port: u16,
  ) -> BrowserLaunchResult {
    let id = uuid::Uuid::new_v4().to_string();
    self.inner.lock().await.instances.insert(
      id.clone(),
      BrowserInstance {
        process_id,
        profile_path: Some(profile_path.to_string()),
        url: url.map(str::to_string),
        cdp_port: Some(cdp_port),
      },
    );
    BrowserLaunchResult {
      id,
      processId: process_id,
      profilePath: Some(profile_path.to_string()),
      url: url.map(str::to_string),
      cdp_port: Some(cdp_port),
    }
  }

  pub async fn stop(&self, id: &str) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    // Taken out of the map first, and the lock dropped: a clean shutdown can
    // take seconds, and nothing else should wait on it.
    let instance = {
      let mut inner = self.inner.lock().await;
      inner.instances.remove(id)
    };

    if let Some(instance) = instance {
      if let Some(pid) = instance.process_id {
        let started = std::time::Instant::now();
        let outcome = self.stop_browser_process(pid, instance.cdp_port).await;
        let profile = profile_id_in_path(instance.profile_path.as_deref().unwrap_or_default());
        let elapsed_ms = started.elapsed().as_millis();
        if outcome == StopOutcome::StillRunning {
          log::warn!(
            "Browser stop failed, still running profile={profile} pid={pid} elapsed_ms={elapsed_ms}"
          );
        } else {
          log::info!(
            "Browser stopped profile={profile} pid={pid} how={outcome} elapsed_ms={elapsed_ms}"
          );
        }
      }
    }

    Ok(())
  }

  /// Stop a browser the way its session files need: ask it to close over
  /// CDP so Chromium runs its own shutdown (that is what writes the session
  /// and commits the cookie jar), then terminate, then kill. Each step gets a
  /// bounded wait, so a wedged browser still ends within seconds.
  pub async fn stop_browser_process(&self, pid: u32, cdp_port: Option<u16>) -> StopOutcome {
    if !crate::proxy_storage::is_process_running(pid) {
      return StopOutcome::Closed;
    }
    if let Some(port) = cdp_port {
      match tokio::time::timeout(Duration::from_secs(3), self.browser_close(port)).await {
        Ok(Ok(())) => {}
        Ok(Err(e)) => log::debug!("Browser.close refused pid={pid} cdp_port={port} err=\"{e}\""),
        Err(_) => log::debug!("Browser.close timed out pid={pid} cdp_port={port}"),
      }
      if wait_for_exit(pid, Duration::from_secs(5)).await {
        return StopOutcome::Closed;
      }
    }
    terminate_process(pid);
    if wait_for_exit(pid, Duration::from_secs(5)).await {
      return StopOutcome::Terminated;
    }
    force_kill_process(pid);
    if wait_for_exit(pid, Duration::from_secs(2)).await {
      return StopOutcome::Killed;
    }
    StopOutcome::StillRunning
  }

  /// Send `Browser.close` on the browser endpoint. The browser answers with an
  /// empty result, or simply drops the socket on its way out; both mean it
  /// agreed, and the caller watches the process rather than the reply.
  async fn browser_close(&self, port: u16) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    let version: serde_json::Value = self
      .http_client
      .get(format!("http://127.0.0.1:{port}/json/version"))
      .send()
      .await?
      .json()
      .await?;
    let ws_url = version["webSocketDebuggerUrl"]
      .as_str()
      .ok_or("the browser reported no webSocketDebuggerUrl")?;
    match self
      .send_cdp_command(ws_url, "Browser.close", json!({}))
      .await
    {
      Ok(_) => Ok(()),
      Err(e) if e.to_string().contains("No response received") => Ok(()),
      Err(e) => Err(e),
    }
  }

  /// Opens a URL in a new tab of a running browser.
  pub async fn open_url_in_tab(
    &self,
    profile_path: &str,
    url: &str,
  ) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    let inner = self.inner.lock().await;
    let target_path = std::path::Path::new(profile_path)
      .canonicalize()
      .unwrap_or_else(|_| std::path::Path::new(profile_path).to_path_buf());

    let port = inner
      .instances
      .values()
      .find(|i| {
        i.profile_path
          .as_deref()
          .map(|p| {
            std::path::Path::new(p)
              .canonicalize()
              .unwrap_or_else(|_| std::path::Path::new(p).to_path_buf())
              == target_path
          })
          .unwrap_or(false)
      })
      .and_then(|i| i.cdp_port)
      .ok_or("No running browser (with a CDP port) for this profile")?;
    drop(inner);
    self.open_url_on_port(port, url).await
  }

  /// Open `url` in a new tab of the browser on `port`, through the CDP HTTP
  /// convenience endpoint, which needs no page target to exist yet.
  async fn open_url_on_port(
    &self,
    port: u16,
    url: &str,
  ) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    let new_tab_url = format!(
      "http://127.0.0.1:{port}/json/new?{}",
      urlencoding::encode(url)
    );
    let resp = self
      .http_client
      .put(&new_tab_url)
      .send()
      .await
      .map_err(|e| format!("Failed to open new tab: {e}"))?;
    if !resp.status().is_success() {
      return Err(format!("CDP /json/new returned HTTP {}", resp.status()).into());
    }

    log::debug!("Opened URL in new tab cdp_port={port}");
    Ok(())
  }

  /// The DevTools port of the browser running `profile`. An ephemeral or
  /// password-protected profile runs from its RAM directory, not from its
  /// path under the profiles dir, so the lookup goes by the path it ran with.
  pub async fn cdp_port_for_profile(&self, profile: &BrowserProfile) -> Option<u16> {
    let profiles_dir = crate::profile::ProfileManager::instance().get_profiles_dir();
    let path = crate::ephemeral_dirs::get_effective_profile_path(profile, &profiles_dir);
    self.get_cdp_port(&path.to_string_lossy()).await
  }

  pub async fn get_cdp_port(&self, profile_path: &str) -> Option<u16> {
    let inner = self.inner.lock().await;
    let target_path = std::path::Path::new(profile_path)
      .canonicalize()
      .unwrap_or_else(|_| std::path::Path::new(profile_path).to_path_buf());

    for instance in inner.instances.values() {
      if let Some(path) = &instance.profile_path {
        let instance_path = std::path::Path::new(path)
          .canonicalize()
          .unwrap_or_else(|_| std::path::Path::new(path).to_path_buf());
        if instance_path == target_path {
          return instance.cdp_port;
        }
      }
    }
    None
  }

  /// The in-memory instance registered for a profile path, if any.
  fn instance_for_path(
    inner: &RegistryInner,
    target_path: &std::path::Path,
  ) -> Option<BrowserLaunchResult> {
    inner.instances.iter().find_map(|(id, instance)| {
      let path = instance.profile_path.as_deref()?;
      let instance_path = std::path::Path::new(path)
        .canonicalize()
        .unwrap_or_else(|_| std::path::Path::new(path).to_path_buf());
      (instance_path == target_path).then(|| BrowserLaunchResult {
        id: id.clone(),
        processId: instance.process_id,
        profilePath: instance.profile_path.clone(),
        url: instance.url.clone(),
        cdp_port: instance.cdp_port,
      })
    })
  }

  /// The running browser of a profile. Process checks run without the
  /// `inner` lock, so launch, stop and CDP calls never wait on them.
  pub async fn find_by_profile(&self, profile_path: &str) -> Option<BrowserLaunchResult> {
    let target_path = std::path::Path::new(profile_path)
      .canonicalize()
      .unwrap_or_else(|_| std::path::Path::new(profile_path).to_path_buf());

    let known = {
      let inner = self.inner.lock().await;
      Self::instance_for_path(&inner, &target_path)
    };

    if let Some(found) = known {
      if let Some(pid) = found.processId {
        if crate::proxy_storage::is_process_running(pid) {
          return Some(found);
        }
        let mut inner = self.inner.lock().await;
        let same_process = inner
          .instances
          .get(&found.id)
          .is_some_and(|instance| instance.process_id == Some(pid));
        if same_process {
          log::info!(
            "Browser exited profile={} pid={pid}",
            profile_id_in_path(profile_path)
          );
          inner.instances.remove(&found.id);
        }
        return None;
      }
    }

    // If not found in in-memory instances, scan system processes.
    // The app was restarted while the browser kept running.
    let scan_path = target_path.clone();
    let scanned = tokio::task::spawn_blocking(move || Self::find_process_by_profile(&scan_path))
      .await
      .ok()
      .flatten();
    if let Some((pid, found_profile_path, cdp_port)) = scanned {
      // A browser seconds old is almost always one this app is still
      // launching: its instance is registered only once the launch finishes.
      let age_s = crate::proxy_storage::process_start_time(pid).map(|start| {
        std::time::SystemTime::now()
          .duration_since(std::time::UNIX_EPOCH)
          .map(|now| now.as_secs().saturating_sub(start))
          .unwrap_or_default()
      });

      let mut inner = self.inner.lock().await;
      // A launch may have registered its browser while the scan ran.
      if let Some(registered) = Self::instance_for_path(&inner, &target_path)
        .filter(|registered| registered.processId.is_some())
      {
        return Some(registered);
      }

      let level = if age_s.is_some_and(|age| age < 120) {
        log::Level::Debug
      } else {
        log::Level::Info
      };
      log::log!(
        level,
        "Browser adopted from a running process profile={} pid={pid} cdp_port={cdp_port:?} age_s={age_s:?}",
        profile_id_in_path(&found_profile_path)
      );

      let instance_id = format!("recovered_{}", pid);
      inner.instances.insert(
        instance_id.clone(),
        BrowserInstance {
          process_id: Some(pid),
          profile_path: Some(found_profile_path.clone()),
          url: None,
          cdp_port,
        },
      );

      return Some(BrowserLaunchResult {
        id: instance_id,
        processId: Some(pid),
        profilePath: Some(found_profile_path),
        url: None,
        cdp_port,
      });
    }

    None
  }

  /// Scan system processes for the browser using a profile path.
  fn find_process_by_profile(target_path: &std::path::Path) -> Option<(u32, String, Option<u16>)> {
    use sysinfo::{ProcessRefreshKind, RefreshKind, UpdateKind};

    let system = crate::proxy_storage::process_table(
      RefreshKind::nothing().with_processes(
        ProcessRefreshKind::nothing()
          .with_cmd(UpdateKind::OnlyIfNotSet)
          .without_tasks(),
      ),
    );

    let target_path_str = target_path.to_string_lossy();

    for (pid, process) in system.processes() {
      let cmd = process.cmd();
      if cmd.is_empty() {
        continue;
      }

      let exe_name = process.name().to_string_lossy().to_lowercase();
      let is_chromium_like =
        exe_name.contains("fury") || exe_name.contains("chromium") || exe_name.contains("chrome");

      if !is_chromium_like {
        continue;
      }

      // Skip child processes: only the main browser process has no --type=.
      let is_child = cmd
        .iter()
        .any(|a| a.to_str().is_some_and(|s| s.starts_with("--type=")));
      if is_child {
        continue;
      }

      let mut matched = false;
      let mut cdp_port: Option<u16> = None;

      for arg in cmd.iter() {
        if let Some(arg_str) = arg.to_str() {
          if let Some(dir_val) = arg_str.strip_prefix("--user-data-dir=") {
            let cmd_path = std::path::Path::new(dir_val)
              .canonicalize()
              .unwrap_or_else(|_| std::path::Path::new(dir_val).to_path_buf());
            if cmd_path == target_path {
              matched = true;
            }
          }

          if let Some(port_val) = arg_str.strip_prefix("--remote-debugging-port=") {
            cdp_port = port_val.parse().ok();
          }
        }
      }

      if matched {
        return Some((pid.as_u32(), target_path_str.to_string(), cdp_port));
      }
    }

    None
  }

  #[allow(dead_code)]
  pub async fn cleanup_dead_instances(&self) {
    let known: Vec<(String, u32)> = {
      let inner = self.inner.lock().await;
      inner
        .instances
        .iter()
        .filter_map(|(id, instance)| instance.process_id.map(|pid| (id.clone(), pid)))
        .collect()
    };
    let dead: Vec<(String, u32)> = known
      .into_iter()
      .filter(|(_, pid)| !crate::proxy_storage::is_process_running(*pid))
      .collect();
    if dead.is_empty() {
      return;
    }

    let mut inner = self.inner.lock().await;
    for (id, pid) in dead {
      if inner
        .instances
        .get(&id)
        .is_some_and(|instance| instance.process_id == Some(pid))
      {
        log::debug!("Removed dead browser instance id={id}");
        inner.instances.remove(&id);
      }
    }
  }
}

fn profile_id_in_path(path: &str) -> String {
  Path::new(path)
    .components()
    .rev()
    .filter_map(|component| component.as_os_str().to_str())
    .find(|component| uuid::Uuid::parse_str(component).is_ok())
    .unwrap_or("unknown")
    .to_string()
}

static REGISTRY: std::sync::LazyLock<BrowserRegistry> =
  std::sync::LazyLock::new(BrowserRegistry::new);

/// Deterministically derive a pleasant, distinct window frame color from a
/// profile id so concurrent profile windows are visually distinguishable even
/// when the user has not picked a custom color. Stable per profile (same id
/// always yields the same color). Returns "#RRGGBB".
pub fn derive_profile_color(id: &uuid::Uuid) -> String {
  // FNV-1a over the 16 id bytes -> hue in [0,360). The hue varies per profile
  // while saturation/lightness are fixed to a pastel band (see below).
  let mut h: u32 = 2166136261;
  for &b in id.as_bytes() {
    h = (h ^ u32::from(b)).wrapping_mul(16777619);
  }
  let hue = f64::from(h % 360);
  // Pastel: high lightness + soft saturation so windows stay easy to tell apart
  // without a garish frame.
  let (r, g, b) = hsl_to_rgb(hue, 0.6, 0.8);
  format!("#{r:02x}{g:02x}{b:02x}")
}

/// Convert HSL (h in [0,360), s/l in [0,1]) to 8-bit RGB.
fn hsl_to_rgb(h: f64, s: f64, l: f64) -> (u8, u8, u8) {
  let c = (1.0 - (2.0 * l - 1.0).abs()) * s;
  let hp = h / 60.0;
  let x = c * (1.0 - (hp % 2.0 - 1.0).abs());
  let (r1, g1, b1) = match hp as i32 {
    0 => (c, x, 0.0),
    1 => (x, c, 0.0),
    2 => (0.0, c, x),
    3 => (0.0, x, c),
    4 => (x, 0.0, c),
    _ => (c, 0.0, x),
  };
  let m = l - c / 2.0;
  let to_u8 = |v: f64| ((v + m) * 255.0).round().clamp(0.0, 255.0) as u8;
  (to_u8(r1), to_u8(g1), to_u8(b1))
}

#[cfg(test)]
mod tests {
  use super::*;
  use std::process::Stdio;
  use tokio::process::Command as TokioCommand;

  fn code_of(coded: &str) -> String {
    serde_json::from_str::<serde_json::Value>(coded).unwrap()["code"]
      .as_str()
      .unwrap()
      .to_string()
  }

  fn cdp_test_process() -> tokio::process::Child {
    #[cfg(unix)]
    let mut command = {
      let mut command = TokioCommand::new("sleep");
      command.arg("60");
      command
    };
    #[cfg(windows)]
    let mut command = {
      let mut command = TokioCommand::new("ping");
      command.args(["-n", "60", "127.0.0.1"]);
      command
    };
    command
      .kill_on_drop(true)
      .stdin(Stdio::null())
      .stdout(Stdio::null())
      .stderr(Stdio::null())
      .spawn()
      .unwrap()
  }

  async fn cdp_startup_server(
    replies: Vec<(axum::http::StatusCode, serde_json::Value)>,
  ) -> (
    u16,
    Arc<std::sync::atomic::AtomicUsize>,
    tokio::task::JoinHandle<()>,
  ) {
    use std::sync::atomic::{AtomicUsize, Ordering};

    let requests = Arc::new(AtomicUsize::new(0));
    let seen = requests.clone();
    let app = axum::Router::new()
      .route("/json/version", axum::routing::get(|| async { "{}" }))
      .route(
        "/json",
        axum::routing::get(move || {
          let attempt = seen.fetch_add(1, Ordering::SeqCst);
          let (status, body) = replies[attempt.min(replies.len() - 1)].clone();
          async move { (status, axum::Json(body)) }
        }),
      );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let server = tokio::spawn(async move {
      axum::serve(listener, app).await.unwrap();
    });
    (port, requests, server)
  }

  #[tokio::test]
  async fn cdp_readiness_waits_for_a_page_socket_after_the_port_opens() {
    use axum::http::StatusCode;
    use std::sync::atomic::Ordering;

    let ready = json!([
      { "type": "page" },
      { "type": "page", "webSocketDebuggerUrl": "" },
      { "type": "service_worker", "webSocketDebuggerUrl": "ws://worker" },
      { "type": "page", "webSocketDebuggerUrl": "ws://ready-page" }
    ]);
    let (port, requests, server) = cdp_startup_server(vec![
      (StatusCode::OK, json!([])),
      (StatusCode::SERVICE_UNAVAILABLE, ready.clone()),
      (StatusCode::OK, json!([{ "type": "page" }])),
      (StatusCode::OK, ready),
    ])
    .await;
    let mut child = cdp_test_process();
    let targets = tokio::time::timeout(
      Duration::from_secs(5),
      BrowserRegistry::new().wait_for_cdp_ready_while_running(port, &mut child, &uuid::Uuid::nil()),
    )
    .await
    .unwrap()
    .unwrap();
    assert_eq!(requests.load(Ordering::SeqCst), 4);
    assert_eq!(targets.len(), 1);
    assert_eq!(
      targets[0].websocket_debugger_url.as_deref(),
      Some("ws://ready-page")
    );
    child.kill().await.unwrap();
    server.abort();
  }

  #[tokio::test]
  async fn a_browser_that_never_opens_cdp_is_reported_in_time() {
    let closed = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = closed.local_addr().unwrap().port();
    drop(closed);
    let mut child = cdp_test_process();
    let pid = child.id().unwrap();
    let error = tokio::time::timeout(
      Duration::from_secs(10),
      BrowserRegistry::new().wait_for_cdp_ready_within(
        port,
        &mut child,
        &uuid::Uuid::nil(),
        Duration::from_secs(1),
      ),
    )
    .await
    .expect("the wait ends at its limit")
    .unwrap_err();
    assert_eq!(code_of(&error.to_string()), "WAYFERN_NOT_RESPONDING");
    force_kill_process(pid);
  }

  #[tokio::test]
  async fn cdp_page_wait_stops_when_the_browser_exits() {
    use std::sync::atomic::Ordering;

    let (port, requests, server) =
      cdp_startup_server(vec![(axum::http::StatusCode::OK, json!([]))]).await;
    let mut child = cdp_test_process();
    let pid = child.id().unwrap();
    let stop = tokio::spawn(async move {
      while requests.load(Ordering::SeqCst) == 0 {
        tokio::time::sleep(Duration::from_millis(10)).await;
      }
      force_kill_process(pid);
    });
    let profile_id = uuid::Uuid::new_v4();
    let error = tokio::time::timeout(
      Duration::from_secs(5),
      BrowserRegistry::new().wait_for_cdp_ready_while_running(port, &mut child, &profile_id),
    )
    .await
    .unwrap()
    .unwrap_err();
    assert_eq!(code_of(&error.to_string()), "WAYFERN_BROWSER_EXITED");
    stop.await.unwrap();
    server.abort();
  }
}
