//! 跨真实 HTTP 边界检查网关的选号、响应、日志，测试上游只接受合成账号。
use super::*;
use crate::anthropic::cache_metering::CacheMeter;
use axum::extract::State;
use serde_json::Value;

fn prompt(stream: bool) -> Value {
    json!({
        "model":"claude-opus-5.5", "max_tokens":128, "stream":stream,
        "system":[{"type":"text", "text":"A shared prefix. ".repeat(256),
                   "cache_control":{"type":"ephemeral"}}],
        "metadata":{"user_id":"session_11111111-2222-3333-4444-555555555555"},
        "messages":[{"role":"user","content":"hello"}]
    })
}

async fn send(state: AppState, cc: bool, raw: Value) -> Response {
    let body = Json(serde_json::from_value(raw).unwrap());
    if cc {
        post_messages_cc(State(state), Extension(key()), body).await
    } else {
        post_messages(State(state), Extension(key()), body).await
    }
}

async fn final_usage(response: Response, stream: bool) -> Value {
    assert_eq!(response.status(), StatusCode::OK);
    let text = body_string(response).await;
    if stream {
        let (_, mut delta) = parse_sse(&text)
            .into_iter()
            .find(|(event, _)| event == "message_delta")
            .expect("missing final usage");
        delta["usage"].take()
    } else {
        serde_json::from_str::<Value>(&text).unwrap()["usage"].take()
    }
}

#[tokio::test]
async fn cache_creation_ttl_matches_json_sse_and_trace_on_both_routes() {
    for cc in [false, true] {
        for stream in [false, true] {
            let f = fixture(Mode::NoProviderUsage).await;
            for ttl in ["5m", "1h", "mixed"] {
                let store = Arc::new(TraceStore::open_in_memory().unwrap());
                let state = f.state.clone()
                    .with_cache_meter(Some(Arc::new(CacheMeter::new(None))))
                    .with_trace_store(Some(store.clone()));
                let mut raw = prompt(stream);
                if ttl != "5m" {
                    raw["system"][0]["cache_control"]["ttl"] = json!("1h");
                }
                if ttl == "mixed" {
                    raw["system"].as_array_mut().unwrap().push(json!({
                        "type":"text", "text":"New short-lived context. ".repeat(80),
                        "cache_control":{"type":"ephemeral","ttl":"5m"}
                    }));
                }
                let usage = final_usage(send(state.clone(), cc, raw.clone()).await, stream).await;
                let write = usage["cache_creation_input_tokens"].as_u64().unwrap();
                let split = &usage["cache_creation"];
                let five = split["ephemeral_5m_input_tokens"].as_u64().unwrap();
                let hour = split["ephemeral_1h_input_tokens"].as_u64().unwrap();
                assert_eq!(five + hour, write);
                assert_eq!(five > 0, ttl != "1h");
                assert_eq!(hour > 0, ttl != "5m");
                let (rows, count) = store.query_paged(&TraceQuery {
                    limit: 2,
                    ..Default::default()
                });
                assert_eq!(count, 1);
                assert_eq!(rows[0].cache_creation_5m_tokens(), Some(five));
                assert_eq!(rows[0].cache_creation_1h_tokens, Some(hour));
                let warm = final_usage(send(state, cc, raw).await, stream).await;
                assert_eq!(warm["cache_read_input_tokens"], write);
                assert_eq!(warm["cache_creation_input_tokens"], 0);
                assert_eq!(warm["cache_creation"], json!({
                    "ephemeral_5m_input_tokens":0, "ephemeral_1h_input_tokens":0
                }));
            }
        }
    }
}

async fn measured(state: &AppState, cc: bool, stream: bool) -> (u64, u64, u64) {
    let store = Arc::new(TraceStore::open_in_memory().unwrap());
    let state = state.clone().with_trace_store(Some(store.clone()));
    let response = send(state, cc, prompt(stream)).await;
    assert_eq!(response.status(), StatusCode::OK);
    let (read, create) = if stream {
        streamed_cache_usage(response).await
    } else {
        let body = to_bytes(response.into_body(), 1024 * 1024).await.unwrap();
        let json: Value = serde_json::from_slice(&body).unwrap();
        let usage = &json["usage"];
        (
            usage["cache_read_input_tokens"].as_u64().unwrap_or(0),
            usage["cache_creation_input_tokens"].as_u64().unwrap_or(0),
        )
    };
    let (rows, count) = store.query_paged(&TraceQuery {
        limit: 2,
        ..Default::default()
    });
    assert_eq!(count, 1);
    let row = &rows[0];
    assert_eq!(
        (row.cache_read_tokens, row.cache_creation_tokens),
        (read, create)
    );
    (row.final_credential_id, read, create)
}

fn select(f: &Fixture, account: u64) {
    let manager = f.state.kiro_provider.as_ref().unwrap().token_manager();
    manager.set_disabled(account, false).unwrap();
    manager.set_disabled(3 - account, true).unwrap();
}

#[tokio::test]
async fn cache_isolated_by_account_across_routes_and_stream_modes() {
    let f = fixture(Mode::CacheAccounts(0)).await;
    let meter = Arc::new(CacheMeter::new(None));
    let state = f.state.clone().with_cache_meter(Some(meter.clone()));
    let mut rows = vec![];
    for (account, cc, stream) in [
        (1, false, false),
        (1, true, true),
        (2, false, true),
        (2, true, false),
        (1, false, true),
    ] {
        select(&f, account);
        rows.push(measured(&state, cc, stream).await);
    }
    let n = rows[0].2;
    eprintln!(
        "HTTP accounts {:?}, trace and usage (account, read, create) {rows:?}",
        f.received_accounts.lock()
    );
    assert!(n > 0);
    assert_eq!(*f.received_accounts.lock(), [1, 1, 2, 2, 1]);
    assert_eq!(
        rows,
        [(1, 0, n), (1, n, 0), (2, 0, n), (2, n, 0), (1, n, 0)]
    );
    assert_eq!(meter.len(), 2);
}

#[tokio::test]
async fn cache_failover_uses_only_the_successful_http_attempt() {
    for warm in [false, true] {
        let f = fixture(Mode::CacheAccounts(if warm { 2 } else { 1 })).await;
        let manager = f.state.kiro_provider.as_ref().unwrap().token_manager();
        let meter = Arc::new(CacheMeter::new(None));
        let state = f.state.clone().with_cache_meter(Some(meter.clone()));
        if warm {
            select(&f, 1);
            assert_eq!(measured(&state, false, false).await.0, 1);
            manager.set_disabled(2, false).unwrap();
        }
        let (account, read, create) = measured(&state, false, warm).await;
        assert_eq!((account, read), (2, 0));
        assert!(create > 0);
        assert_eq!(meter.len(), if warm { 2 } else { 1 });
        manager.clear_throttle(1).unwrap();
        select(&f, 1);
        let back = measured(&state, true, !warm).await;
        assert_eq!(back, if warm { (1, create, 0) } else { (1, 0, create) });
        let expected = if warm {
            vec![1, 1, 2, 1]
        } else {
            vec![1, 2, 1]
        };
        assert_eq!(*f.received_accounts.lock(), expected);
        eprintln!(
            "warm={warm} HTTP {expected:?}, retried=({account}, {read}, {create}), back={back:?}"
        );
    }
}

#[tokio::test]
async fn cache_failures_refusals_and_invalid_output_never_seed() {
    for (label, mode) in [
        ("bad request", Mode::HttpFailure(400, "bad")),
        ("interrupted", Mode::Interrupted),
        ("empty", Mode::Empty),
        ("truncated", Mode::Truncated),
        ("invalid", Mode::InvalidFrame),
        ("refusal", Mode::Filtered),
        ("tool", Mode::SearchInvalidToolJson),
        ("schema", Mode::Reply(&[r#"{"ok":"wrong type"}"#])),
    ] {
        for stream in [false, true] {
            let f = fixture(mode).await;
            let meter = Arc::new(CacheMeter::new(None));
            let state = f.state.clone().with_cache_meter(Some(meter.clone()));
            let mut body = prompt(stream);
            if label == "schema" {
                body["output_config"] = json!({"format":{"type":"json_schema","schema":{
                    "type":"object","required":["ok"],"properties":{"ok":{"type":"boolean"}}
                }}});
            }
            let response = send(state, false, body).await;
            let body = body_string(response).await;
            if label == "schema" {
                assert!(
                    body.contains(crate::anthropic::structured_rewrite::MISMATCH),
                    "{body}"
                );
            }
            assert!(
                f.calls.load(Ordering::Relaxed) > 0,
                "{label} streaming={stream}"
            );
            assert_eq!(meter.len(), 0, "{label} streaming={stream}");
        }
    }
}

#[tokio::test]
async fn cache_cancelled_stream_invisible_to_concurrent_request() {
    let f = fixture(Mode::NoProviderUsage).await;
    let meter = Arc::new(CacheMeter::new(None));
    let state = f.state.clone().with_cache_meter(Some(meter.clone()));
    let mut first = send(state.clone(), false, prompt(true))
        .await
        .into_body()
        .into_data_stream();
    let chunk = first.next().await.unwrap().unwrap();
    assert!(String::from_utf8_lossy(&chunk).contains("message_start"));
    assert_eq!(meter.len(), 0);
    let (account, read, created) = measured(&state, false, false).await;
    assert_eq!((account, read), (1, 0));
    assert!(created > 0);
    drop(first);
    assert_eq!(meter.stats_total().misses, 1);
    assert_eq!(measured(&state, false, true).await, (1, created, 0));
}

#[tokio::test]
async fn cache_never_overrides_provider_measurements() {
    let f = fixture(Mode::Reply(&["ok"])).await;
    let meter = Arc::new(CacheMeter::new(None));
    let state = f.state.clone().with_cache_meter(Some(meter.clone()));
    for stream in [false, true] {
        assert_eq!(measured(&state, false, stream).await, (1, 3, 2));
        let mut raw = prompt(stream);
        raw["system"][0]["cache_control"]["ttl"] = json!("1h");
        let usage = final_usage(send(state.clone(), true, raw).await, stream).await;
        assert_eq!(usage["cache_creation_input_tokens"], 2);
        assert!(usage.get("cache_creation").is_none());
    }
    assert_eq!(meter.len(), 0);
    assert!(meter.stats_total().is_all_zero());
    let check = fixture(Mode::NoProviderUsage).await;
    let state = check.state.clone().with_cache_meter(Some(meter));
    assert_eq!(measured(&state, true, false).await.1, 0);
}

#[tokio::test]
async fn cache_compaction_publishes_only_after_a_valid_summary() {
    for (mode, entries) in [
        (Mode::NativeCall("run", "{}", true), 0),
        (Mode::CompactionRetry, 0),
        (Mode::SignedTool, 1),
    ] {
        let f = fixture(mode).await;
        let meter = Arc::new(CacheMeter::new(None));
        let state = f.state.clone().with_cache_meter(Some(meter.clone()));
        // 摘要回退时自动断点位于系统上下文，当前用户消息不算入前缀。
        let payload = json!({
            "model":"gpt-5.6-sol",
            "prompt_cache_key":"11111111-2222-3333-4444-555555555555",
            "instructions":"stable developer context ".repeat(180),
            "input":[{"role":"user","content":"Summarize our work"},{"type":"compaction_trigger"}]
        });
        let response = post_responses(
            State(state),
            Extension(key()),
            HeaderMap::new(),
            Json(serde_json::from_value(payload).unwrap()),
        )
        .await;
        let body = body_string(response).await;
        assert_eq!(f.calls.load(Ordering::Relaxed), 2);
        assert_eq!(meter.len(), entries, "{body}");
        assert_eq!(meter.stats_total().misses, entries as u64);
    }
}

#[tokio::test]
async fn cache_fallback_rechecks_minimum_for_the_serving_model() {
    // 680 tokens：原请求的 Opus 5.5 可缓存，实际返回的 Opus 4.8 不可缓存。
    use crate::model::refusal_fallback::{RefusalFallbackConfig, RefusalFallbackManager};
    let f = fixture(Mode::CacheFallback).await;
    let meter = Arc::new(CacheMeter::new(None));
    let state = f
        .state
        .clone()
        .with_cache_meter(Some(meter.clone()))
        .with_refusal_fallback(Some(RefusalFallbackManager::new(RefusalFallbackConfig {
            enabled: true,
            ..Default::default()
        })));
    let mut raw = prompt(true);
    raw["system"][0]["text"] = json!("A shared prefix. ".repeat(160));
    let usage = final_usage(send(state, false, raw).await, true).await;
    assert_eq!(f.calls.load(Ordering::Relaxed), 2);
    assert_eq!(usage["cache_creation_input_tokens"], 0);
    assert_eq!(usage["cache_read_input_tokens"], 0);
    assert_eq!(meter.len(), 0);
}

#[tokio::test]
async fn cache_fallback_does_not_seed_the_refusing_model() {
    use crate::model::refusal_fallback::{RefusalFallbackConfig, RefusalFallbackManager};
    for stream in [false, true] {
        let f = fixture(Mode::CacheFallback).await;
        let meter = Arc::new(CacheMeter::new(None));
        let state = f
            .state
            .clone()
            .with_cache_meter(Some(meter.clone()))
            .with_refusal_fallback(Some(RefusalFallbackManager::new(RefusalFallbackConfig {
                enabled: true,
                ..Default::default()
            })));
        let body = body_string(send(state, false, prompt(stream)).await).await;
        assert!(body.contains("Fallback answer from 4.8"), "{body}");
        assert_eq!(f.calls.load(Ordering::Relaxed), 2);
        assert_eq!(meter.len(), 1);
        let check = fixture(Mode::NoProviderUsage).await;
        let state = check.state.clone().with_cache_meter(Some(meter.clone()));
        let mut raw = prompt(true);
        raw["model"] = json!("claude-opus-4.8");
        assert!(
            streamed_cache_usage(send(state.clone(), false, raw).await)
                .await
                .0
                > 0
        );
        assert_eq!(measured(&state, false, stream).await.1, 0);
    }
}

/// 仅使用本测试临时创建的 Unix socket，不访问应用配置和已有 Redis。
#[cfg(unix)]
#[tokio::test]
#[ignore = "requires redis-server in PATH; run with --ignored cache_real_redis"]
async fn cache_real_redis_cross_instance_and_cancelled_hit() {
    use crate::anthropic::cache_metering::RedisCacheStore;
    use std::process::{Child, Command, Stdio};

    struct Server(Child, std::path::PathBuf);
    impl Drop for Server {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
            let _ = std::fs::remove_file(&self.1);
        }
    }
    let socket = std::env::temp_dir().join(format!(
        "pcm-{}.sock",
        &uuid::Uuid::new_v4().simple().to_string()[..16]
    ));
    let url = format!("redis+unix://{}", socket.display());
    let child = Command::new("redis-server")
        .args([
            "--port",
            "0",
            "--save",
            "",
            "--appendonly",
            "no",
            "--unixsocketperm",
            "700",
            "--unixsocket",
        ])
        .arg(&socket)
        .stdout(Stdio::null())
        .spawn()
        .unwrap();
    let server = Server(child, socket);
    tokio::time::timeout(Duration::from_secs(3), async {
        while !server.1.exists() {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();
    let client = redis::Client::open(url.as_str()).unwrap();
    let mut conn = client.get_multiplexed_async_connection().await.unwrap();
    let first = fixture(Mode::CacheAccounts(0)).await;
    let second = fixture(Mode::CacheAccounts(0)).await;
    let meter = || async {
        Arc::new(CacheMeter::with_remote(
            None,
            Some(Arc::new(RedisCacheStore::new(&url).await.unwrap())),
        ))
    };
    let state1 = first.state.clone().with_cache_meter(Some(meter().await));
    let other = meter().await;
    let state2 = second.state.clone().with_cache_meter(Some(other.clone()));
    select(&first, 1);
    let (_, read, n) = measured(&state1, false, false).await;
    assert!(n > 0 && read == 0);
    let keys: Vec<String> = redis::cmd("KEYS")
        .arg("kiro:pcm:*:entry:*")
        .query_async(&mut conn)
        .await
        .unwrap();
    assert_eq!(keys.len(), 1);
    let key = &keys[0];
    redis::cmd("EXPIRE")
        .arg(key)
        .arg(30)
        .query_async::<()>(&mut conn)
        .await
        .unwrap();
    select(&second, 1);
    let mut body = send(state2.clone(), false, prompt(true))
        .await
        .into_body()
        .into_data_stream();
    assert!(body.next().await.unwrap().is_ok());
    drop(body);
    let ttl: i64 = redis::cmd("TTL")
        .arg(key)
        .query_async(&mut conn)
        .await
        .unwrap();
    assert!((1..=30).contains(&ttl));
    assert_eq!(other.len(), 0, "取消的远端命中不得回填本地");
    select(&second, 2);
    assert_eq!(measured(&state2, true, true).await, (2, 0, n));
    select(&second, 1);
    assert_eq!(measured(&state2, false, false).await, (1, n, 0));
    let renewed: i64 = redis::cmd("TTL")
        .arg(key)
        .query_async(&mut conn)
        .await
        .unwrap();
    assert!((290..=300).contains(&renewed));
    select(&first, 2);
    assert_eq!(measured(&state1, false, true).await, (2, n, 0));
    assert_eq!(*first.received_accounts.lock(), [1, 2]);
    assert_eq!(*second.received_accounts.lock(), [1, 2, 1]);
    eprintln!(
        "Redis: isolated A/B, cross-instance read={n}; TTL after cancel={ttl}s, after success={renewed}s"
    );
}
