//! `deiden-mcp`: stdio bridge to Deiden Browser's local MCP endpoint.
//! See `donutbrowser_lib::mcp_stdio`.

use donutbrowser_lib::mcp_stdio::{run, ShimConfig, TOKEN_ENV, URL_ENV};

#[tokio::main(flavor = "current_thread")]
async fn main() {
  let args: Vec<String> = std::env::args().skip(1).collect();
  if args.iter().any(|arg| arg == "--help" || arg == "-h") {
    println!(
      "deiden-mcp [--url URL] [--token TOKEN]\n\nBridges MCP over stdio to Deiden Browser's local /mcp endpoint.\nDefaults: {URL_ENV} or {}, token from {TOKEN_ENV}.",
      donutbrowser_lib::mcp_stdio::DEFAULT_URL
    );
    return;
  }
  let Some(config) = ShimConfig::from_args(&args, |name| std::env::var(name).ok()) else {
    eprintln!("deiden-mcp: no API token; pass --token or set {TOKEN_ENV}");
    std::process::exit(2);
  };
  std::process::exit(run(config).await);
}
