//! The parts of a Chromium launch that do not depend on which Chromium build
//! runs: the launch-argument whitelist, launch kinds, debug ports and process
//! stops. Wayfern uses them today; Fury will use them too.

use std::time::Duration;

/// Launch arguments in their stored form. Any argument needs a plan with
/// browser automation; clearing them never does.
pub async fn checked_launch_args(args: &[String]) -> Result<Vec<String>, String> {
  let has_args = args.iter().any(|arg| !arg.trim().is_empty());
  let allowed = !has_args
    || crate::cloud_auth::CLOUD_AUTH
      .can_use_browser_automation()
      .await;
  validate_launch_args(args, allowed)
}

/// For imports: only the arguments this account may store, or none.
pub async fn sanitized_launch_args(args: &[String]) -> Vec<String> {
  checked_launch_args(args).await.unwrap_or_else(|error| {
    log::warn!("Imported launch arguments dropped err=\"{error}\"");
    Vec::new()
  })
}

pub const MAX_LAUNCH_ARGS: usize = 64;
pub const MAX_LAUNCH_ARG_CHARS: usize = 1024;

#[derive(Clone, Copy)]
enum SwitchValue {
  Flag,
  OneOf(&'static [&'static str]),
  Count(u32, u32),
  Features,
}

// The switches a user may add, with the value each takes. Arguments come from
// team members, sync and archives, so only switches that cannot run programs,
// weaken the sandbox or change what Donut controls are allowed.
const ALLOWED_LAUNCH_SWITCHES: &[(&str, SwitchValue)] = &[
  (
    "--autoplay-policy",
    SwitchValue::OneOf(&[
      "no-user-gesture-required",
      "user-gesture-required",
      "document-user-activation-required",
    ]),
  ),
  ("--disable-background-networking", SwitchValue::Flag),
  (
    "--disable-backgrounding-occluded-windows",
    SwitchValue::Flag,
  ),
  ("--disable-default-apps", SwitchValue::Flag),
  ("--disable-features", SwitchValue::Features),
  ("--disable-gpu", SwitchValue::Flag),
  ("--disable-gpu-compositing", SwitchValue::Flag),
  ("--disable-hang-monitor", SwitchValue::Flag),
  ("--disable-ipc-flooding-protection", SwitchValue::Flag),
  ("--disable-notifications", SwitchValue::Flag),
  ("--disable-pinch", SwitchValue::Flag),
  ("--disable-popup-blocking", SwitchValue::Flag),
  ("--disable-print-preview", SwitchValue::Flag),
  ("--disable-renderer-backgrounding", SwitchValue::Flag),
  ("--disable-session-crashed-bubble", SwitchValue::Flag),
  ("--disable-smooth-scrolling", SwitchValue::Flag),
  ("--disable-software-rasterizer", SwitchValue::Flag),
  ("--enable-features", SwitchValue::Features),
  ("--enable-gpu-rasterization", SwitchValue::Flag),
  ("--enable-smooth-scrolling", SwitchValue::Flag),
  ("--enable-zero-copy", SwitchValue::Flag),
  ("--force-dark-mode", SwitchValue::Flag),
  ("--hide-scrollbars", SwitchValue::Flag),
  ("--ignore-gpu-blocklist", SwitchValue::Flag),
  ("--mute-audio", SwitchValue::Flag),
  ("--num-raster-threads", SwitchValue::Count(1, 16)),
  ("--process-per-site", SwitchValue::Flag),
  ("--renderer-process-limit", SwitchValue::Count(1, 64)),
];

// Switches Donut sets itself. The refusal names them.
const DONUT_MANAGED_SWITCHES: &[&str] = &[
  "--accept-lang",
  "--crash-server-url",
  "--disable-extensions-except",
  "--disk-cache-dir",
  "--disk-cache-size",
  "--headless",
  "--host-resolver-rules",
  "--host-rules",
  "--kiosk",
  "--lang",
  "--load-extension",
  "--log-file",
  "--no-proxy-server",
  "--no-sandbox",
  "--password-store",
  "--profile-directory",
  "--restore-last-session",
  "--start-fullscreen",
  "--start-maximized",
  "--type",
  "--use-mock-keychain",
  "--user-agent",
  "--user-data-dir",
  "--window-position",
  "--window-size",
];

// A feature name that contains one of these lowercase fragments is refused.
const BLOCKED_FEATURE_FRAGMENTS: &[&str] = &[
  "automation",
  "bluetooth",
  "certificate",
  "cookie",
  "devtools",
  "dns",
  "extension",
  "headless",
  "hid",
  "incognito",
  "insecure",
  "isolation",
  "partition",
  "prefetch",
  "privacy",
  "privatenetwork",
  "proxy",
  "remote",
  "sandbox",
  "serial",
  "storage",
  "sync",
  "thirdparty",
  "tracking",
  "unsafe",
  "update",
  "usb",
];

fn feature_list_allowed(value: &str) -> bool {
  !value.is_empty()
    && value.split(',').all(|feature| {
      let lower = feature.to_ascii_lowercase();
      feature.starts_with(|c: char| c.is_ascii_alphabetic())
        && feature.chars().all(|c| c.is_ascii_alphanumeric())
        && !BLOCKED_FEATURE_FRAGMENTS
          .iter()
          .any(|fragment| lower.contains(fragment))
    })
}

fn launch_arg_error(code: &str, name: &str) -> String {
  serde_json::json!({ "code": code, "params": { "argument": name } }).to_string()
}

pub(crate) fn validate_launch_args(args: &[String], allowed: bool) -> Result<Vec<String>, String> {
  let args: Vec<&str> = args
    .iter()
    .map(|arg| arg.trim())
    .filter(|arg| !arg.is_empty())
    .collect();
  if args.is_empty() {
    return Ok(Vec::new());
  }
  if !allowed {
    return Err(crate::backend_error("LAUNCH_ARGS_REQUIRES_PRO"));
  }
  if args.len() > MAX_LAUNCH_ARGS
    || args
      .iter()
      .any(|arg| arg.chars().count() > MAX_LAUNCH_ARG_CHARS)
  {
    return Err(
      serde_json::json!({
        "code": "LAUNCH_ARGS_LIMIT",
        "params": {
          "count": MAX_LAUNCH_ARGS.to_string(),
          "length": MAX_LAUNCH_ARG_CHARS.to_string(),
        }
      })
      .to_string(),
    );
  }
  let mut result = Vec::new();
  for arg in args {
    let (name, value) = match arg.split_once('=') {
      Some((name, value)) => (name, Some(value)),
      None => (arg, None),
    };
    let valid_name = name.strip_prefix("--").is_some_and(|name| {
      name.starts_with(|c: char| c.is_ascii_lowercase() || c.is_ascii_digit())
        && name
          .chars()
          .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
    });
    if !valid_name || arg.chars().any(char::is_control) {
      return Err(crate::backend_error("LAUNCH_ARG_INVALID"));
    }
    let Some((_, kind)) = ALLOWED_LAUNCH_SWITCHES
      .iter()
      .find(|(allowed, _)| *allowed == name)
    else {
      let managed = DONUT_MANAGED_SWITCHES.contains(&name)
        || name.starts_with("--remote-debugging-")
        || name.starts_with("--proxy-")
        || name.starts_with("--wayfern-");
      return Err(launch_arg_error(
        if managed {
          "LAUNCH_ARG_RESERVED"
        } else {
          "LAUNCH_ARG_NOT_ALLOWED"
        },
        name,
      ));
    };
    let value_ok = match (kind, value) {
      (SwitchValue::Flag, None) => true,
      (SwitchValue::OneOf(choices), Some(value)) => choices.contains(&value),
      (SwitchValue::Count(min, max), Some(value)) => value
        .parse::<u32>()
        .is_ok_and(|count| (*min..=*max).contains(&count)),
      (SwitchValue::Features, Some(value)) => feature_list_allowed(value),
      _ => false,
    };
    if !value_ok {
      return Err(launch_arg_error("LAUNCH_ARG_VALUE_INVALID", name));
    }
    result.push(arg.to_string());
  }
  Ok(result)
}

pub(crate) fn apply_launch_args(args: &mut Vec<String>, custom: &[String]) {
  for arg in custom {
    let name = arg.split('=').next().unwrap_or_default();
    if name == "--disable-features" || name == "--enable-features" {
      let mut features = Vec::new();
      for value in args.iter().chain(std::iter::once(arg)) {
        if let Some((key, value)) = value.split_once('=') {
          if key == name {
            for feature in value.split(',').filter(|feature| !feature.is_empty()) {
              if !features.contains(&feature) {
                features.push(feature);
              }
            }
          }
        }
      }
      let merged = format!("{name}={}", features.join(","));
      args.retain(|existing| existing.split('=').next() != Some(name));
      args.push(merged);
    } else {
      args.retain(|existing| existing.split('=').next() != Some(name));
      args.push(arg.clone());
    }
  }
}

/// What kind of launch this is, from the browser's point of view.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LaunchKind {
  /// A person opened the profile from the app: the window is theirs, and the
  /// session they left is the one they expect to find again.
  Interactive,
  /// REST, MCP or a batch run drives the browser: it starts clean on the URL
  /// the caller named and never reopens what a person left behind.
  Automation,
}

/// What a launch opens: the URL it was given, or else, for a person's own
/// launch, the profile's start pages. An automation run without a URL starts
/// on a blank tab, as its caller expects.
pub fn launch_pages<'a>(
  url: Option<&'a str>,
  start_urls: &'a [String],
  kind: LaunchKind,
) -> Vec<&'a str> {
  match (url, kind) {
    (Some(url), _) => vec![url],
    (None, LaunchKind::Interactive) => start_urls.iter().map(String::as_str).collect(),
    (None, LaunchKind::Automation) => Vec::new(),
  }
}

/// How a browser process ended up stopping.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StopOutcome {
  /// It shut itself down after `Browser.close`, so its session files are
  /// complete and the next launch can restore them.
  Closed,
  /// It exited on a termination request.
  Terminated,
  /// It had to be killed outright.
  Killed,
  /// Nothing this function did stopped it.
  StillRunning,
}

impl std::fmt::Display for StopOutcome {
  fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
    f.write_str(match self {
      Self::Closed => "closed",
      Self::Terminated => "terminated",
      Self::Killed => "killed",
      Self::StillRunning => "still_running",
    })
  }
}

/// Ask a process to exit: SIGTERM, which Chromium handles as a normal
/// shutdown, or `taskkill` without `/F`, which only reaches a process with a
/// window. The caller escalates when this is not enough.
pub(crate) fn terminate_process(pid: u32) {
  #[cfg(unix)]
  {
    use nix::sys::signal::{kill, Signal};
    use nix::unistd::Pid;
    let _ = kill(Pid::from_raw(pid as i32), Signal::SIGTERM);
  }
  #[cfg(windows)]
  {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x08000000;
    let _ = std::process::Command::new("taskkill")
      .args(["/PID", &pid.to_string()])
      .creation_flags(CREATE_NO_WINDOW)
      .output();
  }
}

/// End a process without asking.
pub(crate) fn force_kill_process(pid: u32) {
  #[cfg(unix)]
  {
    use nix::sys::signal::{kill, Signal};
    use nix::unistd::Pid;
    let _ = kill(Pid::from_raw(pid as i32), Signal::SIGKILL);
  }
  #[cfg(windows)]
  {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x08000000;
    let _ = std::process::Command::new("taskkill")
      .args(["/PID", &pid.to_string(), "/F"])
      .creation_flags(CREATE_NO_WINDOW)
      .output();
  }
}

/// Wait up to `limit` for `pid` to leave the process table.
pub(crate) async fn wait_for_exit(pid: u32, limit: Duration) -> bool {
  let started = std::time::Instant::now();
  loop {
    if !crate::proxy_storage::is_process_running(pid) {
      return true;
    }
    if started.elapsed() >= limit {
      return false;
    }
    tokio::time::sleep(Duration::from_millis(100)).await;
  }
}

/// A free local TCP port for `--remote-debugging-port`.
pub(crate) async fn find_free_port() -> Result<u16, Box<dyn std::error::Error + Send + Sync>> {
  let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
  let port = listener.local_addr()?.port();
  drop(listener);
  Ok(port)
}

#[cfg(test)]
mod tests {
  use super::*;

  fn code_and_argument(error: &str) -> (String, String) {
    let value: serde_json::Value = serde_json::from_str(error).unwrap();
    (
      value["code"].as_str().unwrap_or_default().to_string(),
      value["params"]["argument"]
        .as_str()
        .unwrap_or_default()
        .to_string(),
    )
  }

  #[test]
  fn launch_args_accept_supported_switches_as_single_arguments() {
    let args = vec![
      "  --disable-gpu  ".to_string(),
      "".to_string(),
      "--autoplay-policy=no-user-gesture-required".to_string(),
      "--renderer-process-limit=8".to_string(),
      "--disable-features=OverlayScrollbar,TranslateUI".to_string(),
    ];
    assert_eq!(
      validate_launch_args(&args, true).unwrap(),
      vec![
        "--disable-gpu",
        "--autoplay-policy=no-user-gesture-required",
        "--renderer-process-limit=8",
        "--disable-features=OverlayScrollbar,TranslateUI",
      ]
    );
  }

  #[test]
  fn launch_args_need_automation_but_clearing_them_does_not() {
    assert!(validate_launch_args(&[], false).unwrap().is_empty());
    assert!(validate_launch_args(&["  ".to_string()], false)
      .unwrap()
      .is_empty());
    let error = validate_launch_args(&["--disable-gpu".to_string()], false).unwrap_err();
    assert_eq!(code_and_argument(&error).0, "LAUNCH_ARGS_REQUIRES_PRO");
  }

  #[test]
  fn launch_args_refuse_switches_that_run_programs_or_weaken_the_browser() {
    for arg in [
      "--renderer-cmd-prefix=/tmp/x",
      "--gpu-launcher=/tmp/x",
      "--utility-cmd-prefix=/tmp/x",
      "--browser-subprocess-path=/tmp/x",
      "--zygote-cmd-prefix=/tmp/x",
      "--disable-web-security",
      "--ignore-certificate-errors",
      "--allow-file-access-from-files",
      "--remote-allow-origins=*",
      "--custom-devtools-frontend=http://x",
      "--js-flags=--expose-gc",
      "--single-process",
      "--log-net-log=/tmp/net.json",
      "--force-webrtc-ip-handling-policy=default",
      "--disable-blink-features=AutomationControlled",
      "--enable-automation",
      "--enable-logging=stderr",
      "--log-level=3",
    ] {
      let error = validate_launch_args(&[arg.to_string()], true).unwrap_err();
      let (code, argument) = code_and_argument(&error);
      assert_eq!(code, "LAUNCH_ARG_NOT_ALLOWED", "{arg}");
      assert_eq!(argument, arg.split('=').next().unwrap());
    }
  }

  #[test]
  fn launch_args_name_the_switches_donut_controls() {
    for arg in [
      "--user-data-dir=/tmp/other",
      "--profile-directory=Other",
      "--remote-debugging-port=9222",
      "--remote-debugging-pipe",
      "--proxy-server=http://other:8080",
      "--no-proxy-server",
      "--host-resolver-rules=MAP * other",
      "--host-rules=MAP * other",
      "--headless=new",
      "--wayfern-identity-file=/tmp/other",
      "--window-size=800,600",
      "--load-extension=/tmp/ext",
      "--password-store=gnome",
      "--no-sandbox",
      "--user-agent=Other",
      "--lang=de",
      "--disk-cache-dir=/tmp/cache",
    ] {
      let error = validate_launch_args(&[arg.to_string()], true).unwrap_err();
      let (code, argument) = code_and_argument(&error);
      assert_eq!(code, "LAUNCH_ARG_RESERVED", "{arg}");
      assert_eq!(argument, arg.split('=').next().unwrap());
    }
  }

  #[test]
  fn launch_args_reject_malformed_input_and_bad_values() {
    for arg in [
      "--",
      "https://example.com",
      "--window-size 800,600",
      "--USER-DATA-DIR=/tmp/other",
      "-disable-gpu",
      "/disable-gpu",
      "--disable\u{200b}-gpu",
      "--value=one\ntwo",
      "--value=one\0two",
    ] {
      let error = validate_launch_args(&[arg.to_string()], true).unwrap_err();
      assert!(error.contains("LAUNCH_ARG_INVALID"), "{arg:?}");
    }
    for arg in [
      "--disable-gpu=1",
      "--autoplay-policy=always",
      "--renderer-process-limit=0",
      "--renderer-process-limit=1000",
      "--num-raster-threads=two",
      "--disable-features=",
      "--enable-features=BluetoothScanning",
      "--enable-features=Good,AsyncDns",
      "--enable-features=Name<Trial",
      "--enable-features=Name:param/value",
    ] {
      let error = validate_launch_args(&[arg.to_string()], true).unwrap_err();
      assert_eq!(
        code_and_argument(&error).0,
        "LAUNCH_ARG_VALUE_INVALID",
        "{arg}"
      );
    }
  }

  #[test]
  fn launch_args_are_limited_in_count_and_length() {
    let many = vec!["--disable-gpu".to_string(); MAX_LAUNCH_ARGS + 1];
    let error = validate_launch_args(&many, true).unwrap_err();
    assert_eq!(code_and_argument(&error).0, "LAUNCH_ARGS_LIMIT");
    let long = format!("--disable-features={}", "A".repeat(MAX_LAUNCH_ARG_CHARS));
    let error = validate_launch_args(&[long], true).unwrap_err();
    assert_eq!(code_and_argument(&error).0, "LAUNCH_ARGS_LIMIT");
    assert!(validate_launch_args(&vec!["--mute-audio".to_string(); MAX_LAUNCH_ARGS], true).is_ok());
  }

  #[test]
  fn launch_args_merge_repeated_feature_lists() {
    let mut args = vec!["--user-data-dir=/tmp/profile".to_string()];
    let custom = validate_launch_args(
      &[
        "--disable-features=OverlayScrollbar,CustomFeature".to_string(),
        "--disable-features=AnotherFeature".to_string(),
        "--enable-features=EnabledFeature".to_string(),
        "--enable-features=OtherEnabledFeature".to_string(),
        "--disable-gpu".to_string(),
      ],
      true,
    )
    .unwrap();
    apply_launch_args(&mut args, &custom);
    assert_eq!(
      args,
      vec![
        "--user-data-dir=/tmp/profile",
        "--disable-features=OverlayScrollbar,CustomFeature,AnotherFeature",
        "--enable-features=EnabledFeature,OtherEnabledFeature",
        "--disable-gpu",
      ]
    );
  }

  #[cfg(unix)]
  #[tokio::test]
  async fn a_termination_request_ends_a_process_and_the_wait_notices() {
    let mut child = std::process::Command::new("sleep")
      .arg("30")
      .spawn()
      .expect("sleep spawns");
    let pid = child.id();
    assert!(!wait_for_exit(pid, Duration::from_millis(200)).await);
    terminate_process(pid);
    let _ = child.wait();
    assert!(wait_for_exit(pid, Duration::from_secs(5)).await);
  }
}
