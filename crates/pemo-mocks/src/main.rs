use pemo_mocks::{serve_forever, DEFAULT_FIXTURE_TOKEN};
use std::env;

fn main() {
    let addr = env::var("PEMO_MOCK_ADDR").unwrap_or_else(|_| "0.0.0.0:8080".to_string());
    let token =
        env::var("PEMO_FIXTURE_TOKEN").unwrap_or_else(|_| DEFAULT_FIXTURE_TOKEN.to_string());
    eprintln!("pemo-mocks listening on {addr}");
    if let Err(err) = serve_forever(&addr, token) {
        eprintln!("pemo-mocks failed: {err}");
        std::process::exit(1);
    }
}
