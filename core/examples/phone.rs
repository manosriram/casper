//! Serves the phone API against the fake CLIs, with its own database, so the Android app can be tried without touching
//! casper's threads: `cargo run -p casper-core --example phone`. Say `edit` to get a permission request. It also prints
//! how to reach casper's MCP server, to ask a phone on Device Bridge what an agent would.

use casper_core::phone::{PORT, Server, tailscale_ip};
use casper_core::store::Store;
use casper_core::threads::Manager;
use std::net::SocketAddr;
use std::path::Path;

#[tokio::main]
async fn main() {
    let dir = std::env::temp_dir().join("casper-phone-example");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("a.txt"), "hello\n").unwrap();
    let bin = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/bin");
    let path = format!("{}:{}", bin.display(), std::env::var("PATH").unwrap());
    let m = Manager::new(Store::open(&dir.join("example.db")).unwrap(), Some(path), Box::new(|_| {}));
    let ip = tailscale_ip().expect("Tailscale isn't connected");
    let server = Server::start_on(m.clone(), SocketAddr::new(ip.into(), PORT), "TEST-TEST-TEST".into()).await.unwrap();
    println!("Pair with {} and the code TEST-TEST-TEST. Threads start in {}.", server.addr.ip(), dir.display());
    let mcp = m.start_mcp().await.unwrap();
    let access = mcp.grant(0);
    println!("MCP: {} with Authorization: Bearer {}", mcp.url(), access.token);
    std::future::pending::<()>().await;
}
