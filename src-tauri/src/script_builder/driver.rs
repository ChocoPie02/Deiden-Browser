//! The one interface the executor drives a browser through, whatever the
//! engine: Wayfern over CDP (Fase 3, built on the MCP tool engine) or Camoufox
//! (Fase 6). A script never names an engine.
//!
//! Every method acts on the page the profile's automation is attached to.
//! Text reaching `type_text` is already resolved (template tokens replaced),
//! so a driver must never log it or put it in an error.

use super::model::{
  ExtractSource, KeyModifier, ScrollDirection, TargetSpec, WaitCondition, WaitUntil,
};
use async_trait::async_trait;

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum DriverError {
  /// The element, text or page state was not there in time.
  #[error("timed out: {0}")]
  Timeout(String),
  /// No element (or more than one) matched the target.
  #[error("not found: {0}")]
  NotFound(String),
  /// Loading a page failed.
  #[error("navigation failed: {0}")]
  Navigation(String),
  /// The person paused the run or took over the browser.
  #[error("interrupted: {0}")]
  Interrupted(String),
  /// The browser or its connection failed.
  #[error("engine error: {0}")]
  Engine(String),
}

impl DriverError {
  /// A stable code for traces and MCP output.
  pub fn code(&self) -> &'static str {
    match self {
      DriverError::Timeout(_) => "TIMEOUT",
      DriverError::NotFound(_) => "NOT_FOUND",
      DriverError::Navigation(_) => "NAVIGATION_FAILED",
      DriverError::Interrupted(_) => "INTERRUPTED",
      DriverError::Engine(_) => "ENGINE_ERROR",
    }
  }
}

#[async_trait]
pub trait AutomationDriver: Send {
  async fn navigate(&mut self, url: &str, wait_until: WaitUntil) -> Result<(), DriverError>;

  async fn click(&mut self, target: &TargetSpec) -> Result<(), DriverError>;

  /// Focus the field and type `text` key by key (`humanize`) or at once.
  async fn type_text(
    &mut self,
    target: &TargetSpec,
    text: &str,
    clear_first: bool,
    humanize: bool,
  ) -> Result<(), DriverError>;

  /// Wait until the condition holds, or fail with `Timeout` after
  /// `timeout_ms`.
  async fn wait_for(
    &mut self,
    condition: &WaitCondition,
    timeout_ms: u64,
  ) -> Result<(), DriverError>;

  async fn current_url(&mut self) -> Result<String, DriverError>;

  /// Whether the target names an element on the page now. Answers at once,
  /// without waiting for one to appear.
  async fn element_exists(&mut self, target: &TargetSpec) -> Result<bool, DriverError>;

  /// Whether the page shows `text` now.
  async fn text_present(&mut self, text: &str) -> Result<bool, DriverError>;

  async fn press_key(&mut self, key: &str, modifiers: &[KeyModifier]) -> Result<(), DriverError>;

  async fn scroll(&mut self, direction: ScrollDirection, pages: f64) -> Result<(), DriverError>;

  async fn hold(&mut self, target: &TargetSpec, duration_ms: u64) -> Result<(), DriverError>;

  /// A JPEG of the viewport, or of the whole page.
  async fn screenshot(&mut self, full_page: bool) -> Result<Vec<u8>, DriverError>;

  /// Read `source` from the target, or from the page when there is none.
  /// The value may be private: a driver never logs it or quotes it in an
  /// error.
  async fn extract(
    &mut self,
    target: Option<&TargetSpec>,
    source: ExtractSource,
    attribute: Option<&str>,
  ) -> Result<String, DriverError>;
}

#[cfg(test)]
pub mod mock {
  //! A driver that records every call and fails on demand, for executor tests.

  use super::*;
  use std::collections::HashMap;
  use std::time::Duration;

  #[derive(Debug, Clone, PartialEq, Eq)]
  pub enum Call {
    Navigate(String),
    Click(String),
    Type {
      target: String,
      text: String,
      clear_first: bool,
      humanize: bool,
    },
    WaitFor(String),
    Probe(String),
    Key(String),
    Scroll(String),
    Hold(String, u64),
    Screenshot(bool),
    Extract(String),
  }

  #[derive(Default)]
  pub struct MockDriver {
    pub calls: Vec<Call>,
    /// The n-th call (from 0) fails with this error.
    pub fail_at: HashMap<usize, DriverError>,
    /// Every call takes this long, to exercise timeouts and cancellation.
    pub delay: Option<Duration>,
    pub url: String,
    /// What `element_exists` and `text_present` find: target descriptions
    /// and texts.
    pub present: std::collections::HashSet<String>,
    /// What `extract` reads, by `<target description>/<source>`.
    pub page_values: HashMap<String, String>,
  }

  impl MockDriver {
    async fn record(&mut self, call: Call) -> Result<(), DriverError> {
      if let Some(delay) = self.delay {
        tokio::time::sleep(delay).await;
      }
      let index = self.calls.len();
      self.calls.push(call);
      match self.fail_at.remove(&index) {
        Some(error) => Err(error),
        None => Ok(()),
      }
    }
  }

  #[async_trait]
  impl AutomationDriver for MockDriver {
    async fn navigate(&mut self, url: &str, _wait_until: WaitUntil) -> Result<(), DriverError> {
      self.record(Call::Navigate(url.to_string())).await?;
      self.url = url.to_string();
      Ok(())
    }

    async fn click(&mut self, target: &TargetSpec) -> Result<(), DriverError> {
      self.record(Call::Click(target.describe())).await
    }

    async fn type_text(
      &mut self,
      target: &TargetSpec,
      text: &str,
      clear_first: bool,
      humanize: bool,
    ) -> Result<(), DriverError> {
      self
        .record(Call::Type {
          target: target.describe(),
          text: text.to_string(),
          clear_first,
          humanize,
        })
        .await
    }

    async fn wait_for(
      &mut self,
      condition: &WaitCondition,
      _timeout_ms: u64,
    ) -> Result<(), DriverError> {
      let what = condition
        .text
        .clone()
        .or_else(|| condition.selector.clone())
        .unwrap_or_default();
      self.record(Call::WaitFor(what)).await
    }

    async fn current_url(&mut self) -> Result<String, DriverError> {
      Ok(self.url.clone())
    }

    async fn element_exists(&mut self, target: &TargetSpec) -> Result<bool, DriverError> {
      let what = target.describe();
      self.record(Call::Probe(what.clone())).await?;
      Ok(self.present.contains(&what))
    }

    async fn text_present(&mut self, text: &str) -> Result<bool, DriverError> {
      self.record(Call::Probe(text.to_string())).await?;
      Ok(self.present.contains(text))
    }

    async fn press_key(&mut self, key: &str, modifiers: &[KeyModifier]) -> Result<(), DriverError> {
      let mut chord: Vec<&str> = modifiers.iter().map(|m| m.name()).collect();
      chord.push(key);
      self.record(Call::Key(chord.join("+"))).await
    }

    async fn scroll(&mut self, direction: ScrollDirection, pages: f64) -> Result<(), DriverError> {
      self
        .record(Call::Scroll(format!("{} {pages}", direction.name())))
        .await
    }

    async fn hold(&mut self, target: &TargetSpec, duration_ms: u64) -> Result<(), DriverError> {
      self
        .record(Call::Hold(target.describe(), duration_ms))
        .await
    }

    async fn screenshot(&mut self, full_page: bool) -> Result<Vec<u8>, DriverError> {
      self.record(Call::Screenshot(full_page)).await?;
      Ok(vec![0xFF, 0xD8, 0xFF])
    }

    async fn extract(
      &mut self,
      target: Option<&TargetSpec>,
      source: ExtractSource,
      attribute: Option<&str>,
    ) -> Result<String, DriverError> {
      let key = format!(
        "{}/{}",
        target.map_or_else(|| "page".to_string(), TargetSpec::describe),
        attribute.map_or_else(|| format!("{source:?}").to_lowercase(), str::to_string)
      );
      self.record(Call::Extract(key.clone())).await?;
      self
        .page_values
        .get(&key)
        .cloned()
        .ok_or_else(|| DriverError::NotFound(key))
    }
  }
}
