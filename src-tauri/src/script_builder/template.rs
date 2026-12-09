//! `{{namespace.key}}` tokens in node text, resolved right before a node runs.
//!
//! - `{{profile.id}}`, `{{profile.name}}`
//! - `{{vars.<name>}}`: values the run was started with
//! - `{{secrets.<name>}}`: the profile's sealed secrets (`profile_secrets`)
//! - `{{totp.<label>}}`: the current code of the profile's 2FA key with that
//!   label (`profile_totp`)
//! - `{{row.<column>}}`: the dataset row a batch bound to the profile
//!
//! Every secret and code handed out is registered with the run's
//! `RunRedactor`. A token that cannot be resolved is an error that names the
//! token, never a value.

use super::executor::TemplateResolver;
use super::redactor::RunRedactor;
use std::collections::BTreeMap;
use std::sync::Arc;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Token {
  pub namespace: String,
  pub key: String,
}

/// The tokens in `text`, in order, or why the text is malformed.
pub fn tokens(text: &str) -> Result<Vec<Token>, String> {
  let mut found = Vec::new();
  let mut rest = text;
  while let Some(start) = rest.find("{{") {
    let after = &rest[start + 2..];
    let end = after
      .find("}}")
      .ok_or_else(|| "a {{ is never closed".to_string())?;
    let inner = after[..end].trim();
    let (namespace, key) = inner
      .split_once('.')
      .filter(|(ns, key)| !ns.is_empty() && !key.is_empty())
      .ok_or_else(|| format!("{{{{{inner}}}}} is not namespace.key"))?;
    found.push(Token {
      namespace: namespace.to_string(),
      key: key.to_string(),
    });
    rest = &after[end + 2..];
  }
  Ok(found)
}

pub const NAMESPACES: &[&str] = &["profile", "vars", "secrets", "totp", "row"];

pub struct ProfileTemplate {
  profile: BTreeMap<String, String>,
  vars: BTreeMap<String, String>,
  secrets: BTreeMap<String, String>,
  totp: Vec<(String, crate::totp::TotpKey)>,
  /// The dataset row a batch bound to this profile.
  row: BTreeMap<String, String>,
  redactor: Arc<RunRedactor>,
}

impl ProfileTemplate {
  pub fn new(
    profile: BTreeMap<String, String>,
    vars: BTreeMap<String, String>,
    secrets: BTreeMap<String, String>,
    totp: Vec<(String, crate::totp::TotpKey)>,
    redactor: Arc<RunRedactor>,
  ) -> Self {
    Self {
      profile,
      vars,
      secrets,
      totp,
      row: BTreeMap::new(),
      redactor,
    }
  }

  /// Bind a dataset row for `{{row.<column>}}`. A dataset often carries
  /// logins and passwords, so every value of four characters or more is
  /// masked like a secret.
  pub fn with_row(mut self, row: BTreeMap<String, String>) -> Self {
    for value in row.values().filter(|value| value.chars().count() >= 4) {
      self.redactor.register(value);
    }
    self.row = row;
    self
  }

  /// Everything a run of `profile` may use, read from this device.
  pub fn load(
    profile: &crate::profile::BrowserProfile,
    vars: BTreeMap<String, String>,
    redactor: Arc<RunRedactor>,
  ) -> Result<Self, String> {
    let id = profile.id.to_string();
    let fields = BTreeMap::from([
      ("id".to_string(), id.clone()),
      ("name".to_string(), profile.name.clone()),
    ]);
    Ok(Self::new(
      fields,
      vars,
      crate::profile_secrets::values(&id)?,
      crate::profile_totp::keys(&id)?,
      redactor,
    ))
  }

  fn value_of(&self, token: &Token) -> Result<String, String> {
    let missing = || {
      format!(
        "{{{{{}.{}}}}} is not set for this profile",
        token.namespace, token.key
      )
    };
    match token.namespace.as_str() {
      "profile" => self.profile.get(&token.key).cloned().ok_or_else(missing),
      "vars" => self.vars.get(&token.key).cloned().ok_or_else(missing),
      "row" => self.row.get(&token.key).cloned().ok_or_else(missing),
      "secrets" => {
        let value = self.secrets.get(&token.key).cloned().ok_or_else(missing)?;
        self.redactor.register(&value);
        Ok(value)
      }
      "totp" => {
        let (_, key) = self
          .totp
          .iter()
          .find(|(label, _)| label.eq_ignore_ascii_case(&token.key))
          .ok_or_else(missing)?;
        let code = key.code_now().code;
        self.redactor.register(&code);
        Ok(code)
      }
      other => Err(format!("unknown template namespace {other:?}")),
    }
  }
}

impl TemplateResolver for ProfileTemplate {
  fn resolve(&self, text: &str) -> Result<String, String> {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(start) = rest.find("{{") {
      out.push_str(&rest[..start]);
      let after = &rest[start + 2..];
      let end = after
        .find("}}")
        .ok_or_else(|| "a {{ is never closed".to_string())?;
      let token = tokens(&rest[start..start + 2 + end + 2])?
        .into_iter()
        .next()
        .ok_or_else(|| "empty token".to_string())?;
      out.push_str(&self.value_of(&token)?);
      rest = &after[end + 2..];
    }
    out.push_str(rest);
    Ok(out)
  }

  fn redact(&self, text: &str) -> String {
    self.redactor.redact(text)
  }

  fn hide(&self, value: &str) {
    self.redactor.register(value);
  }
}

#[cfg(test)]
mod tests {
  use super::*;

  fn template(redactor: Arc<RunRedactor>) -> ProfileTemplate {
    ProfileTemplate::new(
      BTreeMap::from([("name".into(), "Shop A".into())]),
      BTreeMap::from([("email".into(), "a@example.com".into())]),
      BTreeMap::from([("password".into(), "hunter2".into())]),
      vec![(
        "Shop".into(),
        crate::totp::TotpKey::parse("JBSWY3DPEHPK3PXP").unwrap(),
      )],
      redactor,
    )
  }

  #[test]
  fn tokens_are_parsed_with_their_namespace() {
    assert_eq!(
      tokens("hi {{ vars.email }} and {{secrets.pw}}").unwrap(),
      vec![
        Token {
          namespace: "vars".into(),
          key: "email".into()
        },
        Token {
          namespace: "secrets".into(),
          key: "pw".into()
        },
      ]
    );
    assert!(tokens("open {{vars.x").is_err());
    assert!(tokens("{{nodot}}").is_err());
    assert!(tokens("plain text").unwrap().is_empty());
  }

  #[test]
  fn every_namespace_resolves_and_secrets_are_registered() {
    let redactor = Arc::new(RunRedactor::new());
    let template = template(redactor.clone());
    assert_eq!(
      template
        .resolve("{{profile.name}}: {{vars.email}} / {{secrets.password}}")
        .unwrap(),
      "Shop A: a@example.com / hunter2"
    );
    let code = template.resolve("{{totp.shop}}").unwrap();
    assert_eq!(code.len(), 6);
    assert_eq!(redactor.redact("typed hunter2"), "typed [redacted]");
    assert_eq!(redactor.redact(&format!("code {code}")), "code [redacted]");
    assert_eq!(
      redactor.redact("a@example.com"),
      "a@example.com",
      "plain variables are not secrets"
    );
  }

  #[test]
  fn a_missing_token_is_named_without_a_value() {
    let template = template(Arc::new(RunRedactor::new()));
    let error = template.resolve("{{secrets.missing}}").unwrap_err();
    assert!(error.contains("secrets.missing"), "{error}");
    assert!(!error.contains("hunter2"));
    assert!(template
      .resolve("{{other.x}}")
      .unwrap_err()
      .contains("namespace"));
  }
}
