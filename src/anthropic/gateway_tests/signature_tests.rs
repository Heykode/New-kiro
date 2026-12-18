use super::*;
use serde_json::Value;

async fn signed_tool(config: Value) -> Fixture {
    let mut f =
        fixture_with_config(Mode::SignedTool, serde_json::from_value(config).unwrap()).await;
    f.state.extract_thinking = true;
    f
}

fn first_request(stream: bool, display: &str) -> Value {
    json!({
        "model":"claude-sonnet-4-5", "max_tokens":2048, "stream":stream,
        "thinking":{"type":"enabled","budget_tokens":1024,"display":display},
        "messages":[{"role":"user","content":"choose a tool"}],
        "tools":[{"name":"run","input_schema":{"type":"object"}}]
    })
}

async fn send(f: &Fixture, cc: bool, key: KeyContext, req: Value) -> String {
    let state = axum::extract::State(f.state.clone());
    let body = Json(serde_json::from_value(req).unwrap());
    let resp = if cc {
        post_messages_cc(state, Extension(key), body).await
    } else {
        post_messages(state, Extension(key), body).await
    };
    assert_eq!(resp.status(), StatusCode::OK);
    body_string(resp).await
}

fn stream_block(body: &str) -> Value {
    let events = parse_sse(body);
    let signatures: Vec<_> = events
        .iter()
        .enumerate()
        .filter(|(_, (_, e))| e["delta"]["type"] == "signature_delta")
        .collect();
    assert_eq!(signatures.len(), 1, "{body}");
    let (pos, (_, event)) = signatures[0];
    assert_eq!(events[pos + 1].0, "content_block_stop");
    assert_eq!(events[pos + 1].1["index"], event["index"]);
    assert!(
        events
            .iter()
            .any(|(_, e)| e["content_block"]["id"] == "call_1")
    );
    let text: String = events
        .iter()
        .filter_map(|(_, e)| e["delta"]["thinking"].as_str())
        .collect();
    json!({"type":"thinking","thinking":text,"signature":event["delta"]["signature"]})
}

fn continuation(block: Value) -> Value {
    let mut req = first_request(false, "summarized");
    req["messages"].as_array_mut().unwrap().extend([
        json!({"role":"assistant","content":[block,
            {"type":"tool_use","name":"run","id":"call_1","input":{"command":"hello"}}]}),
        json!({"role":"user","content":[{"type":"tool_result","tool_use_id":"call_1","content":"ok"}]}),
    ]);
    req
}

#[tokio::test]
async fn gateway_signature_roundtrips_only_the_original_signed_tool_turn() {
    for cc in [false, true] {
        let f = signed_tool(json!({"gatewayStreamSignatures":true})).await;
        let body = send(&f, cc, key(), first_request(true, "summarized")).await;
        assert!(!body.contains("native-"));
        let block = stream_block(&body);
        assert_eq!(block["thinking"], "检查 tool\n");
        assert!(
            block["signature"]
                .as_str()
                .unwrap()
                .starts_with("new-kiro:gateway:v2:")
        );
        let mut req = continuation(block.clone());
        req["stream"] = json!(cc);
        let reply = send(&f, cc, key(), req.clone()).await;
        assert!(reply.contains("done"));
        let history = f.bodies.lock()[1]["conversationState"]["history"].clone();
        let assistant = &history.as_array().unwrap().last().unwrap()["assistantResponseMessage"];
        assert_eq!(
            assistant["reasoningContent"]["reasoningText"],
            json!({"text":"检查 tool\n","signature":"native-tail"})
        );
        assert_eq!(assistant["toolUses"][0]["toolUseId"], "call_1");
        assert!(!history.to_string().contains("new-kiro:"));

        let mut changed = req.clone();
        changed["messages"][1]["content"][0]["thinking"] = json!("edited");
        let mut other_session = req.clone();
        other_session["messages"][0]["content"] = json!("new conversation");
        let mut other_model = req.clone();
        other_model["model"] = json!("claude-opus-4-6");
        let mut multiple = req.clone();
        multiple["messages"][1]["content"]
            .as_array_mut()
            .unwrap()
            .insert(0, block);
        let mut damaged = req.clone();
        damaged["messages"][1]["content"][0]["signature"] = json!("new-kiro:gateway:v2:AA");
        for rejected in [changed, other_session, other_model, multiple, damaged] {
            send(&f, cc, key(), rejected).await;
        }
        send(&f, cc, KeyContext { key_id: 7, ..key() }, req).await;
        let bodies = f.bodies.lock();
        for rejected in &bodies[2..] {
            let history = &rejected["conversationState"]["history"];
            assert!(!history.to_string().contains("reasoningContent"));
            assert!(!history.to_string().contains("new-kiro:"));
            assert!(history.to_string().contains("call_1"));
        }
    }
}

#[tokio::test]
async fn default_stream_and_opted_in_json_preserve_native_signature() {
    for cc in [false, true] {
        let f = signed_tool(json!({})).await;
        let body = send(&f, cc, key(), first_request(true, "summarized")).await;
        assert_eq!(stream_block(&body)["signature"], "native-tail");

        let f = signed_tool(json!({"gatewayStreamSignatures":true})).await;
        let body = send(&f, cc, key(), first_request(false, "summarized")).await;
        let json: Value = serde_json::from_str(&body).unwrap();
        assert_eq!(json["content"][0]["signature"], "native-tail");
    }
}

#[tokio::test]
async fn omitted_stream_does_not_restore_hidden_reasoning() {
    let f = signed_tool(json!({"gatewayStreamSignatures":true})).await;
    let body = send(&f, true, key(), first_request(true, "omitted")).await;
    assert!(!body.contains("检查") && !body.contains("native-"));
    let block = stream_block(&body);
    assert_eq!(block["thinking"], "");
    send(&f, true, key(), continuation(block)).await;
    let history = f.bodies.lock()[1]["conversationState"]["history"].to_string();
    assert!(!history.contains("reasoningContent") && !history.contains("new-kiro:"));
}
