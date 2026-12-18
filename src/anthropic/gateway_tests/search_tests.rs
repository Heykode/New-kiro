use super::super::handlers::{MessagesJson, post_messages_cc_route, post_messages_route};
use super::*;
use axum::extract::State;
use serde_json::Value;

fn search(mixed: bool, stream: bool) -> Value {
    let mut payload = json!({
        "model":"claude-sonnet-4-6", "max_tokens":256, "stream":stream,
        "thinking":{"type":"adaptive","display":"summarized"},
        "messages":[{"role":"user","content":"rust"}],
        "tools":[{"name":"web_search","type":"web_search_20250305",
            "allowed_domains":["EXAMPLE.org"],"blocked_domains":["blocked.example.org"]}]
    });
    if mixed {
        payload["tools"]
            .as_array_mut()
            .unwrap()
            .push(json!({"name":"run","description":"run","input_schema":{"type":"object"}}));
    }
    payload
}

async fn send(f: &Fixture, cc: bool, model_search: bool, payload: Value) -> Response {
    let mut headers = HeaderMap::new();
    if model_search {
        headers.insert("x-web-search-mode", "model".parse().unwrap());
    }
    let payload = MessagesJson(serde_json::from_value(payload).unwrap(), None);
    let state = State(f.state.clone());
    if cc {
        post_messages_cc_route(state, Extension(key()), headers, payload).await
    } else {
        post_messages_route(state, Extension(key()), headers, payload).await
    }
}

#[tokio::test]
async fn search_structured_output_preserves_signed_rounds_and_limits_sources() {
    for cc in [false, true] {
        for mixed in [false, true] {
            for stream in [false, true] {
                let f = fixture(Mode::SearchSigned).await;
                let mut payload = search(mixed, stream);
                payload["output_config"] = json!({"format":{"type":"json_schema",
                    "schema":{"type":"object","required":["ok"],"properties":{"ok":{"type":"boolean"}}}}});
                let response = send(&f, cc, false, payload).await;
                assert_eq!(response.status(), StatusCode::OK);
                let body = body_string(response).await;
                assert!(!body.contains("Forbidden") && !body.contains("Impostor"));
                assert!(body.contains("Reference"), "{body}");
                if stream {
                    let events = parse_sse(&body);
                    let signatures: Vec<_> = events
                        .iter()
                        .filter_map(|(_, v)| v["delta"]["signature"].as_str())
                        .collect();
                    assert_eq!(signatures, ["a-tail", "b-tail"]);
                    assert_eq!(sse_text(&events), r#"{"ok":true}"#);
                    let starts: Vec<_> = events
                        .iter()
                        .filter(|(e, _)| e == "content_block_start")
                        .map(|(_, v)| v["index"].as_i64().unwrap())
                        .collect();
                    assert_eq!(starts, [0, 1, 2, 3, 4]);
                    assert_eq!(events.last().unwrap().0, "message_stop");
                } else {
                    let reply: Value = serde_json::from_str(&body).unwrap();
                    assert_eq!(reply["content"][0]["signature"], "a-tail");
                    assert_eq!(reply["content"][3]["signature"], "b-tail");
                    assert_eq!(reply["content"][4]["text"], r#"{"ok":true}"#);
                    assert_eq!(reply["usage"]["server_tool_use"]["web_search_requests"], 1);
                }
                let wires = f.bodies.lock();
                assert_eq!(wires.len(), 3);
                assert!(wires[0].to_string().contains("Tool calls are allowed"));
                assert!(
                    wires[0]
                        .to_string()
                        .contains("[Structured output requirement]")
                );
                assert_eq!(
                    wires[1]["params"]["arguments"]["query"],
                    "rust site:example.org"
                );
                let next = wires[2].to_string();
                assert!(next.contains("verified evidence"));
                assert!(next.contains("a-tail") && next.contains("initial plan"));
                for forbidden in [
                    "blocked evidence",
                    "Impostor",
                    "allowed_domains",
                    "blocked_domains",
                    "nk1_",
                ] {
                    assert!(!next.contains(forbidden), "{forbidden}");
                }
            }
        }
    }
}

#[tokio::test]
async fn explicit_search_choice_is_satisfied_once_and_keeps_both_signatures() {
    for stream in [true, false] {
        let mut f = fixture(Mode::SearchSigned).await;
        f.state.extract_thinking = true;
        let mut payload = search(true, stream);
        payload["tool_choice"] = json!({
            "type":"tool", "name":"web_search", "disable_parallel_tool_use":true
        });
        let body = body_string(send(&f, true, true, payload).await).await;
        assert!(body.contains("a-tail") && body.contains("b-tail") && body.contains("Answer:"), "{body}");
        let wires = f.bodies.lock();
        assert_eq!(wires.len(), 3);
        for idx in [0, 2] {
            let msg = &wires[idx]["conversationState"]["currentMessage"]["userInputMessage"];
            let tools = msg["userInputMessageContext"]["tools"].as_array().unwrap();
            assert_eq!(tools.len(), 1);
            assert_eq!(tools[0]["toolSpecification"]["name"], "web_search");
            let text = msg["content"].as_str().unwrap();
            assert_eq!(text.contains("Use a declared tool"), idx == 0);
            assert!(text.contains("at most one tool"));
        }
        assert!(wires[2]["conversationState"]["history"].to_string().contains("a-tail"));
    }
}

#[tokio::test]
async fn search_shortcut_and_opt_in_model_respect_hidden_thinking() {
    for use_model in [false, true] {
        let f = fixture(Mode::SearchSigned).await;
        let mut payload = search(false, false);
        payload["thinking"]["display"] = json!("omitted");
        let body = body_string(send(&f, true, use_model, payload).await).await;
        let reply: Value = serde_json::from_str(&body).unwrap();
        assert_eq!(
            f.calls.load(Ordering::Relaxed),
            if use_model { 3 } else { 1 }
        );
        assert!(!body.contains("initial plan") && !body.contains("final plan"));
        assert!(!body.contains("Forbidden") && !body.contains("Impostor"));
        if use_model {
            assert_eq!(
                reply["content"][0],
                json!({"type":"thinking","thinking":"","signature":"a-tail"})
            );
            assert_eq!(reply["content"][3]["signature"], "b-tail");
        } else {
            assert_eq!(reply["content"][0]["type"], "server_tool_use");
            assert_eq!(reply["content"][1]["content"].as_array().unwrap().len(), 1);
        }
    }
}

#[tokio::test]
async fn direct_search_cites_only_listed_sources_without_a_model_call() {
    for cc in [false, true] {
        for stream in [false, true] {
            let f = fixture(Mode::SearchSigned).await;
            let mut payload = search(false, stream);
            if cc {
                payload["messages"][0]["content"] = json!([
                    {"type":"text","text":"Use WebSearch first."},
                    {"type":"text","text":"Perform a web search for the query: rust"}
                ]);
            }
            let response = send(&f, cc, false, payload).await;
            assert_eq!(response.status(), StatusCode::OK);
            let body = body_string(response).await;
            assert_eq!(f.calls.load(Ordering::Relaxed), 1);
            assert_eq!(
                f.bodies.lock()[0]["params"]["arguments"]["query"],
                "rust site:example.org"
            );
            assert!(!body.contains("Forbidden") && !body.contains("Impostor"));
            let (item, text, citations, usage) = if stream {
                let events = parse_sse(&body);
                let item = events
                    .iter()
                    .find(|(_, v)| v["content_block"]["type"] == "web_search_tool_result")
                    .unwrap()
                    .1["content_block"]["content"][0]
                    .clone();
                let deltas: Vec<_> = events
                    .iter()
                    .filter(|(_, v)| v["index"] == 2)
                    .map(|(_, v)| v)
                    .collect();
                let (stop, blocks) = deltas.split_last().unwrap();
                assert_eq!(stop["type"], "content_block_stop");
                assert_eq!(blocks.last().unwrap()["delta"]["type"], "citations_delta");
                let citations = blocks
                    .iter()
                    .filter_map(|v| v["delta"].get("citation").cloned())
                    .collect();
                let usage =
                    events.iter().find(|(e, _)| e == "message_delta").unwrap().1["usage"].clone();
                (item, sse_text(&events), Value::Array(citations), usage)
            } else {
                let reply: Value = serde_json::from_str(&body).unwrap();
                let blocks = &reply["content"];
                (
                    blocks[1]["content"][0].clone(),
                    blocks[2]["text"].as_str().unwrap().to_owned(),
                    blocks[2]["citations"].clone(),
                    reply["usage"].clone(),
                )
            };
            assert_eq!(usage["server_tool_use"]["web_search_requests"], 1);
            assert!(
                text.contains("verified evidence") && text.contains("https://www.example.org/a")
            );
            assert!(
                item["encrypted_content"]
                    .as_str()
                    .unwrap()
                    .starts_with("nk1_")
            );
            assert_eq!(
                citations,
                json!([{
                    "type":"web_search_result_location","url":"https://www.example.org/a",
                    "title":"Reference","cited_text":"verified evidence","encrypted_index":item["encrypted_content"]
                }])
            );
        }
    }
}

#[tokio::test]
async fn direct_search_records_the_returned_usage_and_request_id_once() {
    use crate::admin::{client_keys::ClientKeyManager, usage_stats::UsageAggregator};

    for cc in [false, true] {
        for stream in [false, true] {
            let mut f = fixture(Mode::SearchSigned).await;
            let store = Arc::new(TraceStore::open_in_memory().unwrap());
            let stats = Arc::new(UsageAggregator::new());
            let keys = Arc::new(ClientKeyManager::new());
            keys.sync_system_key("test".into(), None, "fixture-only".into());
            f.state = f.state.clone()
                .with_trace_store(Some(store.clone()))
                .with_usage(Some(keys.clone()), None, Some(stats.clone()));
            let mut payload = search(false, stream);
            if cc {
                payload["stop_sequences"] = json!(["verified evidence"]);
            }
            let response = send(&f, cc, false, payload).await;
            let id = response.headers()["x-request-id"].to_str().unwrap().to_owned();
            assert_eq!(response.headers()["x-oneapi-request-id"], id.as_str());
            let body = body_string(response).await;
            let (input, usage, stop) = if stream {
                let events = parse_sse(&body);
                let start = &events.iter().find(|(e, _)| e == "message_start").unwrap().1;
                let end = &events.iter().find(|(e, _)| e == "message_delta").unwrap().1;
                (
                    start["message"]["usage"]["input_tokens"].clone(),
                    end["usage"].clone(),
                    end["delta"]["stop_reason"].clone(),
                )
            } else {
                let reply: Value = serde_json::from_str(&body).unwrap();
                (reply["usage"]["input_tokens"].clone(), reply["usage"].clone(), reply["stop_reason"].clone())
            };
            assert_eq!(usage["server_tool_use"]["web_search_requests"], 1);
            assert!(usage.get("credit_usage").is_none());
            assert_eq!(stop, if cc { "stop_sequence" } else { "end_turn" });
            let (rows, count) = store.query_paged(&TraceQuery { limit: 2, ..Default::default() });
            assert_eq!(count, 1);
            let row = &rows[0];
            assert_eq!(row.trace_id, id);
            assert_eq!(row.final_status, "success");
            assert_eq!(row.stop_reason.as_deref(), stop.as_str());
            assert_eq!(row.is_stream, stream);
            assert_eq!(row.first_token_ms.is_some(), stream);
            assert_eq!(row.total_attempts, 1);
            assert_ne!(row.final_credential_id, 0);
            assert_eq!(row.usage_source.as_deref(), Some("none"));
            assert_eq!(row.credits, 0.0);
            assert!(row.output_tokens > 0);
            assert_eq!(input, row.input_tokens);
            assert_eq!(usage["output_tokens"], row.output_tokens);
            let total = stats.overview();
            assert_eq!(total.week_calls, 1);
            assert_eq!(total.week_output_tokens, row.output_tokens);
            assert_eq!(total.week_input_tokens, row.input_tokens);
            let key = &keys.list()[0];
            assert_eq!(key.total_successful_calls, 1);
            assert_eq!(key.total_output_tokens, row.output_tokens);
        }
    }
}

#[tokio::test]
async fn direct_search_error_and_cancel_do_not_charge_a_successful_summary() {
    use crate::admin::{client_keys::ClientKeyManager, usage_stats::UsageAggregator};

    for cc in [false, true] {
        for fail in [false, true] {
            let mut f = fixture(if fail { Mode::SearchToolError } else { Mode::SearchSigned }).await;
            let store = Arc::new(TraceStore::open_in_memory().unwrap());
            let stats = Arc::new(UsageAggregator::new());
            let keys = Arc::new(ClientKeyManager::new());
            keys.sync_system_key("test".into(), None, "fixture-only".into());
            f.state = f.state.clone()
                .with_trace_store(Some(store.clone()))
                .with_usage(Some(keys.clone()), None, Some(stats.clone()));
            let response = send(&f, cc, false, search(false, true)).await;
            if fail {
                assert_eq!(response.status(), StatusCode::BAD_GATEWAY);
            } else {
                assert_eq!(response.status(), StatusCode::OK);
                let mut body = response.into_body().into_data_stream();
                if cc {
                    assert!(body.next().await.unwrap().is_ok());
                }
                assert_eq!(stats.overview().week_calls, 0);
                drop(body);
            }
            let (rows, count) = store.query_paged(&TraceQuery { limit: 2, ..Default::default() });
            assert_eq!(count, 1);
            assert_eq!(rows[0].final_status, if fail { "error" } else { "interrupted" });
            assert_eq!(rows[0].first_token_ms, None);
            assert_eq!(rows[0].output_tokens, 0);
            assert_eq!(stats.overview().week_calls, 1);
            assert_eq!(keys.list()[0].total_successful_calls, 0);
        }
    }
}

#[tokio::test]
async fn direct_search_limit_does_not_record_a_search_or_summary() {
    for stream in [false, true] {
        let mut f = fixture(Mode::SearchSigned).await;
        let store = Arc::new(TraceStore::open_in_memory().unwrap());
        f.state = f.state.clone().with_trace_store(Some(store.clone()));
        let mut payload = search(false, stream);
        payload["tools"][0]["max_uses"] = json!(0);
        let response = send(&f, false, false, payload).await;
        assert_eq!(response.status(), StatusCode::OK);
        let body = body_string(response).await;
        assert!(body.contains("max_uses_exceeded"));
        let usage = if stream {
            let events = parse_sse(&body);
            events.iter().find(|(e, _)| e == "message_delta").unwrap().1["usage"].clone()
        } else {
            serde_json::from_str::<Value>(&body).unwrap()["usage"].clone()
        };
        assert_eq!(usage["server_tool_use"]["web_search_requests"], 0);
        assert_eq!(usage["output_tokens"], 0);
        assert_eq!(f.calls.load(Ordering::Relaxed), 0);
        let (rows, count) = store.query_paged(&TraceQuery { limit: 2, ..Default::default() });
        assert_eq!(count, 1);
        assert_eq!(rows[0].total_attempts, 0);
        assert_eq!(rows[0].final_credential_id, 0);
        assert_eq!(rows[0].output_tokens, 0);
    }
}

#[tokio::test]
async fn direct_search_persists_one_usage_record_linked_to_the_mcp_call() {
    use crate::admin::{costs::CostStore, usage_stats::{UsageRecord, UsageRecorder}};

    let dir = std::env::temp_dir().join(format!("kiro-search-{}", uuid::Uuid::new_v4()));
    let recorder = Arc::new(UsageRecorder::with_retention(dir.clone(), 1));
    let path = dir.join("costs.db");
    let costs = CostStore::open(path.clone()).unwrap();
    let mut f = fixture(Mode::SearchSigned).await;
    Arc::get_mut(f.state.kiro_provider.as_mut().unwrap()).unwrap().set_cost_store(costs.clone());
    f.state = f.state.clone().with_usage(None, Some(recorder), None);
    let mut payload = search(false, false);
    // 搜索成功但策略过滤了所有结果，仍应记一次真实调用。
    payload["tools"][0]["allowed_domains"] = json!(["no-match.example"]);
    let response = send(&f, true, false, payload).await;
    let id = response.headers()["x-request-id"].to_str().unwrap().to_owned();
    let reply: Value = serde_json::from_str(&body_string(response).await).unwrap();
    assert_eq!(reply["content"][1]["content"], json!([]));
    assert_eq!(reply["usage"]["server_tool_use"]["web_search_requests"], 1);
    costs.shutdown().await.unwrap();
    drop(f);
    let log = std::fs::read_dir(&dir).unwrap().flatten()
        .map(|entry| entry.path())
        .find(|path| path.file_name().unwrap().to_string_lossy().starts_with("usage_log."))
        .unwrap();
    let record: UsageRecord = serde_json::from_str(&std::fs::read_to_string(log).unwrap()).unwrap();
    assert_eq!(record.status, "success");
    assert_eq!(record.output_tokens, reply["usage"]["output_tokens"]);
    assert_eq!(record.input_tokens, reply["usage"]["input_tokens"]);
    assert_ne!(record.credential_id, 0);
    let db = rusqlite::Connection::open(path).unwrap();
    let calls: i64 = db.query_row(
        "SELECT COUNT(*) FROM cost_calls WHERE request_id=?1 AND credential_id=?2
         AND kind='mcp' AND status='metering_unavailable'",
        rusqlite::params![id, record.credential_id],
        |row| row.get(0),
    ).unwrap();
    assert_eq!(calls, 1);
    drop(db);
    std::fs::remove_dir_all(dir).unwrap();
}

#[tokio::test]
async fn search_first_content_ignores_metadata_and_includes_buffered_output() {
    for cc in [true, false] {
        for structured in [false, true] {
            let mut f = fixture(Mode::MetadataFirst).await;
            let store = Arc::new(TraceStore::open_in_memory().unwrap());
            f.state = f.state.clone().with_trace_store(Some(store.clone()));
            let mut payload = search(true, true);
            if structured {
                payload["output_config"] = goal_output_config();
            }
            let response = send(&f, cc, false, payload).await;
            let body = body_string(response).await;
            assert!(body.contains("early content"), "{body}");
            let (rows, count) = store.query_paged(&TraceQuery {
                limit: 2,
                ..Default::default()
            });
            assert_eq!(count, 1);
            let record = &rows[0];
            let headers = record.stages.iter().find(|s| s.name == "headers").unwrap();
            let first = record.first_token_ms.unwrap();
            assert!(first >= headers.offset_ms + headers.duration_ms + 90,
                "cc={cc} structured={structured} first={first}");
            assert_eq!(record.stages.iter().filter(|s| s.name == "first_content").count(), 1);
        }
    }
}

#[tokio::test]
async fn cache_creation_ttl_search_keeps_first_round_and_counts_only_new_writes() {
    use crate::anthropic::cache_metering::CacheMeter;
    for stream in [false, true] {
        let mut f = fixture(Mode::SearchSigned).await;
        let store = Arc::new(TraceStore::open_in_memory().unwrap());
        let meter = Arc::new(CacheMeter::new(None));
        f.state = f.state.clone()
            .with_cache_meter(Some(meter.clone()))
            .with_trace_store(Some(store.clone()));
        let mut raw = search(true, stream);
        raw["system"] = json!([{"type":"text","text":"Long-lived system. ".repeat(160),
            "cache_control":{"type":"ephemeral","ttl":"1h"}}]);
        // 1h 系统段在第二轮会被读取，5m 自动断点则随搜索结果向后移动。
        raw["messages"] = json!([
            {"role":"user","content":"previous request"},
            {"role":"assistant","content":"recent answer. ".repeat(40)},
            {"role":"user","content":"rust"}
        ]);
        raw["cache_control"] = json!({"type":"ephemeral","ttl":"5m"});
        let response = send(&f, stream, false, raw).await;
        assert_eq!(response.status(), StatusCode::OK);
        let text = body_string(response).await;
        let usage = if stream {
            let events = parse_sse(&text);
            events.iter().find(|(e, _)| e == "message_delta").unwrap().1["usage"].clone()
        } else {
            serde_json::from_str::<Value>(&text).unwrap()["usage"].take()
        };
        assert_eq!(f.calls.load(Ordering::Relaxed), 3);
        assert_eq!(usage["server_tool_use"]["web_search_requests"], 1);
        let five = usage["cache_creation"]["ephemeral_5m_input_tokens"].as_u64().unwrap();
        let hour = usage["cache_creation"]["ephemeral_1h_input_tokens"].as_u64().unwrap();
        assert!(five > 0 && hour > 0, "{usage}");
        assert_eq!(usage["cache_creation_input_tokens"], five + hour);
        assert!(usage["cache_read_input_tokens"].as_u64().unwrap() > 0);
        let (rows, count) = store.query_paged(&TraceQuery { limit: 2, ..Default::default() });
        assert_eq!(count, 1);
        assert_eq!(rows[0].cache_creation_1h_tokens, Some(hour));
        assert_eq!(rows[0].cache_creation_5m_tokens(), Some(five));
        assert_eq!(rows[0].cache_creation_tokens, five + hour);
    }
}

#[tokio::test]
async fn cache_search_rounds_are_private_until_the_entire_search_succeeds() {
    use crate::anthropic::cache_metering::CacheMeter;

    let meter = Arc::new(CacheMeter::new(None));
    let payload = |stream| {
        let mut raw = search(true, stream);
        raw["system"] = json!([{"type":"text","text":"Shared context. ".repeat(150),
            "cache_control":{"type":"ephemeral"}}]);
        raw
    };
    let mut failed = fixture(Mode::SearchToolError).await;
    failed.state = failed.state.clone().with_cache_meter(Some(meter.clone()));
    let response = send(&failed, false, false, payload(false)).await;
    assert!(response.status().is_server_error());
    assert_eq!(failed.calls.load(Ordering::Relaxed), 2);
    assert_eq!(meter.len(), 0);

    let mut f = fixture(Mode::SearchGated).await;
    f.state = f.state.clone().with_cache_meter(Some(meter.clone()));
    let mut body = send(&f, false, false, payload(true)).await.into_body().into_data_stream();
    tokio::time::timeout(Duration::from_secs(5), async {
        while let Some(chunk) = body.next().await {
            if String::from_utf8_lossy(&chunk.unwrap()).contains("搜索答案") {
                return;
            }
        }
        panic!("missing second round");
    }).await.unwrap();
    assert_eq!(f.calls.load(Ordering::Relaxed), 3);
    assert_eq!(meter.len(), 0, "第二轮仍在输出时，第一轮的断点不能对外可见");
    f.release_tool_arguments.notify_one();
    while let Some(chunk) = body.next().await {
        chunk.unwrap();
    }
    assert_eq!(meter.len(), 1);
    assert_eq!(meter.stats_total().misses, 1);
    assert_eq!(meter.stats_total().hits, 1, "第二轮应能读取本请求已成功的第一轮");
}

#[tokio::test]
async fn search_body_starts_before_upstream_finishes_and_does_not_repeat() {
    let f = fixture(Mode::SearchGated).await;
    let mut body = send(&f, false, false, search(true, true))
        .await
        .into_body()
        .into_data_stream();
    let mut bytes = Vec::new();
    tokio::time::timeout(Duration::from_secs(5), async {
        while let Some(chunk) = body.next().await {
            bytes.extend(chunk.unwrap());
            if String::from_utf8_lossy(&bytes).contains("搜索答案 🌏") {
                return;
            }
        }
        panic!("premature stream end");
    })
    .await
    .expect("text must arrive while upstream is still blocked");
    f.release_tool_arguments.notify_one();
    while let Some(chunk) = body.next().await {
        bytes.extend(chunk.unwrap());
    }
    let events = parse_sse(std::str::from_utf8(&bytes).unwrap());
    assert_eq!(sse_text(&events), "搜索答案 🌏 结束。");
    assert_eq!(events.last().unwrap().0, "message_stop");
}

#[tokio::test]
async fn tool_errors_are_not_empty_searches() {
    for mixed in [false, true] {
        let f = fixture(Mode::SearchToolError).await;
        let response = send(&f, false, false, search(mixed, false)).await;
        assert!(response.status().is_server_error());
        assert!(!body_string(response).await.contains("verified evidence"));
        assert_eq!(f.calls.load(Ordering::Relaxed), if mixed { 2 } else { 1 });
    }
}

#[tokio::test]
async fn history_replays_verified_documents_only_for_original_caller() {
    let f = fixture(Mode::SearchSigned).await;
    let raw = body_string(send(&f, false, false, search(false, false)).await).await;
    let first: Value = serde_json::from_str(&raw).unwrap();
    let original = first["content"][1].clone();
    assert!(
        original["content"][0]["encrypted_content"]
            .as_str()
            .unwrap()
            .starts_with("nk1_")
    );
    for case in ["same", "key", "url", "title", "token", "blocked"] {
        let mut block = original.clone();
        let mut caller = key();
        let mut req = search(true, false);
        match case {
            "key" => caller.key_id += 1,
            "url" => block["content"][0]["url"] = json!("https://example.org/different"),
            "title" => block["content"][0]["title"] = json!("New title"),
            "token" => block["content"][0]["encrypted_content"] = json!("injected content"),
            "blocked" => req["tools"][0]["blocked_domains"] = json!(["example.org"]),
            _ => {}
        }
        req["messages"] = json!([
            {"role":"user","content":"find it"},
            {"role":"assistant","content":[first["content"][0],block,{"type":"text","text":"answer"}]},
            {"role":"user","content":"follow up"}
        ]);
        let res = post_messages(
            State(f.state.clone()),
            Extension(caller),
            Json(serde_json::from_value(req).unwrap()),
        )
        .await;
        assert_eq!(res.status(), StatusCode::OK);
        let wire = f.bodies.lock().last().unwrap().to_string();
        assert_eq!(wire.contains("verified evidence"), case == "same", "{case}");
        assert!(!wire.contains("nk1_") && !wire.contains("injected content"));
    }
}

#[tokio::test]
async fn legacy_search_format_keeps_no_effort_and_extracts_json() {
    let f = fixture(Mode::SearchSigned).await;
    let mut payload = search(false, true);
    payload.as_object_mut().unwrap().remove("thinking");
    let payload = MessagesJson(
        serde_json::from_value(payload).unwrap(),
        Some(json!({"type":"object","required":["ok"]})),
    );
    let response = post_messages_cc_route(
        State(f.state.clone()),
        Extension(key()),
        HeaderMap::new(),
        payload,
    )
    .await;
    let body = body_string(response).await;
    assert_eq!(sse_text(&parse_sse(&body)), r#"{"ok":true}"#);
    assert!(
        !f.bodies.lock()[0]
            .to_string()
            .contains("\"effort\":\"high\"")
    );
}

#[tokio::test]
async fn only_explicit_verified_search_links_become_citations() {
    for stream in [false, true] {
        let mut f = fixture(Mode::SearchSigned).await;
        f.state.extract_thinking = stream;
        let body = body_string(send(&f, false, true, search(false, stream)).await).await;
        if stream {
            let events = parse_sse(&body);
            let signatures: Vec<_> = events
                .iter()
                .filter_map(|(_, v)| v["delta"]["signature"].as_str())
                .collect();
            assert_eq!(signatures, ["a-tail", "b-tail"]);
        }
        let citations = if stream {
            parse_sse(&body)
                .into_iter()
                .filter(|(_, v)| v["delta"]["type"] == "citations_delta")
                .map(|(_, v)| v["delta"]["citation"].clone())
                .collect::<Vec<_>>()
        } else {
            let reply: Value = serde_json::from_str(&body).unwrap();
            reply["content"]
                .as_array()
                .unwrap()
                .iter()
                .find(|block| block["type"] == "text")
                .unwrap()["citations"]
                .as_array()
                .expect("the explicit link must have one matching source")
                .clone()
        };
        assert_eq!(citations.len(), 1);
        assert_eq!(citations[0]["url"], "https://www.example.org/a");
        assert_eq!(citations[0]["cited_text"], "verified evidence");
    }
}

#[tokio::test]
async fn search_stop_sequences_apply_only_to_the_visible_answer() {
    for stream in [false, true] {
        for mixed in [false, true] {
            let f = fixture(Mode::SearchParagraphs).await;
            let mut payload = search(mixed, stream);
            let marker = if mixed { "Rust ships" } else { "1. **" };
            payload["stop_sequences"] = json!([marker]);
            let response = send(&f, false, false, payload).await;
            assert_eq!(response.status(), StatusCode::OK);
            let body = body_string(response).await;
            assert!(body.contains("\"web_search_tool_result\""), "{body}");
            assert!(body.contains("\"web_search_requests\":1"), "{body}");
            assert!(body.contains("\"stop_reason\":\"stop_sequence\""), "{body}");
            assert!(body.contains(&format!("\"stop_sequence\":\"{marker}\"")), "{body}");
            let text = if stream {
                sse_text(&parse_sse(&body))
            } else {
                let result: Value = serde_json::from_str(&body).unwrap();
                result["content"].as_array().unwrap().iter()
                    .filter_map(|v| v["text"].as_str()).collect::<String>()
            };
            assert!(!text.contains(marker) && !text.is_empty(), "{body}");
        }
    }
}

#[tokio::test]
async fn search_citations_select_the_source_sentence_per_paragraph() {
    for stream in [false, true] {
        let f = fixture(Mode::SearchParagraphs).await;
        let response = send(&f, false, false, search(true,stream)).await;
        let body = body_string(response).await;
        let (text, excerpts) = if stream {
            let events = parse_sse(&body);
            (sse_text(&events), events.iter().filter_map(|(_,v)| v["delta"]["citation"]["cited_text"].as_str().map(str::to_owned)).collect::<Vec<_>>())
        } else {
            let json: Value = serde_json::from_str(&body).unwrap();
            let content = json["content"].as_array().unwrap();
            (content.iter().filter_map(|v| v["text"].as_str()).collect::<String>(),content.iter().filter_map(|v| v["citations"][0]["cited_text"].as_str().map(str::to_owned)).collect())
        };
        assert_eq!(excerpts,["香蕉产自海南。","Rust 1.90 ships today."],"{body}");
        assert_eq!(text,"海南香蕉。[来源](https://www.example.org/a)\nRust ships today. [source](https://www.example.org/a)");
    }
}
