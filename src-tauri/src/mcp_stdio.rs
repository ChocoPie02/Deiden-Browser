//! The stdio side of the local MCP endpoint, for clients that only start a
//! command and talk JSON-RPC over its stdin and stdout. `deiden-mcp` reads one
//! message per line, posts it to `/mcp` on the REST API port with the API
//! token, and writes the answer as one line. The session id the server hands
//! out on `initialize` rides along on every later post.
//!
//! Configured by `--url`/`--token` or `DEIDEN_MCP_URL`/`DEIDEN_API_TOKEN`.
//! Nothing but answers goes to stdout; diagnostics go to stderr.

use serde_json::{json, Value};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};

pub const DEFAULT_URL: &str = "http://127.0.0.1:10108/mcp";
pub const URL_ENV: &str = "DEIDEN_MCP_URL";
pub const TOKEN_ENV: &str = "DEIDEN_API_TOKEN";

/// JSON-RPC "server error" range, for failures of the hop to the app.
const UNREACHABLE: i64 = -32000;
const UNAUTHORIZED: i64 = -32001;
const SESSION_EXPIRED: i64 = -32002;
const RATE_LIMITED: i64 = -32003;
const INVALID_REQUEST: i64 = -32600;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ShimConfig {
  pub url: String,
  pub token: String,
}

impl ShimConfig {
  /// From the command line first, then the environment. `None` without a
  /// token: the endpoint refuses every request without one.
  pub fn from_args(args: &[String], env: impl Fn(&str) -> Option<String>) -> Option<Self> {
    let flag = |name: &str| {
      args.iter().enumerate().find_map(|(i, arg)| {
        arg
          .strip_prefix(&format!("{name}="))
          .map(str::to_string)
          .or_else(|| (arg == name).then(|| args.get(i + 1).cloned()).flatten())
      })
    };
    let url = flag("--url")
      .or_else(|| env(URL_ENV))
      .filter(|url| !url.trim().is_empty())
      .unwrap_or_else(|| DEFAULT_URL.to_string());
    let token = flag("--token")
      .or_else(|| env(TOKEN_ENV))
      .filter(|token| !token.trim().is_empty())?;
    Some(Self { url, token })
  }
}

/// The id of a JSON-RPC request, or `None` for a notification or a line that
/// is not JSON-RPC at all. Only a request gets an answer.
fn request_id(message: &Value) -> Option<Value> {
  message
    .get("method")
    .and(message.get("id"))
    .filter(|id| !id.is_null())
    .cloned()
}

fn error_reply(id: Value, code: i64, message: &str) -> String {
  json!({ "jsonrpc": "2.0", "id": id, "error": { "code": code, "message": message } }).to_string()
}

/// One hop: the line to post, and the session it belongs to. Returns the line
/// to write back, if any.
pub async fn forward(
  client: &reqwest::Client,
  config: &ShimConfig,
  session: &mut Option<String>,
  line: &str,
) -> Option<String> {
  let message: Value = match serde_json::from_str(line) {
    Ok(message) => message,
    Err(_) => return Some(error_reply(Value::Null, INVALID_REQUEST, "not JSON")),
  };
  let id = request_id(&message);
  let mut request = client
    .post(&config.url)
    .header("Content-Type", "application/json")
    .header("Accept", "application/json, text/event-stream")
    .bearer_auth(&config.token)
    .body(line.to_string());
  if let Some(session) = session.as_deref() {
    request = request.header("mcp-session-id", session);
  }
  let response = match request.send().await {
    Ok(response) => response,
    Err(e) => {
      eprintln!("deiden-mcp: endpoint unreachable err=\"{e}\"");
      return id.map(|id| {
        error_reply(
          id,
          UNREACHABLE,
          "Deiden Browser is not reachable. Open the app and turn on the local API.",
        )
      });
    }
  };
  let status = response.status();
  if let Some(new_session) = response
    .headers()
    .get("mcp-session-id")
    .and_then(|value| value.to_str().ok())
  {
    *session = Some(new_session.to_string());
  }
  match status.as_u16() {
    200 => {
      let body = response.text().await.ok()?;
      // One line per message: the server answers with compact JSON already,
      // but a pretty-printed body would break line framing.
      match serde_json::from_str::<Value>(&body) {
        Ok(value) => Some(value.to_string()),
        Err(_) => id.map(|id| error_reply(id, UNREACHABLE, "the app answered with no JSON")),
      }
    }
    202 | 204 => None,
    401 | 403 => id.map(|id| error_reply(id, UNAUTHORIZED, "the API token was refused")),
    404 => {
      *session = None;
      id.map(|id| {
        error_reply(
          id,
          SESSION_EXPIRED,
          "the session ended (the app restarted); initialize again",
        )
      })
    }
    429 => id.map(|id| error_reply(id, RATE_LIMITED, "too many requests; try again shortly")),
    code => id.map(|id| error_reply(id, UNREACHABLE, &format!("the app answered HTTP {code}"))),
  }
}

/// Reads stdin until it closes. Returns the process exit code.
pub async fn run(config: ShimConfig) -> i32 {
  let client = match reqwest::Client::builder().no_proxy().build() {
    Ok(client) => client,
    Err(e) => {
      eprintln!("deiden-mcp: http client failed err=\"{e}\"");
      return 1;
    }
  };
  let mut lines = BufReader::new(tokio::io::stdin()).lines();
  let mut stdout = tokio::io::stdout();
  let mut session = None;
  loop {
    let line = match lines.next_line().await {
      Ok(Some(line)) => line,
      Ok(None) => break,
      Err(e) => {
        eprintln!("deiden-mcp: stdin read failed err=\"{e}\"");
        return 1;
      }
    };
    if line.trim().is_empty() {
      continue;
    }
    if let Some(reply) = forward(&client, &config, &mut session, line.trim()).await {
      if stdout.write_all(reply.as_bytes()).await.is_err()
        || stdout.write_all(b"\n").await.is_err()
        || stdout.flush().await.is_err()
      {
        return 1;
      }
    }
  }
  if let Some(session) = session {
    let _ = client
      .delete(&config.url)
      .bearer_auth(&config.token)
      .header("mcp-session-id", session)
      .send()
      .await;
  }
  0
}

#[cfg(test)]
mod tests {
  use super::*;
  use axum::http::{HeaderMap, StatusCode};
  use axum::response::IntoResponse;

  fn args(list: &[&str]) -> Vec<String> {
    list.iter().map(|s| s.to_string()).collect()
  }

  #[test]
  fn config_comes_from_flags_then_the_environment() {
    let env = |name: &str| match name {
      URL_ENV => Some("http://127.0.0.1:9/mcp".to_string()),
      TOKEN_ENV => Some("env_token".to_string()),
      _ => None,
    };
    assert_eq!(
      ShimConfig::from_args(&args(&["--token", "flag_token"]), env),
      Some(ShimConfig {
        url: "http://127.0.0.1:9/mcp".into(),
        token: "flag_token".into()
      })
    );
    assert_eq!(
      ShimConfig::from_args(&args(&["--url=http://localhost:1/mcp"]), env)
        .unwrap()
        .url,
      "http://localhost:1/mcp"
    );
    let none = |_: &str| None;
    assert_eq!(ShimConfig::from_args(&[], none), None);
    assert_eq!(
      ShimConfig::from_args(&args(&["--token=t"]), none)
        .unwrap()
        .url,
      DEFAULT_URL
    );
  }

  #[test]
  fn only_requests_are_answered() {
    assert_eq!(
      request_id(&json!({ "jsonrpc": "2.0", "id": 7, "method": "tools/list" })),
      Some(json!(7))
    );
    assert_eq!(
      request_id(&json!({ "jsonrpc": "2.0", "method": "notifications/initialized" })),
      None
    );
    assert_eq!(
      request_id(&json!({ "jsonrpc": "2.0", "id": 7, "result": {} })),
      None
    );
  }

  async fn fake_endpoint(headers: HeaderMap, body: String) -> axum::response::Response {
    if headers.get("authorization").and_then(|v| v.to_str().ok()) != Some("Bearer good") {
      return StatusCode::UNAUTHORIZED.into_response();
    }
    let message: Value = serde_json::from_str(&body).unwrap();
    let session = headers
      .get("mcp-session-id")
      .and_then(|v| v.to_str().ok())
      .map(str::to_string);
    match message["method"].as_str() {
      Some("initialize") => (
        [("mcp-session-id", "s1")],
        axum::Json(json!({ "jsonrpc": "2.0", "id": message["id"], "result": {} })),
      )
        .into_response(),
      Some("notifications/initialized") => StatusCode::ACCEPTED.into_response(),
      _ if session.as_deref() != Some("s1") => StatusCode::NOT_FOUND.into_response(),
      _ => axum::Json(
        json!({ "jsonrpc": "2.0", "id": message["id"], "result": { "session": session } }),
      )
      .into_response(),
    }
  }

  #[tokio::test]
  async fn a_session_is_carried_and_failures_become_json_rpc_errors() {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let app = axum::Router::new().route("/mcp", axum::routing::post(fake_endpoint));
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    let client = reqwest::Client::builder().no_proxy().build().unwrap();
    let config = ShimConfig {
      url: format!("http://127.0.0.1:{port}/mcp"),
      token: "good".into(),
    };
    let mut session = None;

    let init = forward(
      &client,
      &config,
      &mut session,
      r#"{"jsonrpc":"2.0","id":1,"method":"initialize"}"#,
    )
    .await;
    assert!(init.unwrap().contains("\"result\""));
    assert_eq!(session.as_deref(), Some("s1"));

    let note = forward(
      &client,
      &config,
      &mut session,
      r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#,
    )
    .await;
    assert_eq!(note, None);

    let list: Value = serde_json::from_str(
      &forward(
        &client,
        &config,
        &mut session,
        r#"{"jsonrpc":"2.0","id":2,"method":"tools/list"}"#,
      )
      .await
      .unwrap(),
    )
    .unwrap();
    assert_eq!(list["result"]["session"], "s1");

    session = Some("stale".into());
    let expired: Value = serde_json::from_str(
      &forward(
        &client,
        &config,
        &mut session,
        r#"{"jsonrpc":"2.0","id":3,"method":"tools/list"}"#,
      )
      .await
      .unwrap(),
    )
    .unwrap();
    assert_eq!(expired["error"]["code"], SESSION_EXPIRED);
    assert_eq!(session, None);

    let refused = ShimConfig {
      token: "bad".into(),
      ..config.clone()
    };
    let denied: Value = serde_json::from_str(
      &forward(
        &client,
        &refused,
        &mut None,
        r#"{"jsonrpc":"2.0","id":4,"method":"tools/list"}"#,
      )
      .await
      .unwrap(),
    )
    .unwrap();
    assert_eq!(denied["error"]["code"], UNAUTHORIZED);
    assert_eq!(denied["id"], 4);

    let garbage: Value =
      serde_json::from_str(&forward(&client, &config, &mut None, "nope").await.unwrap()).unwrap();
    assert_eq!(garbage["error"]["code"], INVALID_REQUEST);
  }

  #[tokio::test]
  async fn an_app_that_is_not_running_is_an_error_for_requests_only() {
    let closed = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = closed.local_addr().unwrap().port();
    drop(closed);
    let client = reqwest::Client::builder().no_proxy().build().unwrap();
    let config = ShimConfig {
      url: format!("http://127.0.0.1:{port}/mcp"),
      token: "t".into(),
    };
    let reply: Value = serde_json::from_str(
      &forward(
        &client,
        &config,
        &mut None,
        r#"{"jsonrpc":"2.0","id":"a","method":"ping"}"#,
      )
      .await
      .unwrap(),
    )
    .unwrap();
    assert_eq!(reply["error"]["code"], UNREACHABLE);
    assert_eq!(reply["id"], "a");
    assert_eq!(
      forward(
        &client,
        &config,
        &mut None,
        r#"{"jsonrpc":"2.0","method":"notifications/x"}"#
      )
      .await,
      None
    );
  }
}
