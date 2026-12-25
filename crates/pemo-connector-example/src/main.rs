use std::thread;
use std::time::Duration;

fn main() {
    match pemo_connector_example::run_from_env() {
        Ok(handle) => {
            eprintln!(
                "connector-gitlab listening on {} (db {})",
                handle.addr, handle.db_url
            );
            loop {
                thread::sleep(Duration::from_secs(3600));
            }
        }
        Err(err) => {
            eprintln!("connector-gitlab failed: {}", err.to_json());
            std::process::exit(1);
        }
    }
}
