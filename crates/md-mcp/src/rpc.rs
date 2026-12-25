use super::*;

fn tools() -> &'static [Value] {
    static TOOLS: std::sync::LazyLock<Vec<Value>> = std::sync::LazyLock::new(build_tools);
    &TOOLS
}

fn build_tools() -> Vec<Value> {
    let mut tools = vec![];
    let mut add = |name: &str, description: &str, required: &[&str], properties: Value| {
        tools.push(json!({"name":format!("mdfast_{name}"),"description":description,
            "inputSchema":{"type":"object","properties":properties,"required":required,"additionalProperties":false}}));
    };
    let string = json!({"type":"string","maxLength":160});
    let content = json!({"type":"string","maxLength":md_bridge::MAX_DOCUMENT});
    let common = json!({"document_id":string});
    add(
        "open_file",
        "Open an absolute local .md or .markdown path in MDFast. Opening gives no read permission.",
        &["path"],
        json!({"path":{"type":"string","maxLength":4096},"kind":string,"project":string}),
    );
    add(
        "open_markdown",
        "Open Markdown in an editable scratch tab. Reuse its document_id for later requests.",
        &["title", "content"],
        json!({"title":string,"content":content,"kind":string,"project":string}),
    );
    add(
        "focus_document",
        "Select a document from this session.",
        &["document_id"],
        common.clone(),
    );
    add(
        "detach_document",
        "Revoke this session's access without closing the tab.",
        &["document_id"],
        common.clone(),
    );
    add(
        "list_documents",
        "List documents opened by this session.",
        &[],
        json!({}),
    );
    add(
        "get_capabilities",
        "Check supported operations.",
        &[],
        json!({}),
    );
    for (name, description) in [
        (
            "request_review",
            "Ask for review. Wait for explicit approval of the current revision before proceeding.",
        ),
        (
            "get_review_status",
            "Read this document's current review decision.",
        ),
        (
            "get_comments",
            "Read comments and selected quotes submitted by the reviewer.",
        ),
        (
            "get_document",
            "Read only the snapshot explicitly shared by the reviewer.",
        ),
        (
            "get_changes",
            "Compare the last two explicitly shared snapshots.",
        ),
    ] {
        add(name, description, &["document_id"], common.clone());
    }
    add(
        "resolve_comment",
        "Mark one submitted comment as addressed.",
        &["document_id", "comment_id"],
        json!({"document_id":string,"comment_id":string}),
    );
    add(
        "update_document",
        "Propose revised Markdown against the latest revision. The user decides whether to apply it.",
        &["document_id", "revision", "content"],
        json!({"document_id":string,"revision":{"type":"integer"},"content":content}),
    );
    tools
}

#[derive(Default)]
pub(super) struct Client {
    identity: Option<(String, String)>,
}

impl Client {
    pub fn handle(
        &mut self,
        req: Value,
        run: impl FnOnce(&Call) -> Result<Value, String>,
    ) -> Option<Value> {
        let id = &req["id"];
        let error = |code: i32, message: &str| {
            Some(json!({"jsonrpc":"2.0","id":id,"error":{"code":code,"message":message}}))
        };
        if req["jsonrpc"] != "2.0" || !req["method"].is_string() {
            return error(-32600, "Invalid request");
        }
        req.get("id")?;
        let params = &req["params"];
        let result = match req["method"].as_str()? {
            "initialize" if self.identity.is_none() => {
                let version = params["protocolVersion"]
                    .as_str()
                    .filter(|v| matches!(*v, "2024-11-05" | "2025-03-26" | "2025-06-18"))
                    .unwrap_or("2025-11-25");
                let agent = params["clientInfo"]["name"]
                    .as_str()
                    .unwrap_or("MCP")
                    .chars()
                    .filter(|c| !c.is_control())
                    .take(48)
                    .collect();
                self.identity = Some((Uuid::new_v4().to_string(), agent));
                json!({"protocolVersion":version,"capabilities":{"tools":{}},"serverInfo":{"name":"mdfast","version":env!("CARGO_PKG_VERSION")},"instructions":config::Preferences::load().instructions()})
            }
            "ping" => json!({}),
            _ if self.identity.is_none() => return error(-32002, "Initialize first"),
            "tools/list" => json!({"tools":tools()}),
            "tools/call" => {
                let name = params["name"].as_str().unwrap_or_default();
                let Some(tool) = tools().iter().find(|t| t["name"] == name) else {
                    return error(-32602, "Unknown tool");
                };
                let args = params
                    .get("arguments")
                    .cloned()
                    .unwrap_or_else(|| json!({}));
                let schema = &tool["inputSchema"];
                if !args.is_object()
                    || schema["required"]
                        .as_array()?
                        .iter()
                        .any(|k| args[k.as_str().unwrap()].is_null())
                    || args.as_object()?.iter().any(|(k, v)| {
                        let prop = &schema["properties"][k];
                        match prop["type"].as_str() {
                            Some("string") => v.as_str().is_none_or(|s| {
                                s.len() as u64 > prop["maxLength"].as_u64().unwrap_or(0)
                            }),
                            Some("integer") => !v.is_u64(),
                            _ => true,
                        }
                    })
                {
                    return error(-32602, "Invalid arguments");
                }
                let (session, agent) = self.identity.clone()?;
                let outcome = if name == "mdfast_get_capabilities" {
                    Ok(
                        json!({"tools":tools().iter().map(|t|&t["name"]).collect::<Vec<_>>(),"maxBytes":md_bridge::MAX_DOCUMENT}),
                    )
                } else {
                    run(&Call {
                        session,
                        agent,
                        tool: name.into(),
                        args,
                    })
                };
                let failed = outcome.is_err();
                let message = match outcome {
                    Ok(v) => v.to_string(),
                    Err(e) => e,
                };
                json!({"content":[{"type":"text","text":message}],"isError":failed})
            }
            _ => return error(-32601, "Unknown method"),
        };
        Some(json!({"jsonrpc":"2.0","id":id,"result":result}))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn handshake_then_validate_calls_and_ignore_notifications() {
        let mut client = Client::default();
        let mut invoke = |method: &str, params: Value| {
            client
                .handle(
                    json!({"jsonrpc":"2.0","id":1,"method":method,"params":params}),
                    |_| panic!("unexpected launch"),
                )
                .unwrap()
        };
        assert_eq!(invoke("tools/list", json!({}))["error"]["code"], -32002);
        assert_eq!(
            invoke("initialize", json!({"protocolVersion":"2025-03-26"}))["result"]["protocolVersion"],
            "2025-03-26"
        );
        assert!(
            invoke("tools/list", json!({}))["result"]["tools"]
                .as_array()
                .unwrap()
                .len()
                >= 6
        );
        for args in [
            json!({}),
            json!({"path":3}),
            json!({"path":"x.md","session":"y"}),
        ] {
            assert_eq!(
                invoke(
                    "tools/call",
                    json!({"name":"mdfast_open_file","arguments":args})
                )["error"]["code"],
                -32602
            );
        }
        assert!(
            client
                .handle(
                    json!({"jsonrpc":"2.0","method":"notifications/initialized"}),
                    |_| unreachable!()
                )
                .is_none()
        );
    }
}
