#[tokio::main]
async fn main() {
  std::process::exit(deiden_sync::run().await);
}
