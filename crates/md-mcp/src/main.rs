mod config;
mod host;
mod rpc;

use md_bridge::{Event, HOST_ARG, MAX_LINE, line, send};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::io;
use std::process::{Command, Stdio};
use std::time::Duration;
use uuid::Uuid;

#[derive(Debug, Serialize, Deserialize)]
struct Call {
    session: String,
    agent: String,
    tool: String,
    args: Value,
}

fn forward(call: &Call) -> Result<Value, String> {
    let endpoint = md_ipc::default_endpoint_name();
    let body = serde_json::to_string(call).map_err(|e| e.to_string())?;
    for attempt in 0..100 {
        match md_ipc::bridge_call(&endpoint, &body) {
            Ok(Some(reply)) => {
                let value: Value = serde_json::from_str(&reply).map_err(|_| reply)?;
                if let Some(message) = value["error"].as_str() {
                    return Err(message.into());
                }
                return Ok(value);
            }
            Err(e) => {
                return Err(format!(
                    "MDFast IPC failed ({e}). Check editor and bridge versions."
                ));
            }
            Ok(None) if attempt == 0 => {
                let app = std::env::current_exe()
                    .map_err(|e| e.to_string())?
                    .with_file_name(format!("mdfast{}", std::env::consts::EXE_SUFFIX));
                Command::new(app)
                    .stdin(Stdio::null())
                    .stdout(Stdio::null())
                    .stderr(Stdio::null())
                    .spawn()
                    .map_err(|e| format!("Install the bridge beside MDFast: {e}"))?;
            }
            Ok(None) => {}
        }
        std::thread::sleep(Duration::from_millis(80));
    }
    Err("MDFast did not start in time".into())
}

fn main() -> io::Result<()> {
    if std::env::args_os().nth(1).as_deref() == Some("--unregister-managed".as_ref()) {
        return config::unregister();
    }
    let mut input = io::stdin().lock();
    let mut output = io::BufWriter::with_capacity(64 * 1024, io::stdout().lock());
    if std::env::args_os().nth(1).as_deref() == Some(HOST_ARG.as_ref()) {
        let mut state = host::Host::local();
        while let Some(raw) = line(&mut input, MAX_LINE)? {
            let event: Event = serde_json::from_str(&raw)?;
            send(&mut output, &state.handle(event))?;
        }
        return Ok(());
    }

    let mut client = rpc::Client::default();
    while let Some(raw) = line(&mut input, 8 * 1024 * 1024)? {
        let response = match serde_json::from_str(&raw) {
            Ok(request) => client.handle(request, forward),
            Err(_) => Some(
                json!({"jsonrpc":"2.0","id":null,"error":{"code":-32700,"message":"Parse error"}}),
            ),
        };
        if let Some(response) = response {
            send(&mut output, &response)?;
        }
    }
    Ok(())
}
