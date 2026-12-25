use md_bridge::{MAX_LINE, line, send};
use serde_json::{Value, json};
use std::io::BufReader;
use std::process::{Command, Stdio};
use std::time::Duration;

#[test]
fn stdio_agent_roundtrip_uses_private_session_identity() {
    let user = format!("mdfasttest{}", std::process::id());
    let server = md_ipc::IpcServer::bind(format!("mdfast-{user}.sock")).unwrap();
    let mut child = Command::new(env!("CARGO_BIN_EXE_mdfast-mcp"))
        .env("USERNAME", &user)
        .env("USER", &user)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut input = child.stdin.take().unwrap();
    let mut output = BufReader::new(child.stdout.take().unwrap());
    send(&mut input,&json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"clientInfo":{"name":"example"}}})).unwrap();
    let init: Value = serde_json::from_str(&line(&mut output, MAX_LINE).unwrap().unwrap()).unwrap();
    assert_eq!(init["result"]["serverInfo"]["name"], "mdfast");
    send(
        &mut input,
        &json!({"jsonrpc":"2.0","method":"notifications/initialized"}),
    )
    .unwrap();
    send(&mut input,&json!({"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"mdfast_open_markdown",
        "arguments":{"title":"Plan.md","content":"# Żółć\n"}}})).unwrap();
    let req = server
        .bridge_receiver()
        .recv_timeout(Duration::from_secs(5))
        .unwrap();
    let call: Value = serde_json::from_str(&req.payload).unwrap();
    assert_eq!(call["agent"], "example");
    assert_eq!(call["args"]["content"], "# Żółć\n");
    assert!(uuid::Uuid::parse_str(call["session"].as_str().unwrap()).is_ok());
    req.reply
        .send(json!({"document_id":"example-id"}).to_string())
        .unwrap();
    let result = line(&mut output, MAX_LINE).unwrap().unwrap();
    assert!(!result.contains(call["session"].as_str().unwrap()));
    assert!(result.contains("example-id"));
    drop(input);
    assert!(child.wait().unwrap().success());
}
