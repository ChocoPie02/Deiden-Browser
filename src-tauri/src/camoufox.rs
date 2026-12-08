//! Camoufox engine support — mobile persona (Android, iOS) fallback.
//!
//! STATUS (Phase 2.1 done): wired into `BrowserType::Camoufox`, download
//! pipeline (`ApiClient::fetch_camoufox_version_with_caching`), and
//! `DownloadedBrowsersRegistry` via `CamoufoxBrowser` in `browser.rs`.
//! Phase 2.2 (launch dispatch in `browser_runner.rs` → `camoufox_manager.rs`)
//! and Phase 2.3 (UI engine-radio + mobile presets in profile create dialog)
//! are TODO. See `docs/PHASE2_CAMOUFOX.md` for the plan.
//!
//! Why Camoufox and not more Wayfern:
//!
//! - Wayfern's cross-OS fingerprint generation is token-gated at the binary
//!   level (`WAYFERN_CROSS_OS_REQUIRES_PLAN`). Sign-locked by Donut Inc.'s
//!   RSA key. Cannot be bypassed from client code alone.
//! - Camoufox is a Firefox fork (daijro/camoufox, MPL-2.0) with every
//!   fingerprint field including `platform`, `userAgent`, `screen` and
//!   WebGL vendor settable from client config. No server validation, no
//!   token, no plan gate.
//! - Target use case here: mobile personas (Android, iOS) for sosmed
//!   multi-account from a desktop host. Wayfern stays the default for
//!   desktop Chromium personas.
//!
//! Camoufox release feed:
//!   https://api.github.com/repos/daijro/camoufox/releases/latest
//! Platforms exposed in release assets (as of camoufox-135.0.1):
//!   camoufox-{version}-lin.x86_64.zip
//!   camoufox-{version}-lin.arm64.zip
//!   camoufox-{version}-mac.x86_64.zip
//!   camoufox-{version}-mac.arm64.zip
//!   camoufox-{version}-win.x86_64.zip
//!   camoufox-{version}-win.arm64.zip
//!
//! Automation API: Marionette (Firefox native) — Playwright via its Firefox
//! backend, or `camoufox_py` Python wrapper. NOT CDP. The existing
//! `BrowserManipulationApi` will need a per-browser dispatcher (Phase 2.4).

#![allow(dead_code)]

use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

/// URL of the Camoufox release manifest. GitHub's own releases API is
/// anonymous and unlimited for public repos at 60 req/hour unauthenticated,
/// enough for a weekly version check with caching.
pub fn camoufox_versions_url() -> String {
  std::env::var("DEIDEN_CAMOUFOX_VERSIONS_URL")
    .unwrap_or_else(|_| "https://api.github.com/repos/daijro/camoufox/releases/latest".to_string())
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CamoufoxVersionInfo {
  pub version: String,
  pub downloads: std::collections::HashMap<String, Option<String>>,
}

/// Map host (os, arch) to a release-asset slot name.
///
/// Returns None on unsupported combinations (e.g. mobile hosts — Camoufox is
/// a desktop runtime even when it IMPERSONATES a mobile device).
///
/// Slot format is taken directly from the asset filename, e.g.
/// `camoufox-159.0-beta.43-mac.arm64.zip` → slot `mac.arm64`. As of 159.0-beta,
/// Windows only ships x86_64 and i686; a Windows-on-ARM host falls back to
/// x86_64 (which runs under Windows-ARM emulation, same trick as the Wayfern
/// slot matcher). Intel Mac is `mac.x86_64`, ARM Mac is `mac.arm64`.
pub fn camoufox_slot_for(os: &str, arch: &str) -> Option<String> {
  let slot = match (os, arch) {
    ("linux", "x86_64") | ("linux", "x64") => "lin.x86_64",
    ("linux", "aarch64") | ("linux", "arm64") => "lin.arm64",
    ("macos", "x86_64") | ("macos", "x64") => "mac.x86_64",
    ("macos", "aarch64") | ("macos", "arm64") => "mac.arm64",
    ("windows", "x86_64") | ("windows", "x64") => "win.x86_64",
    // Windows ARM64 hosts run x86_64 Firefox builds under emulation; no native
    // Camoufox ARM64 Windows asset ships. Keep this fallback explicit so a
    // future ARM-native asset has a clear override point.
    ("windows", "aarch64") | ("windows", "arm64") => "win.x86_64",
    ("windows", "x86") | ("windows", "i686") => "win.i686",
    _ => return None,
  };
  Some(slot.to_string())
}

/// Fingerprint config passed to Camoufox at launch.
///
/// Camoufox reads `CAMOU_CONFIG` env var (JSON string) at process start.
/// Everything is applied at the C++/Firefox-engine layer, so there's no
/// JS probe that can detect the override.
///
/// Field names match what Camoufox itself expects — do NOT rename to snake
/// case. See https://camoufox.com/python/usage/#config for the full schema.
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct CamoufoxConfig {
  /// Full user-agent string, e.g. for Android Chrome:
  ///   "Mozilla/5.0 (Linux; Android 14; Pixel 8) AppleWebKit/537.36 ..."
  pub navigator_user_agent: Option<String>,
  /// "Android", "iOS", "Linux armv8l", "iPhone".
  pub navigator_platform: Option<String>,
  pub navigator_app_version: Option<String>,
  pub navigator_oscpu: Option<String>,
  pub navigator_vendor: Option<String>,
  pub navigator_language: Option<String>,
  pub navigator_languages: Option<Vec<String>>,
  pub navigator_hardware_concurrency: Option<u32>,
  pub navigator_device_memory: Option<f32>,
  pub navigator_max_touch_points: Option<u32>,
  pub screen_width: Option<u32>,
  pub screen_height: Option<u32>,
  pub screen_avail_width: Option<u32>,
  pub screen_avail_height: Option<u32>,
  pub screen_pixel_depth: Option<u32>,
  pub screen_color_depth: Option<u32>,
  pub window_device_pixel_ratio: Option<f32>,
  pub window_outer_width: Option<u32>,
  pub window_outer_height: Option<u32>,
  pub window_inner_width: Option<u32>,
  pub window_inner_height: Option<u32>,
  pub webgl_vendor: Option<String>,
  pub webgl_renderer: Option<String>,
  pub timezone: Option<String>,
  pub geolocation_latitude: Option<f64>,
  pub geolocation_longitude: Option<f64>,
  pub geolocation_accuracy: Option<f64>,
  /// WebRTC public/local IP override — critical for mobile persona on
  /// residential proxy; leak here = account burned.
  pub webrtc_public_ip: Option<String>,
  pub webrtc_local_ip: Option<String>,
  /// Fonts in pxls.
  pub fonts: Option<Vec<String>>,
  /// Battery API (mobile browsers expose it).
  pub battery_level: Option<f32>,
  pub battery_charging: Option<bool>,
  pub battery_charging_time: Option<f64>,
  pub battery_discharging_time: Option<f64>,
}

impl CamoufoxConfig {
  /// Preset: Pixel 8, Android 14, Chrome Mobile.
  pub fn android_pixel8() -> Self {
    Self {
      navigator_user_agent: Some(
        "Mozilla/5.0 (Linux; Android 14; Pixel 8) AppleWebKit/537.36 \
         (KHTML, like Gecko) Chrome/131.0.0.0 Mobile Safari/537.36"
          .to_string(),
      ),
      navigator_platform: Some("Linux armv81".to_string()),
      navigator_app_version: Some(
        "5.0 (Linux; Android 14; Pixel 8) AppleWebKit/537.36 \
         (KHTML, like Gecko) Chrome/131.0.0.0 Mobile Safari/537.36"
          .to_string(),
      ),
      navigator_oscpu: None, // Chrome doesn't expose oscpu, only Firefox UA strings do
      navigator_vendor: Some("Google Inc.".to_string()),
      navigator_hardware_concurrency: Some(8),
      navigator_device_memory: Some(8.0),
      navigator_max_touch_points: Some(5),
      screen_width: Some(412),
      screen_height: Some(915),
      screen_avail_width: Some(412),
      screen_avail_height: Some(915),
      screen_pixel_depth: Some(24),
      screen_color_depth: Some(24),
      window_device_pixel_ratio: Some(2.625),
      webgl_vendor: Some("ARM".to_string()),
      webgl_renderer: Some("Mali-G715 MC11".to_string()),
      ..Default::default()
    }
  }

  /// Preset: iPhone 15, iOS 17, Safari Mobile.
  pub fn ios_iphone15() -> Self {
    Self {
      navigator_user_agent: Some(
        "Mozilla/5.0 (iPhone; CPU iPhone OS 17_5 like Mac OS X) \
         AppleWebKit/605.1.15 (KHTML, like Gecko) Version/17.5 \
         Mobile/15E148 Safari/604.1"
          .to_string(),
      ),
      navigator_platform: Some("iPhone".to_string()),
      navigator_vendor: Some("Apple Computer, Inc.".to_string()),
      navigator_hardware_concurrency: Some(6),
      navigator_device_memory: None, // iOS Safari doesn't expose deviceMemory
      navigator_max_touch_points: Some(5),
      screen_width: Some(393),
      screen_height: Some(852),
      screen_avail_width: Some(393),
      screen_avail_height: Some(852),
      window_device_pixel_ratio: Some(3.0),
      webgl_vendor: Some("Apple Inc.".to_string()),
      webgl_renderer: Some("Apple GPU".to_string()),
      ..Default::default()
    }
  }
}

/// Platform-specific executable path.
pub fn get_executable_path(install_dir: &Path) -> Result<PathBuf, String> {
  #[cfg(target_os = "macos")]
  {
    // Camoufox.app/Contents/MacOS/camoufox
    let app = std::fs::read_dir(install_dir)
      .map_err(|e| e.to_string())?
      .filter_map(Result::ok)
      .find(|e| e.path().extension().is_some_and(|x| x == "app"))
      .ok_or("Camoufox.app not found")?;
    let mut bin = app.path();
    bin.push("Contents");
    bin.push("MacOS");
    bin.push("camoufox");
    return Ok(bin);
  }
  #[cfg(target_os = "linux")]
  {
    let bin = install_dir.join("camoufox");
    if bin.exists() {
      return Ok(bin);
    }
    return Err(format!("camoufox not found in {}", install_dir.display()));
  }
  #[cfg(target_os = "windows")]
  {
    let bin = install_dir.join("camoufox.exe");
    if bin.exists() {
      return Ok(bin);
    }
    return Err(format!(
      "camoufox.exe not found in {}",
      install_dir.display()
    ));
  }
  #[cfg(not(any(target_os = "macos", target_os = "linux", target_os = "windows")))]
  {
    let _ = install_dir;
    Err("Unsupported host OS for Camoufox".to_string())
  }
}

/// Is a given Camoufox version already installed under `binaries_dir/<version>/`.
pub fn is_version_downloaded(version: &str, binaries_dir: &Path) -> bool {
  let install_dir = binaries_dir.join("camoufox").join(version);
  get_executable_path(&install_dir).is_ok()
}
