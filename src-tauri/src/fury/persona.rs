//! Fury personas and the per-profile Fury settings.
//!
//! A persona is the machine a profile pretends to be, in the JSON shape of
//! Fury's `shared/personas/*.json` (`Persona` in Fury's `shared-rs/src/persona.rs`).
//! Only the fields Deiden reads or validates are typed; everything else is
//! kept in `extra` so a persona survives a round trip through Deiden unchanged.
//!
//! The core never reads a persona. At launch the persona and the profile's
//! seed are turned into the core's own config (6.4). The seed alone decides the
//! canvas/WebGL/audio noise: two profiles with the same persona and seed are
//! the same fingerprint (spike, 07-ENGINE-FURY.md §8.2), so every profile gets
//! its own random seed when it is created and keeps it, synced, for life.

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

const WINDOWS_11_RTX4060: &str = include_str!("personas/windows-11-rtx4060-1920x1080.json");
const MACOS_15_M_SERIES: &str = include_str!("personas/macos-15-m-series-1728x1117.json");

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct FuryPersona {
  pub id: String,
  pub weight: f64,
  pub os: PersonaOs,
  pub gpu: PersonaGpu,
  pub screen: PersonaScreen,
  pub cpu: PersonaCpu,
  pub memory_gb: u32,
  #[serde(default)]
  pub max_touch_points: u32,
  pub fonts: Vec<String>,
  #[serde(flatten)]
  pub extra: Map<String, Value>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct PersonaOs {
  pub name: String,
  pub version: String,
  pub arch: String,
  pub user_agent_template: String,
  pub platform: String,
  pub ch_platform: String,
  pub ch_platform_version: String,
  pub ch_architecture: String,
  pub ch_bitness: String,
  #[serde(flatten)]
  pub extra: Map<String, Value>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct PersonaGpu {
  pub webgl_vendor: String,
  pub webgl_renderer: String,
  #[serde(flatten)]
  pub extra: Map<String, Value>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct PersonaScreen {
  pub width: u32,
  pub height: u32,
  pub avail_width: u32,
  pub avail_height: u32,
  pub color_depth: u32,
  pub device_pixel_ratio: f64,
  #[serde(flatten)]
  pub extra: Map<String, Value>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct PersonaCpu {
  pub cores: u32,
  #[serde(flatten)]
  pub extra: Map<String, Value>,
}

/// The Fury settings of one profile. Part of the profile's metadata, so it
/// syncs with it and a profile shows the same fingerprint on every device.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct FuryConfig {
  pub persona: FuryPersona,
  pub seed: u64,
}

impl FuryConfig {
  pub fn new(persona: FuryPersona) -> Self {
    Self {
      persona,
      seed: new_seed(),
    }
  }
}

/// Seeds stay below 2^53 so the frontend, which reads them as JS numbers,
/// never rounds one into another profile's fingerprint.
pub const MAX_SEED: u64 = (1 << 53) - 1;

/// A random noise seed in `2..=MAX_SEED`. Never 0 or 1: Fury's own CLI falls
/// back to 1 when no seed is given, and a profile must not share the
/// fingerprint of that default.
pub fn new_seed() -> u64 {
  2 + rand::random::<u64>() % (MAX_SEED - 1)
}

/// The personas that ship with Deiden, copied from Fury (see personas/NOTICE).
pub fn builtin_personas() -> Vec<FuryPersona> {
  [WINDOWS_11_RTX4060, MACOS_15_M_SERIES]
    .iter()
    .map(|json| serde_json::from_str(json).expect("built-in persona parses"))
    .collect()
}

pub fn builtin_persona(id: &str) -> Option<FuryPersona> {
  builtin_personas().into_iter().find(|p| p.id == id)
}

/// The problems that would make a persona an inconsistent fingerprint, as
/// short field paths. Empty means valid.
pub fn validate(p: &FuryPersona) -> Vec<String> {
  let mut problems = Vec::new();
  let mut check = |ok: bool, what: &str| {
    if !ok {
      problems.push(what.to_string());
    }
  };
  check(!p.id.trim().is_empty(), "id");
  check((0.0..=1.0).contains(&p.weight), "weight");
  check(
    p.os.user_agent_template.contains("{CHROME_MAJOR}"),
    "os.user_agent_template",
  );
  for (value, name) in [
    (&p.os.name, "os.name"),
    (&p.os.platform, "os.platform"),
    (&p.os.ch_platform, "os.ch_platform"),
    (&p.gpu.webgl_vendor, "gpu.webgl_vendor"),
    (&p.gpu.webgl_renderer, "gpu.webgl_renderer"),
  ] {
    check(!value.trim().is_empty(), name);
  }
  check(p.screen.width > 0 && p.screen.height > 0, "screen.size");
  check(
    p.screen.avail_width <= p.screen.width && p.screen.avail_height <= p.screen.height,
    "screen.avail",
  );
  check(
    p.screen.device_pixel_ratio > 0.0,
    "screen.device_pixel_ratio",
  );
  check(p.cpu.cores > 0, "cpu.cores");
  check(p.memory_gb > 0, "memory_gb");
  check(!p.fonts.is_empty(), "fonts");
  problems
}

/// The device a Fury profile presents, as a JSON object string: its persona
/// and the seed that varies the noise. `None` for a profile without one.
pub fn profile_fingerprint(profile: &crate::profile::BrowserProfile) -> Option<String> {
  let config = profile.fury_config.as_ref()?;
  serde_json::to_string(&serde_json::json!({
    "persona": config.persona,
    "seed": config.seed,
  }))
  .ok()
}

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn builtin_personas_parse_and_validate() {
    let personas = builtin_personas();
    assert_eq!(personas.len(), 2);
    for p in &personas {
      assert!(validate(p).is_empty(), "{}: {:?}", p.id, validate(p));
    }
    assert!(builtin_persona("windows-11-rtx4060-1920x1080").is_some());
    assert!(builtin_persona("missing").is_none());
  }

  /// Numbers compared by value: a persona's `"device_pixel_ratio": 2` comes
  /// back as `2.0`, which is the same number to every reader.
  fn as_f64(v: Value) -> Value {
    match v {
      Value::Number(n) => serde_json::json!(n.as_f64()),
      Value::Array(a) => Value::Array(a.into_iter().map(as_f64).collect()),
      Value::Object(o) => Value::Object(o.into_iter().map(|(k, v)| (k, as_f64(v))).collect()),
      other => other,
    }
  }

  #[test]
  fn persona_round_trips_without_losing_fields() {
    for json in [WINDOWS_11_RTX4060, MACOS_15_M_SERIES] {
      let original: Value = serde_json::from_str(json).unwrap();
      let persona: FuryPersona = serde_json::from_value(original.clone()).unwrap();
      assert_eq!(
        as_f64(serde_json::to_value(&persona).unwrap()),
        as_f64(original)
      );
    }
  }

  #[test]
  fn validate_names_each_broken_field() {
    let mut p = builtin_persona("windows-11-rtx4060-1920x1080").unwrap();
    p.os.user_agent_template = "Mozilla/5.0 Chrome/158".into();
    p.screen.avail_width = p.screen.width + 1;
    p.fonts.clear();
    assert_eq!(
      validate(&p),
      ["os.user_agent_template", "screen.avail", "fonts"]
    );
  }

  #[test]
  fn each_new_config_gets_its_own_seed() {
    let persona = builtin_personas().remove(0);
    let a = FuryConfig::new(persona.clone());
    let b = FuryConfig::new(persona);
    assert_ne!(a.seed, b.seed);
    for seed in [a.seed, b.seed] {
      assert!((2..=MAX_SEED).contains(&seed));
    }
  }

  #[test]
  fn config_round_trips_through_json() {
    let config = FuryConfig::new(builtin_personas().remove(1));
    let back: FuryConfig = serde_json::from_str(&serde_json::to_string(&config).unwrap()).unwrap();
    assert_eq!(back, config);
  }
}
