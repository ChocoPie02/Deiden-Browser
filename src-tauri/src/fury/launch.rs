//! Turning a profile into a running Fury core.
//!
//! Ported from Fury's own launcher (`agent/src/launcher.rs` and the launch path
//! in `agent/src/ipc.rs`, AGPL, pinned in Cargo.toml): the same switches and
//! the same core config, so a profile behaves the same whether Fury or Deiden
//! starts it. What Deiden does differently is only where the pieces come from:
//! the proxy is Deiden's own local worker, and the exit facts come from
//! `fingerprint_consistency`.

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use fury_platform::Carrier;
use fury_shared::persona::{Persona, ProfileContext};
use serde_json::Value;

use super::persona::FuryConfig;
use super::release::FURY_CHROMIUM_VERSION;

/// What the profile's exit told us. Every field may be missing: a proxy that
/// does not answer the probe still launches, with the fallbacks Fury uses.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ExitFacts {
  pub ip: Option<String>,
  /// ISO 3166-1 alpha-2.
  pub country_code: Option<String>,
  /// IANA zone.
  pub timezone: Option<String>,
  pub location: Option<(f64, f64)>,
}

fn chrome_major() -> u32 {
  FURY_CHROMIUM_VERSION
    .split('.')
    .next()
    .and_then(|m| m.parse().ok())
    .expect("FURY_CHROMIUM_VERSION starts with the major")
}

/// The context the persona is derived against: timezone, languages and
/// position from the exit, falling back to UTC and en-US exactly as Fury does
/// when the exit did not answer.
pub fn profile_context(exit: &ExitFacts) -> ProfileContext {
  let locale = exit
    .country_code
    .as_deref()
    .and_then(fury_shared::locale::for_country)
    .unwrap_or(fury_shared::locale::FALLBACK);
  ProfileContext {
    timezone: exit.timezone.clone().unwrap_or_else(|| "UTC".to_string()),
    languages: locale.languages.iter().map(|s| (*s).to_string()).collect(),
    ui_locale: locale.ui.to_string(),
    geolocation: exit.location,
    chrome_major: chrome_major(),
    chrome_full_version: FURY_CHROMIUM_VERSION.to_string(),
  }
}

fn error(code: &str, problems: &[String]) -> String {
  serde_json::json!({
    "code": code,
    "params": { "problems": problems.join(", ") }
  })
  .to_string()
}

/// The config the core reads at startup, or `FURY_PERSONA_INVALID` /
/// `FURY_CORE_CONFIG_INVALID`. Fails closed: a core started without a config
/// it understands reports the real machine.
pub fn core_config(
  config: &FuryConfig,
  ctx: &ProfileContext,
  exit_ip: Option<&str>,
  persona_screen: bool,
) -> Result<Value, String> {
  let problems = super::persona::validate(&config.persona);
  if !problems.is_empty() {
    return Err(error("FURY_PERSONA_INVALID", &problems));
  }
  let persona: Persona = serde_json::to_value(&config.persona)
    .and_then(serde_json::from_value)
    .map_err(|e| error("FURY_PERSONA_INVALID", &[e.to_string()]))?;
  persona.validate().map_err(|errs| {
    let problems: Vec<String> = errs.iter().map(|e| e.to_string()).collect();
    error("FURY_PERSONA_INVALID", &problems)
  })?;
  let mut core = persona.derive_core_config(config.seed.max(1), ctx);
  machine_overrides(&persona, persona_screen).apply_config(&mut core);
  add_webrtc_exit(&mut core, exit_ip);
  fury_shared::fingerprint::check_core_config(&core)
    .map_err(|problems| error("FURY_CORE_CONFIG_INVALID", &problems))?;
  Ok(core)
}

/// Fury's pins for this launch. With no screen pinned a desktop profile
/// reports the monitor it runs on (Fury's default: fingerprint checks flag a
/// screen that is not the real one); `persona_screen` pins the persona's.
fn machine_overrides(
  persona: &Persona,
  persona_screen: bool,
) -> fury_shared::overrides::MachineOverrides {
  let screen = persona_screen.then_some(fury_shared::overrides::ScreenOverride {
    width: persona.screen.width,
    height: persona.screen.height,
    device_pixel_ratio: persona.screen.device_pixel_ratio,
  });
  fury_shared::overrides::MachineOverrides {
    screen,
    ..Default::default()
  }
}

/// Patch 0071: the exit address a page's srflx candidate carries, and a fresh
/// mDNS host name per launch. IPv4 only, as in Fury.
fn add_webrtc_exit(config: &mut Value, exit_ip: Option<&str>) {
  let Some(ip) = exit_ip.filter(|ip| ip.parse::<std::net::Ipv4Addr>().is_ok()) else {
    return;
  };
  let Some(webrtc) = config.get_mut("webrtc").and_then(|v| v.as_object_mut()) else {
    return;
  };
  webrtc.insert("publicIp".into(), serde_json::json!(ip));
  webrtc.insert(
    "hostName".into(),
    serde_json::json!(format!("{}.local", uuid::Uuid::new_v4())),
  );
}

/// The profile's own launch switches, on top of the core's command line.
/// Session restore is on unless the profile turned it off.
pub fn apply_launch_options(args: &mut Vec<String>, options: &crate::profile::LaunchOptions) {
  if options.restore_session == Some(false) {
    args.retain(|arg| arg != "--restore-last-session");
  }
  if options.block_images == Some(true) {
    args.push("--blink-settings=imagesEnabled=false".to_string());
  }
  if options.block_webgl == Some(true) {
    args.push("--disable-webgl".to_string());
  }
}

/// The config a launch presents: the stored one, or the same persona with a
/// seed of this launch only when the profile randomizes its fingerprint.
pub fn launch_config(config: &FuryConfig, options: &crate::profile::LaunchOptions) -> FuryConfig {
  if options.randomize_fingerprint_on_launch == Some(true) {
    FuryConfig::new(config.persona.clone())
  } else {
    config.clone()
  }
}

/// Everything about one launch except the config itself.
#[derive(Debug, Clone)]
pub struct LaunchSpec {
  pub user_data_dir: PathBuf,
  /// The local deiden-proxy worker, as a proxy URL (`socks5://127.0.0.1:N`).
  /// `None` only when no worker runs, and the browser then goes out directly.
  pub proxy: Option<String>,
  pub ui_locale: String,
  pub extensions: Vec<PathBuf>,
  pub headless: bool,
  pub debug_port: Option<u16>,
  pub start_urls: Vec<String>,
  /// This machine's monitor, for a headless start: the config leaves the
  /// screen to the monitor, which a window reads for itself.
  pub monitor: Option<fury_platform::display::Monitor>,
}

/// Chromium keeps only the last `--disable-features`, so every feature Fury
/// turns off goes in this one list.
#[cfg(target_os = "macos")]
const DISABLED_FEATURES: &[&str] = &[
  "DeviceBoundSessions",
  "KeychainKeyProviderUserDataDirProtection",
];
#[cfg(not(target_os = "macos"))]
const DISABLED_FEATURES: &[&str] = &["DeviceBoundSessions"];

/// The core's command line, minus the config switch (that comes from the
/// carrier at spawn). Fury explains each switch in `agent/src/launcher.rs`.
pub fn build_args(spec: &LaunchSpec, config: &Value) -> Vec<String> {
  let mut args = vec![format!("--user-data-dir={}", spec.user_data_dir.display())];
  if let Some(proxy) = &spec.proxy {
    args.push(format!("--proxy-server={proxy}"));
    args.push("--proxy-bypass-list=<-loopback>".to_string());
  }
  args.extend(
    [
      "--no-default-browser-check",
      "--no-first-run",
      "--restore-last-session",
      "--disable-background-networking",
      "--disable-domain-reliability",
      "--disable-breakpad",
      "--safebrowsing-disable-auto-update",
      "--disable-quic",
      "--disable-field-trial-config",
    ]
    .map(String::from),
  );
  args.push(format!("--lang={}", spec.ui_locale));
  #[cfg(windows)]
  args.push("--do-not-de-elevate".to_string());

  if !spec.extensions.is_empty() {
    let list = spec
      .extensions
      .iter()
      .map(|p| p.display().to_string())
      .collect::<Vec<_>>()
      .join(",");
    args.push(format!("--disable-extensions-except={list}"));
    args.push(format!("--load-extension={list}"));
  }

  if spec.headless {
    args.push("--headless=new".to_string());
    if let Some(info) = headless_screen_info(config, spec.monitor) {
      args.push(format!("--screen-info={info}"));
    }
  }

  args.push("--enable-features=BoundSessionCredentialsKillSwitch".to_string());
  args.push(format!(
    "--disable-features={}",
    DISABLED_FEATURES.join(",")
  ));

  if let Some(port) = spec.debug_port {
    args.push(format!("--remote-debugging-port={port}"));
    args.push("--remote-allow-origins=*".to_string());
  }

  args.extend(spec.start_urls.iter().cloned());
  args
}

/// A headless window has no monitor, so it is given the screen a window
/// would get: the one the config pins, else this machine's monitor. With
/// neither, Chrome keeps its virtual 800x600, as in Fury's own launcher.
fn headless_screen_info(
  config: &Value,
  monitor: Option<fury_platform::display::Monitor>,
) -> Option<String> {
  let screen = &config["screen"];
  let n = |k: &str| screen[k].as_u64().map(|v| v as u32);
  let depth = n("colorDepth").unwrap_or(24);
  let (Some(w), Some(h)) = (n("width"), n("height")) else {
    let m = monitor?;
    return Some(format!(
      "{{{}x{} devicePixelRatio={} colorDepth={depth} workAreaLeft={} workAreaTop={} \
       workAreaRight={} workAreaBottom={}}}",
      m.width, m.height, m.device_pixel_ratio, m.work_left, m.work_top, m.work_right, m.work_bottom
    ));
  };
  let (aw, ah) = (n("availWidth").unwrap_or(w), n("availHeight").unwrap_or(h));
  let reserved_h = h.saturating_sub(ah);
  let top = n("availTop").unwrap_or(0).min(reserved_h);
  let dpr = screen["devicePixelRatio"].as_f64().unwrap_or(1.0);
  Some(format!(
    "{{{w}x{h} devicePixelRatio={dpr} colorDepth={depth} workAreaTop={top} \
     workAreaBottom={} workAreaRight={}}}",
    reserved_h - top,
    w.saturating_sub(aw)
  ))
}

fn launch_failed(e: impl std::fmt::Display) -> String {
  serde_json::json!({
    "code": "FURY_LAUNCH_FAILED",
    "params": { "detail": e.to_string() }
  })
  .to_string()
}

/// The core's command with its config on an inherited file (fd 3 on Unix, a
/// handle on Windows), never on the command line or on disk. The carrier must
/// stay alive until the command is spawned.
///
/// `cookie_key` is the profile's own cookie key (patch 0110), on fd 4 or a
/// second handle, for the same reason: a key on the command line is readable
/// by every process on the machine.
pub fn command(
  core_binary: &Path,
  args: &[String],
  config: &Value,
  cookie_key: Option<&[u8; 32]>,
) -> Result<(Command, Vec<Carrier>), String> {
  let json = serde_json::to_vec(config).map_err(launch_failed)?;
  let carrier = Carrier::new(&json, 3).map_err(launch_failed)?;
  let key = cookie_key
    .map(|key| Carrier::new(key, 4))
    .transpose()
    .map_err(launch_failed)?;
  let mut cmd = Command::new(core_binary);
  cmd
    .args(args)
    .arg(carrier.switch("fury-fp"))
    .stdin(Stdio::null())
    .stdout(Stdio::null())
    .stderr(Stdio::null());
  carrier.attach(&mut cmd);
  if let Some(key) = &key {
    cmd.arg(key.switch("fury-oscrypt"));
    key.attach(&mut cmd);
  }
  keep_inherited_fds_open(&mut cmd, if key.is_some() { &[3, 4] } else { &[3] });
  Ok((cmd, std::iter::once(carrier).chain(key).collect()))
}

/// Spawns the core now. The launcher spawns through tokio instead, from
/// [`command`], so it can watch the child while the CDP port comes up.
#[cfg(all(test, unix))]
fn spawn(
  core_binary: &Path,
  args: &[String],
  config: &Value,
) -> Result<std::process::Child, String> {
  let (mut cmd, carrier) = command(core_binary, args, config, None)?;
  let child = cmd.spawn().map_err(launch_failed)?;
  drop(carrier);
  Ok(child)
}

/// `Carrier::attach` passes fd 3 on with `dup2(file, 3)`, which clears
/// close-on-exec only when the two differ. When the carrier's own file already
/// is fd 3 (a process with nothing else open, such as a test), `dup2` does
/// nothing and the core starts without its config. Clearing the flag after it
/// covers both cases.
#[cfg(unix)]
fn keep_inherited_fds_open(cmd: &mut Command, fds: &'static [i32]) {
  use std::os::unix::process::CommandExt;
  // SAFETY: runs in the forked child before exec; fcntl is async-signal-safe.
  unsafe {
    cmd.pre_exec(move || {
      for fd in fds {
        if libc::fcntl(*fd, libc::F_SETFD, 0) == -1 {
          return Err(std::io::Error::last_os_error());
        }
      }
      Ok(())
    });
  }
}

#[cfg(not(unix))]
fn keep_inherited_fds_open(_cmd: &mut Command, _fds: &'static [i32]) {}

#[cfg(test)]
mod tests {
  use super::*;
  use crate::fury::persona::{builtin_personas, FuryConfig};

  fn spec() -> LaunchSpec {
    LaunchSpec {
      user_data_dir: PathBuf::from("/tmp/profile"),
      proxy: Some("socks5://127.0.0.1:18080".into()),
      ui_locale: "de".into(),
      extensions: vec![],
      headless: false,
      debug_port: Some(9333),
      start_urls: vec!["about:blank".into()],
      monitor: None,
    }
  }

  #[test]
  fn context_follows_the_exit_country_and_falls_back_like_fury() {
    let de = profile_context(&ExitFacts {
      country_code: Some("de".into()),
      timezone: Some("Europe/Berlin".into()),
      location: Some((52.5, 13.4)),
      ..Default::default()
    });
    assert_eq!(de.timezone, "Europe/Berlin");
    assert_eq!(de.languages.first().map(String::as_str), Some("de-DE"));
    assert_eq!(de.ui_locale, "de");
    assert_eq!(de.geolocation, Some((52.5, 13.4)));
    assert_eq!(de.chrome_major, 158);

    let unknown = profile_context(&ExitFacts::default());
    assert_eq!(unknown.timezone, "UTC");
    assert_eq!(unknown.languages, ["en-US", "en"]);
    assert_eq!(unknown.ui_locale, "en-US");
    assert_eq!(unknown.geolocation, None);
  }

  #[test]
  fn every_builtin_persona_derives_a_config_the_core_accepts() {
    let ctx = profile_context(&ExitFacts {
      country_code: Some("US".into()),
      timezone: Some("America/New_York".into()),
      ..Default::default()
    });
    for persona in builtin_personas() {
      let id = persona.id.clone();
      let config = FuryConfig::new(persona);
      let core = core_config(&config, &ctx, None, false).unwrap_or_else(|e| panic!("{id}: {e}"));
      assert_eq!(
        core,
        core_config(&config, &ctx, None, false).unwrap(),
        "{id} is stable"
      );
    }
  }

  #[test]
  fn seeds_change_the_config_and_personas_are_checked() {
    let ctx = profile_context(&ExitFacts::default());
    let persona = builtin_personas().remove(0);
    let a = core_config(
      &FuryConfig {
        persona: persona.clone(),
        seed: 2,
      },
      &ctx,
      None,
      false,
    )
    .unwrap();
    let b = core_config(
      &FuryConfig {
        persona: persona.clone(),
        seed: 3,
      },
      &ctx,
      None,
      false,
    )
    .unwrap();
    assert_ne!(a, b);

    let mut broken = persona;
    broken.os.user_agent_template = String::new();
    let err = core_config(
      &FuryConfig {
        persona: broken,
        seed: 2,
      },
      &ctx,
      None,
      false,
    )
    .unwrap_err();
    assert!(err.contains("FURY_PERSONA_INVALID"), "{err}");
  }

  #[test]
  fn the_screen_is_the_monitor_unless_the_persona_screen_is_pinned() {
    let ctx = profile_context(&ExitFacts::default());
    let config = FuryConfig::new(builtin_personas().remove(0));
    let real = core_config(&config, &ctx, None, false).unwrap();
    assert_eq!(real["screen"]["size"], "real");
    assert!(real["screen"].get("width").is_none());

    let pinned = core_config(&config, &ctx, None, true).unwrap();
    assert!(pinned["screen"].get("size").is_none());
    assert_eq!(
      pinned["screen"]["width"].as_u64(),
      Some(u64::from(config.persona.screen.width))
    );
    assert_eq!(
      pinned["screen"]["height"].as_u64(),
      Some(u64::from(config.persona.screen.height))
    );
  }

  #[test]
  fn webrtc_gets_an_ipv4_exit_only() {
    let ctx = profile_context(&ExitFacts::default());
    let config = FuryConfig::new(builtin_personas().remove(0));
    let with = core_config(&config, &ctx, Some("203.0.113.7"), false).unwrap();
    if with.get("webrtc").is_some() {
      assert_eq!(with["webrtc"]["publicIp"], "203.0.113.7");
      assert!(with["webrtc"]["hostName"]
        .as_str()
        .unwrap()
        .ends_with(".local"));
    }
    let v6 = core_config(&config, &ctx, Some("2001:db8::1"), false).unwrap();
    assert!(v6["webrtc"].get("publicIp").is_none());
  }

  #[test]
  fn args_route_through_the_worker_and_open_cdp() {
    let args = build_args(&spec(), &Value::Null);
    assert_eq!(args[0], "--user-data-dir=/tmp/profile");
    assert!(args.contains(&"--proxy-server=socks5://127.0.0.1:18080".to_string()));
    assert!(args.contains(&"--proxy-bypass-list=<-loopback>".to_string()));
    assert!(args.contains(&"--lang=de".to_string()));
    assert!(args.contains(&"--remote-debugging-port=9333".to_string()));
    assert_eq!(
      args
        .iter()
        .filter(|a| a.starts_with("--disable-features="))
        .count(),
      1
    );
    assert_eq!(args.last().map(String::as_str), Some("about:blank"));
    assert!(!args.iter().any(|a| a.starts_with("--fury-fp")));

    let direct = build_args(
      &LaunchSpec {
        proxy: None,
        debug_port: None,
        ..spec()
      },
      &Value::Null,
    );
    assert!(!direct.iter().any(|a| a.starts_with("--proxy-server")));
    assert!(!direct
      .iter()
      .any(|a| a.starts_with("--remote-debugging-port")));
  }

  #[test]
  fn headless_takes_the_persona_screen() {
    let config = serde_json::json!({ "screen": {
      "width": 1920, "height": 1080, "availWidth": 1920, "availHeight": 1032,
      "colorDepth": 24, "devicePixelRatio": 1.0
    }});
    let args = build_args(
      &LaunchSpec {
        headless: true,
        ..spec()
      },
      &config,
    );
    assert!(args.contains(&"--headless=new".to_string()));
    let info = args
      .iter()
      .find(|a| a.starts_with("--screen-info="))
      .unwrap();
    assert!(
      info.contains("1920x1080") && info.contains("workAreaBottom=48"),
      "{info}"
    );
  }

  #[test]
  fn headless_without_a_pinned_screen_takes_the_monitor() {
    let config = serde_json::json!({ "screen": { "size": "real", "colorDepth": 24 } });
    let monitor = fury_platform::display::Monitor {
      width: 2560,
      height: 1440,
      device_pixel_ratio: 1.25,
      work_left: 0,
      work_top: 0,
      work_right: 0,
      work_bottom: 40,
    };
    let headless = LaunchSpec {
      headless: true,
      monitor: Some(monitor),
      ..spec()
    };
    let args = build_args(&headless, &config);
    let info = args
      .iter()
      .find(|a| a.starts_with("--screen-info="))
      .unwrap();
    assert!(
      info.contains("2560x1440") && info.contains("workAreaBottom=40"),
      "{info}"
    );
    let unknown = LaunchSpec {
      monitor: None,
      ..headless
    };
    assert!(!build_args(&unknown, &config)
      .iter()
      .any(|a| a.starts_with("--screen-info=")));
  }

  #[cfg(unix)]
  #[test]
  fn spawn_hands_the_config_over_on_fd_3() {
    let dir = tempfile::tempdir().unwrap();
    let out = dir.path().join("seen");
    let script = dir.path().join("core.sh");
    std::fs::write(
      &script,
      format!(
        "#!/bin/sh\necho \"$@\" > {0}\ncat <&3 >> {0}\n",
        out.display()
      ),
    )
    .unwrap();
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();

    let config = serde_json::json!({ "schema_version": 1 });
    let mut child = spawn(&script, &["--x".into()], &config).unwrap();
    let status = child.wait().unwrap();
    assert!(
      status.success(),
      "{status:?} {:?}",
      std::fs::read_to_string(&out)
    );
    let seen = std::fs::read_to_string(&out).unwrap();
    assert!(seen.starts_with("--x --fury-fp-fd=3\n"), "{seen}");
    assert!(seen.ends_with(&config.to_string()), "{seen}");
  }

  #[test]
  fn launch_options_add_their_switches() {
    let mut args = vec!["--restore-last-session".to_string()];
    apply_launch_options(&mut args, &crate::profile::LaunchOptions::default());
    assert_eq!(args, ["--restore-last-session"]);
    apply_launch_options(
      &mut args,
      &crate::profile::LaunchOptions {
        restore_session: Some(false),
        block_images: Some(true),
        block_webgl: Some(true),
        ..Default::default()
      },
    );
    assert_eq!(
      args,
      ["--blink-settings=imagesEnabled=false", "--disable-webgl"]
    );
  }

  #[test]
  fn a_randomized_launch_keeps_the_persona_not_the_seed() {
    let stored = FuryConfig::new(crate::profile::fury_migration::persona_for_os(None));
    let same = launch_config(&stored, &crate::profile::LaunchOptions::default());
    assert_eq!(same, stored);
    let random = launch_config(
      &stored,
      &crate::profile::LaunchOptions {
        randomize_fingerprint_on_launch: Some(true),
        ..Default::default()
      },
    );
    assert_eq!(random.persona, stored.persona);
    assert_ne!(random.seed, stored.seed);
  }
}
