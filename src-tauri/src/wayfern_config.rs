//! The settings a profile stored for the Wayfern engine. Profiles still
//! carry them (`BrowserProfile::wayfern_config`) until every reader is gone;
//! Fury takes none of them.

use crate::chromium_common::checked_launch_args;
use serde::{Deserialize, Serialize};
use serde_json::Value;

/// A field that holds a JSON object as text. Scripts and hand edits often
/// write the object itself; it is read as its text, so the profile still
/// loads.
fn json_text<'de, D>(deserializer: D) -> Result<Option<String>, D::Error>
where
  D: serde::Deserializer<'de>,
{
  Ok(
    match Option::<serde_json::Value>::deserialize(deserializer)? {
      None | Some(serde_json::Value::Null) => None,
      Some(serde_json::Value::String(text)) => Some(text),
      Some(value) => Some(value.to_string()),
    },
  )
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct WayfernConfig {
  #[serde(
    default,
    deserialize_with = "json_text",
    skip_serializing_if = "Option::is_none"
  )]
  pub fingerprint: Option<String>,
  #[serde(default)]
  pub randomize_fingerprint_on_launch: Option<bool>,
  #[serde(default)]
  pub os: Option<String>,
  #[serde(default)]
  pub screen_max_width: Option<u32>,
  #[serde(default)]
  pub screen_max_height: Option<u32>,
  #[serde(default)]
  pub screen_min_width: Option<u32>,
  #[serde(default)]
  pub screen_min_height: Option<u32>,
  #[serde(default)]
  pub geoip: Option<serde_json::Value>, // For compatibility with shared config form
  #[serde(default)]
  pub block_images: Option<bool>, // For compatibility with shared config form
  /// LEGACY on/off switch kept for stored configs; `webrtc_mode` wins when
  /// both are present, and `Some(true)` alone reads as `block`.
  #[serde(default)]
  pub block_webrtc: Option<bool>,
  /// How WebRTC may connect: `auto`, `tcp_only` or `block`. `None` is `auto`.
  #[serde(default)]
  pub webrtc_mode: Option<String>,
  /// The user's edits to the profile's persona, as a JSON array of
  /// `{id,label,value}`. It holds only edits. An empty value removes that row
  /// from what the browser offers.
  #[serde(default, deserialize_with = "json_text")]
  pub persona: Option<String>,
  /// A still (.png) or clip (.y4m/.mjpeg) the camera shows, as an absolute
  /// path. `None` means the computer's own camera. A file that is set is
  /// always used, never the computer's camera.
  #[serde(default)]
  pub camera_file: Option<String>,
  /// `x,y,width,height` in SOURCE pixels, cropped before the frame is scaled.
  #[serde(default)]
  pub camera_crop: Option<String>,
  /// Whether an interactive launch reopens the windows and tabs of the last
  /// session. `None` is the default, which is on. Some launch kinds never
  /// restore, whatever this says.
  #[serde(default)]
  pub restore_session: Option<bool>,
  #[serde(default, skip_serializing_if = "Vec::is_empty")]
  pub launch_args: Vec<String>,
  #[serde(default)]
  pub block_webgl: Option<bool>,
  #[serde(default, skip_serializing)]
  pub proxy: Option<String>,
  /// The screen for a new profile, one of `screen_options`. Read only while
  /// the profile is created, and never stored.
  #[serde(default, skip_serializing)]
  pub screen: Option<ScreenSize>,
  /// Stable signature of the proxy/VPN/geoip the fingerprint's location data
  /// (timezone, latitude/longitude, language) was last computed for. Compared
  /// on launch to detect that the routing changed since creation, so the
  /// location can be refreshed instead of showing stale data.
  #[serde(default)]
  pub geo_proxy_signature: Option<String>,
  #[serde(default)]
  pub identity_id: Option<String>,
  #[serde(
    default,
    deserialize_with = "json_text",
    skip_serializing_if = "Option::is_none"
  )]
  pub identity_baseline: Option<String>,
  /// The user's own edits to the fingerprint, as a JSON object of fingerprint
  /// fields, sent as `setIdentity` overrides. `None` means no edits.
  #[serde(default, deserialize_with = "json_text")]
  pub identity_overrides: Option<String>,
  /// The location of the profile's exit (timezone, timezoneOffset, language,
  /// languages, latitude, longitude, accuracy) as a JSON object.
  #[serde(default, deserialize_with = "json_text")]
  pub location: Option<String>,
}

/// A claimed screen in CSS pixels.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct ScreenSize {
  pub width: u32,
  pub height: u32,
}

impl WayfernConfig {
  /// For imports: keep only arguments this account may store, or none.
  pub async fn sanitize_launch_args(&mut self) {
    match checked_launch_args(&self.launch_args).await {
      Ok(args) => self.launch_args = args,
      Err(error) => {
        log::warn!("Imported launch arguments dropped err=\"{error}\"");
        self.launch_args.clear();
      }
    }
  }
}

/// The WebRTC mode of a launch.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WebRtcMode {
  Auto,
  TcpOnly,
  Block,
}

impl WebRtcMode {
  pub fn parse(value: &str) -> Option<Self> {
    match value.trim().to_ascii_lowercase().as_str() {
      "auto" => Some(Self::Auto),
      "tcp_only" | "tcp-only" | "tcponly" => Some(Self::TcpOnly),
      "block" | "blocked" | "off" => Some(Self::Block),
      _ => None,
    }
  }

  pub fn switch_value(self) -> &'static str {
    match self {
      Self::Auto => "auto",
      Self::TcpOnly => "tcp_only",
      Self::Block => "block",
    }
  }
}

const GEO_PARAM_KEYS: [&str; 4] = ["timezone", "language", "latitude", "longitude"];

/// Location fields a stored fingerprint carries apart from its device.
const LOCALE_CARRY_OVER_KEYS: [&str; 7] = [
  "timezone",
  "timezoneOffset",
  "language",
  "languages",
  "latitude",
  "longitude",
  "accuracy",
];

/// Parse a stored fingerprint JSON into its object, tolerating the legacy
/// `{ "fingerprint": {...} }` wrapper some old profiles carry.
pub fn fingerprint_object(fingerprint_json: &str) -> Option<serde_json::Map<String, Value>> {
  let parsed: Value = serde_json::from_str(fingerprint_json).ok()?;
  parsed
    .get("fingerprint")
    .unwrap_or(&parsed)
    .as_object()
    .cloned()
}

/// A stored JSON object field (`identity_overrides`, `location`), or an
/// empty map when absent or unparsable.
pub fn stored_object(json: Option<&str>) -> serde_json::Map<String, Value> {
  json.and_then(fingerprint_object).unwrap_or_default()
}

/// The location fields a device object carries, in the shape
/// `WayfernConfig::location` stores; `None` when it carries none.
pub fn location_of(device: &serde_json::Map<String, Value>) -> Option<String> {
  let location: serde_json::Map<String, Value> = LOCALE_CARRY_OVER_KEYS
    .iter()
    .filter_map(|key| {
      device
        .get(*key)
        .filter(|value| !value.is_null())
        .map(|value| (key.to_string(), value.clone()))
    })
    .collect();
  (!location.is_empty())
    .then(|| serde_json::to_string(&location).ok())
    .flatten()
}

/// Edits from a whole fingerprint a caller gave: every field it names, except
/// the location keys, which go in `location`.
pub fn overrides_from_explicit_fingerprint(
  fingerprint: &serde_json::Map<String, Value>,
) -> serde_json::Map<String, Value> {
  fingerprint
    .iter()
    .filter(|(key, value)| {
      !GEO_PARAM_KEYS.contains(&key.as_str())
        && !LOCALE_CARRY_OVER_KEYS.contains(&key.as_str())
        && !value.is_null()
    })
    .map(|(key, value)| (key.clone(), value.clone()))
    .collect()
}
