//! Starting a Fury profile from Deiden's launch path.
//!
//! The runner does the shared launch steps (proxy and VPN workers, gates,
//! extensions, PID ownership) and calls [`launch`] to start the core. The
//! browser is then tracked in `browser_registry`, which status, stop and every
//! CDP tool read.

use std::path::{Path, PathBuf};
use std::time::Duration;

use super::launch::{self, ExitFacts, LaunchSpec};
use crate::browser_registry::{BrowserLaunchResult, BrowserRegistry};
use crate::chromium_common::{
  apply_launch_args, find_free_port, force_kill_process, launch_pages, LaunchKind,
};
use crate::profile::BrowserProfile;

/// How long the exit probe of a direct profile may hold up its launch.
const DIRECT_PROBE_LIMIT: Duration = Duration::from_secs(8);

/// Where the profile's traffic leaves, placed with the bundled MaxMind data.
/// A routed profile uses the exit `fingerprint_consistency` measured; a
/// direct one is this machine, measured here.
pub async fn exit_facts(
  profile: &BrowserProfile,
  upstream: Option<&crate::browser::ProxySettings>,
) -> ExitFacts {
  let routed = profile.proxy_id.is_some() || profile.vpn_id.is_some();
  let ip = if routed {
    crate::fingerprint_consistency::launch_exit_ip(profile, upstream).await
  } else {
    tokio::time::timeout(DIRECT_PROBE_LIMIT, crate::ip_utils::fetch_public_ip(None))
      .await
      .ok()
      .and_then(Result::ok)
  };
  let Some(ip) = ip else {
    log::warn!(
      "Fury launch without an exit, using UTC and en-US profile={}",
      profile.id
    );
    return ExitFacts::default();
  };
  match crate::geolocation::get_geolocation(&ip) {
    Ok(geo) => ExitFacts {
      ip: Some(ip),
      country_code: geo.locale.region.clone(),
      timezone: Some(geo.timezone),
      location: Some((geo.latitude, geo.longitude)),
    },
    Err(e) => {
      log::debug!(
        "Fury exit not geolocated profile={} err=\"{}\"",
        profile.id,
        crate::log_redaction::text(&e.to_string())
      );
      ExitFacts {
        ip: Some(ip),
        ..Default::default()
      }
    }
  }
}

/// One Fury launch, as the runner prepared it.
pub struct FuryLaunch<'a> {
  pub profile: &'a BrowserProfile,
  pub profile_path: &'a str,
  pub executable: &'a Path,
  /// The local worker as a proxy URL.
  pub proxy: Option<&'a str>,
  pub exit: &'a ExitFacts,
  pub url: Option<&'a str>,
  pub extensions: &'a [String],
  pub remote_debugging_port: Option<u16>,
  pub headless: bool,
  pub kind: LaunchKind,
}

/// The profile's cookie key for Fury (patch 0110), from its `os_crypt_key`
/// file, made now when the profile has none. Cookies an older engine sealed
/// with the same file are sealed again for Fury first. `None` only when no key
/// file can be written, and the core then falls back to the machine's keychain.
fn profile_cookie_key(profile_id: &str, user_data_dir: &Path) -> Option<[u8; 32]> {
  use crate::profile_import::os_crypt;
  if let Err(e) = os_crypt::TargetKey::ensure(user_data_dir) {
    log::warn!("Cookie key unavailable profile={profile_id} err=\"{e}\"");
    return None;
  }
  let contents = std::fs::read(user_data_dir.join(os_crypt::KEY_FILE_NAME)).ok()?;
  let cookies = crate::cookie_manager::CookieManager::chromium_cookie_path(user_data_dir);
  match os_crypt::rekey_cookies(&cookies, &contents) {
    Ok(0) => {}
    Ok(n) => log::info!("Cookies sealed again for Fury profile={profile_id} rows={n}"),
    Err(e) => log::warn!("Cookie rekey failed profile={profile_id} err=\"{e}\""),
  }
  match os_crypt::rekey_logins(&user_data_dir.join("Default").join("Login Data"), &contents) {
    Ok(0) => {}
    Ok(n) => log::info!("Saved passwords sealed again for Fury profile={profile_id} rows={n}"),
    Err(e) => log::warn!("Password rekey failed profile={profile_id} err=\"{e}\""),
  }
  Some(os_crypt::fury_key(&contents))
}

fn persona_missing() -> String {
  serde_json::json!({ "code": "FURY_PERSONA_MISSING" }).to_string()
}

/// Starts the core and waits for its DevTools port. CDP is always on: every
/// automation path in Deiden drives the browser through it.
pub async fn launch(request: FuryLaunch<'_>) -> Result<BrowserLaunchResult, String> {
  let profile = request.profile;
  let stored = profile.fury_config.as_ref().ok_or_else(persona_missing)?;
  let config = launch::launch_config(stored, &profile.launch_options);
  let ctx = launch::profile_context(request.exit);
  let core = launch::core_config(&config, &ctx, request.exit.ip.as_deref())?;

  let port = match request.remote_debugging_port {
    Some(port) => port,
    None => find_free_port()
      .await
      .map_err(|e| crate::backend_error_with_detail("FURY_LAUNCH_FAILED", e))?,
  };
  let start_urls = launch_pages(request.url, &profile.start_urls, request.kind)
    .into_iter()
    .map(str::to_string)
    .collect();
  let spec = LaunchSpec {
    user_data_dir: PathBuf::from(request.profile_path),
    proxy: request.proxy.map(str::to_string),
    ui_locale: ctx.ui_locale.clone(),
    extensions: request.extensions.iter().map(PathBuf::from).collect(),
    headless: request.headless,
    debug_port: Some(port),
    start_urls,
    monitor: request
      .headless
      .then(fury_platform::display::primary)
      .flatten(),
  };
  let mut args = launch::build_args(&spec, &core);
  // The person's own switches, checked against the launch-arg whitelist when
  // they were saved.
  launch::apply_launch_options(&mut args, &profile.launch_options);
  apply_launch_args(&mut args, &profile.launch_args);
  // A given URL or an automation run starts from that page alone, never from
  // the tabs of the last session.
  if request.url.is_some() || request.kind == LaunchKind::Automation {
    args.retain(|arg| arg != "--restore-last-session");
  }
  let cookie_key = profile_cookie_key(&profile.id.to_string(), Path::new(request.profile_path));
  crate::cookie_health::log_before_launch(&profile.id.to_string(), Path::new(request.profile_path));

  let (command, carrier) = launch::command(request.executable, &args, &core, cookie_key.as_ref())?;
  let mut child = tokio::process::Command::from(command)
    .spawn()
    .map_err(|e| crate::backend_error_with_detail("FURY_LAUNCH_FAILED", e))?;
  drop(carrier);
  let pid = child.id();
  log::info!(
    "Fury core spawned profile={} pid={pid:?} cdp_port={port} persona={}",
    profile.id,
    crate::log_redaction::Plain(&config.persona.id),
  );

  let manager = BrowserRegistry::instance();
  if let Err(e) = manager
    .wait_for_cdp_ready_while_running(port, &mut child, &profile.id)
    .await
  {
    if let Some(pid) = pid {
      log::warn!(
        "Browser killed during launch profile={} pid={pid} reason=cdp_not_ready",
        profile.id
      );
      force_kill_process(pid);
    }
    return Err(crate::backend_error_with_detail("FURY_LAUNCH_FAILED", e));
  }
  drop(child);

  Ok(
    manager
      .register_instance(pid, request.profile_path, request.url, port)
      .await,
  )
}
