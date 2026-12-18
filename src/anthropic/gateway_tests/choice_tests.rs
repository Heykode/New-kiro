use super::*;
use serde_json::Value;

async fn send(f: &Fixture, cc: bool, req: Value) -> Response {
    let state = axum::extract::State(f.state.clone());
    let body = Json(serde_json::from_value(req).unwrap());
    if cc {
        post_messages_cc(state, Extension(key()), body).await
    } else {
        post_messages(state, Extension(key()), body).await
    }
}

#[tokio::test]
async fn alias_restoration_is_limited_to_declared_tools_in_compatibility_mode() {
    for mode in [ToolCompatibilityMode::Raw, ToolCompatibilityMode::ClaudeCode] {
        for streaming in [false, true] {
            let mut config = Config::default();
            config.tool_compatibility_mode = mode;
            let f = fixture_with_config(
                Mode::NativeCall("MCP.Filesystem-ReadFile", r#"{"file":"a"}"#, true),
                config,
            ).await;
            let mut req = request_body(streaming, json!({"type":"auto"}));
            req["tools"]=json!([{"name":"mcp__filesystem__read_file","input_schema":{"type":"object"}}]);
            let body=body_string(send(&f,false,req).await).await;
            let expected=if mode==ToolCompatibilityMode::Raw {"MCP.Filesystem-ReadFile"} else {"mcp__filesystem__read_file"};
            assert!(body.contains(expected),"{body}");
        }
    }
}

#[tokio::test]
async fn stop_sequences_match_across_stream_chunks_and_preserve_stop_metadata() {
    for cc in [false, true] {
        for streaming in [false, true] {
            let f = fixture(Mode::Reply(&["before世", "界ST", "OPafter"])).await;
            let mut req = request_body(streaming, json!({"type":"auto"}));
            req["tools"] = json!([]);
            req.as_object_mut().unwrap().remove("tool_choice");
            req["stop_sequences"] = json!(["世界STOP"]);
            let response = send(&f, cc, req).await;
            assert_eq!(response.status(), StatusCode::OK);
            let body = body_string(response).await;
            assert!(body.contains("before"));
            assert!(!body.contains("after"));

            assert!(body.contains("\"stop_sequence\":\"世界STOP\""), "{body}");
            assert!(body.contains("\"stop_reason\":\"stop_sequence\""), "{body}");
        }
    }
}

#[tokio::test]
async fn stop_sequences_do_not_rewrite_tool_arguments() {
    for cc in [false, true] {
        for streaming in [false, true] {
            let f = fixture(Mode::Tools).await;
            let mut req = request_body(streaming, json!({"type":"auto"}));
            req["stop_sequences"] = json!(["hello"]);
            let response = send(&f, cc, req).await;
            assert_eq!(response.status(), StatusCode::OK);
            let body = body_string(response).await;
            assert!(body.contains("hello") && body.contains("command"), "{body}");
            assert!(!body.contains("\"stop_sequence\":\"hello\""), "{body}");
        }
    }
}

fn request_body(stream: bool, choice: Value) -> Value {
    json!({
        "model":"claude-sonnet-4-5", "max_tokens":128, "stream":stream,
        "messages":[{"role":"user","content":"choose a tool"}],
        "tool_choice":choice,
        "tools":[{"name":"lookup","input_schema":{"type":"object"}},
                 {"name":"run","input_schema":{"type":"object"}},
                 {"name":"web_search","type":"web_search_20250305"}]
    })
}

#[tokio::test]
async fn tool_stop_needs_an_actual_tool_after_recovery() {
    for cc in [false, true] {
        for stream in [false, true] {
            for mixed in [false, true] {
                let mut req = request_body(stream, json!("auto"));
                if !mixed {
                    req["tools"].as_array_mut().unwrap().pop();
                }
                for reason in ["TOOL_USE", "toolUse", "tool_calls"] {
                    let f = fixture(Mode::ToolStop(reason, "")).await;
                    let response = send(&f, cc, req.clone()).await;
                    let status = response.status();
                    let body = body_string(response).await;
                    assert!(
                        body.contains("without a tool call"),
                        "{cc} {stream} {mixed} {body}"
                    );
                    assert!(!body.contains("message_stop"));
                    if stream {
                        assert!(body.contains("event: error"));
                    } else {
                        assert_eq!(status, StatusCode::BAD_GATEWAY);
                    }
                    assert_eq!(f.calls.load(Ordering::Relaxed), 1);
                }
                let f = fixture(Mode::ToolStop("TOOL_USE", "No tool after all.")).await;
                let response = send(&f, cc, req.clone()).await;
                let body = body_string(response).await;
                assert!(
                    body.contains("\"stop_reason\":\"end_turn\"")
                        && body.contains("No tool after all."),
                    "{body}"
                );
                let f = fixture(Mode::ToolStop(
                    "TOOL_USE",
                    "<invoke name=\"lookup\">\n<parameter name=\"key\">a</parameter>\n</invoke>",
                ))
                .await;
                let response = send(&f, cc, req).await;
                let body = body_string(response).await;
                assert!(
                    body.contains("\"stop_reason\":\"tool_use\"")
                        && body.contains("\"name\":\"lookup\""),
                    "{body}"
                );
            }
        }
    }
}

#[tokio::test]
async fn unavailable_server_tools_are_not_sent_as_client_calls() {
    for cc in [false, true] {
        for stream in [false, true] {
            let f = fixture(Mode::Reply(&["done"])).await;
            let mut req = request_body(stream, json!({"type":"auto"}));
            let server = json!({"type":"code_execution_20250825","name":"code_execution"});
            req["tools"] = json!([server]);
            let response = send(&f, cc, req.clone()).await;
            assert_eq!(response.status(), StatusCode::BAD_REQUEST);
            assert!(
                body_string(response)
                    .await
                    .contains("invalid_request_error")
            );

            req["tools"] = json!([server, {"name":"lookup","input_schema":{"type":"object"}}]);
            req["tool_choice"] = json!({"type":"tool","name":"code_execution"});
            assert_eq!(
                send(&f, cc, req.clone()).await.status(),
                StatusCode::BAD_REQUEST
            );
            assert_eq!(f.calls.load(Ordering::Relaxed), 0);

            for choice in [json!({"type":"auto"}), json!({"type":"none"})] {
                req["tool_choice"] = choice.clone();
                let response = send(&f, cc, req.clone()).await;
                assert_eq!(response.status(), StatusCode::OK);
                assert!(body_string(response).await.contains("done"));
                let bodies = f.bodies.lock();
                let tools = &bodies.last().unwrap()["conversationState"]["currentMessage"]["userInputMessage"]
                    ["userInputMessageContext"]["tools"];
                if choice["type"] == "none" {
                    assert!(tools.is_null());
                } else {
                    assert_eq!(tools.as_array().unwrap().len(), 1);
                    assert_eq!(tools[0]["toolSpecification"]["name"], "lookup");
                }
            }
        }
    }
}

#[tokio::test]
async fn unavailable_server_tools_preserve_client_names_and_respect_choice() {
    let f = fixture(Mode::Reply(&["done"])).await;
    let mut req = request_body(false, json!("auto"));
    req["tools"] = json!([
        {"type":"bash_code_execution_20250825","name":"server_bash"},
        {"type":"text_editor_code_execution_20250825","name":"server_editor"},
        {"type":"web_fetch","name":"remote_fetch"},
        {"name":"code_execution","input_schema":{"type":"object"}},
        {"type":"bash_20250124","name":"bash"},
        {"type":"text_editor_20250124","name":"editor"},
        {"type":"computer_20250124","name":"computer"}
    ]);
    assert_eq!(send(&f, false, req.clone()).await.status(), StatusCode::OK);
    {
        let bodies = f.bodies.lock();
        let tools = &bodies[0]["conversationState"]["currentMessage"]["userInputMessage"]["userInputMessageContext"]
            ["tools"];
        let names: Vec<_> = tools
            .as_array()
            .unwrap()
            .iter()
            .map(|t| t["toolSpecification"]["name"].as_str().unwrap())
            .collect();
        assert_eq!(names, ["code_execution", "bash", "editor", "computer"]);
    }
    req["tool_choice"] = json!({"type":"tool","name":"code_execution"});
    let mut parsed = serde_json::from_value(req.clone()).unwrap();
    let policy = super::super::tool_choice::ToolChoice::prepare(&mut parsed).unwrap();
    assert!(policy.accepts("code_execution", false));
    assert!(!policy.accepts("server_bash", false));
    req["tool_choice"] = json!("any");
    let mut parsed = serde_json::from_value(req).unwrap();
    let policy = super::super::tool_choice::ToolChoice::prepare(&mut parsed).unwrap();
    assert!(policy.accepts("bash", false));
    assert!(!policy.accepts("server_bash", false));
}

#[tokio::test]
async fn unavailable_server_tool_does_not_turn_mixed_search_into_direct_mcp() {
    for cc in [false, true] {
        let f = fixture(Mode::SearchSigned).await;
        let mut req = request_body(false, json!({"type":"auto"}));
        req["tools"] = json!([
            {"type":"web_fetch_20250910","name":"web_fetch"},
            {"type":"web_search_20250305","name":"web_search"}
        ]);
        let response = send(&f, cc, req).await;
        assert_eq!(response.status(), StatusCode::OK);
        assert!(
            body_string(response)
                .await
                .contains("web_search_tool_result")
        );
        let bodies = f.bodies.lock();
        assert_eq!(bodies.len(), 3);
        assert!(bodies[0]["conversationState"].is_object());
        assert!(!bodies[0].to_string().contains("web_fetch"));
    }
}

#[tokio::test]
async fn named_tool_and_single_call_apply_before_search_and_to_the_reply() {
    for cc in [true, false] {
        for stream in [true, false] {
            let f = fixture(Mode::ReplayedTool(r#"{"ratio":1.0,"n":2.0}"#)).await;
            let body = request_body(
                stream,
                json!({"type":"tool","name":"lookup","disable_parallel_tool_use":true}),
            );
            let response = send(&f, cc, body).await;
            assert_eq!(response.status(), StatusCode::OK);
            let body = body_string(response).await;
            if stream {
                let events = parse_sse(&body);
                let calls: Vec<_> = events
                    .iter()
                    .filter(|(_, e)| e["content_block"]["type"] == "tool_use")
                    .collect();
                assert_eq!(calls.len(), 1, "{body}");
                assert_eq!(calls[0].1["content_block"]["id"], "a");
                assert_eq!(events.last().unwrap().0, "message_stop");
            } else {
                let result: Value = serde_json::from_str(&body).unwrap();
                assert_eq!(result["content"].as_array().unwrap().len(), 1, "{body}");
                assert_eq!(result["content"][0]["id"], "a");
            }
            let bodies = f.bodies.lock();
            let tools = &bodies[0]["conversationState"]["currentMessage"]["userInputMessage"]["userInputMessageContext"]
                ["tools"];
            assert_eq!(tools.as_array().unwrap().len(), 1);
            assert_eq!(tools[0]["toolSpecification"]["name"], "lookup");
        }
    }
}

#[tokio::test]
async fn disabled_and_named_tools_never_leak_forbidden_calls() {
    for choice in [
        json!({"type":"none"}),
        json!({"type":"tool","name":"lookup"}),
    ] {
        for stream in [true, false] {
            let f = fixture(Mode::Tools).await;
            let resp = send(&f, false, request_body(stream, choice.clone())).await;
            let status = resp.status();
            let body = body_string(resp).await;
            if stream {
                assert!(
                    !body.contains("call_1") && !body.contains("message_stop"),
                    "{body}"
                );
                assert!(body.contains("event: error"), "{body}");
            } else {
                assert_eq!(status, StatusCode::BAD_GATEWAY, "{body}");
            }
            if choice["type"] == "none" {
                let bodies = f.bodies.lock();
                assert!(bodies[0].pointer("/conversationState/currentMessage/userInputMessage/userInputMessageContext/tools").is_none());
            }
        }
    }
    let f = fixture(Mode::Tools).await;
    let resp = send(
        &f,
        true,
        request_body(false, json!({"type":"tool","name":"unknown"})),
    )
    .await;
    assert_eq!(resp.status(), StatusCode::BAD_REQUEST);
    assert!(f.bodies.lock().is_empty());
}

#[tokio::test]
async fn disabled_tools_keep_history_pairs_and_signatures() {
    let f = fixture(Mode::Reply(&["done"])).await;
    let mut req = request_body(false, json!({"type":"none"}));
    req["thinking"] = json!({"type":"enabled","budget_tokens":1024});
    req["messages"] = json!([
        {"role":"user","content":"run"},
        {"role":"assistant","content":[
            {"type":"thinking","thinking":"check","signature":"original-signature"},
            {"type":"tool_use","name":"run","id":"previous","input":{}}]},
        {"role":"user","content":[{"type":"tool_result","tool_use_id":"previous","content":[
            {"type":"text","text":"RESULT-MARKER"},{"type":"tool_reference","tool_name":"lookup"}]}]}
    ]);
    let resp = send(&f, false, req).await;
    assert_eq!(resp.status(), StatusCode::OK);
    let bodies = f.bodies.lock();
    let state = &bodies[0]["conversationState"];
    let ctx = &state["currentMessage"]["userInputMessage"]["userInputMessageContext"];
    assert_eq!(ctx["toolResults"][0]["toolUseId"], "previous");
    assert!(ctx["toolResults"].to_string().contains("RESULT-MARKER"));
    assert_eq!(ctx["toolResults"][0]["content"][1]["tool_name"], "lookup");
    let tools = ctx["tools"].as_array().unwrap();
    assert_eq!(tools.len(), 2);
    assert!(tools.iter().all(|t| {
        t["toolSpecification"]["description"]
            .as_str()
            .unwrap()
            .contains("Unavailable")
    }));
    assert!(state["history"].to_string().contains("original-signature"));
}

#[tokio::test]
async fn any_requires_a_declared_tool_including_in_mixed_search() {
    for mixed in [false, true] {
        for stream in [false, true] {
            let f = fixture(Mode::Tools).await;
            let mut req = request_body(stream, json!({"type":"any"}));
            req["tools"]
                .as_array_mut()
                .unwrap()
                .retain(|t| t["name"] == "lookup" || (mixed && t["name"] == "web_search"));
            let resp = send(&f, false, req).await;
            let status = resp.status();
            let body = body_string(resp).await;
            assert!(
                !body.contains("call_1") && !body.contains("message_stop"),
                "{body}"
            );
            assert!(
                body.contains(super::super::tool_choice::VIOLATION),
                "{body}"
            );
            if !stream {
                assert_eq!(status, StatusCode::BAD_GATEWAY);
            }
            assert_eq!(f.calls.load(Ordering::Relaxed), 1);
        }
    }
}

#[tokio::test]
async fn openai_tool_selection_and_parallel_limits_reach_wire_and_response() {
    for chat in [true, false] {
        for none in [true, false] {
            let f = fixture(if none {
                Mode::Reply(&["done"])
            } else {
                Mode::ReplayedTool(r#"{"ratio":1.0,"n":2.0}"#)
            })
            .await;
            let tools: Vec<_> = ["run", "lookup"]
                .into_iter()
                .map(|name| {
                    let function =
                        json!({"type":"function","name":name,"parameters":{"type":"object"}});
                    if chat {
                        json!({"type":"function","function":function})
                    } else {
                        function
                    }
                })
                .collect();
            let choice = if none {
                json!("none")
            } else if chat {
                json!({"type":"function","function":{"name":"lookup"}})
            } else {
                json!({"type":"function","name":"lookup"})
            };
            let req = json!({"model":"gpt-5.6-sol","input":"hi","messages":[{"role":"user","content":"hi"}],
                "tools":tools,"tool_choice":choice,"parallel_tool_calls":false});
            let state = axum::extract::State(f.state.clone());
            let response = if chat {
                post_chat_completions(
                    state,
                    Extension(key()),
                    HeaderMap::new(),
                    Json(serde_json::from_value(req).unwrap()),
                )
                .await
            } else {
                post_responses(
                    state,
                    Extension(key()),
                    HeaderMap::new(),
                    Json(serde_json::from_value(req).unwrap()),
                )
                .await
            };
            let status = response.status();
            let result: Value = serde_json::from_str(&body_string(response).await).unwrap();
            assert_eq!(status, StatusCode::OK, "{result}");
            let bodies = f.bodies.lock();
            let wire = &bodies[0]["conversationState"]["currentMessage"]["userInputMessage"]["userInputMessageContext"]
                ["tools"];
            if none {
                assert!(wire.is_null(), "{wire}");
            } else {
                assert_eq!(wire.as_array().unwrap().len(), 1);
                assert_eq!(wire[0]["toolSpecification"]["name"], "lookup");
                let calls = if chat {
                    &result["choices"][0]["message"]["tool_calls"]
                } else {
                    &result["output"]
                };
                assert_eq!(calls.as_array().unwrap().len(), 1, "{result}");
            }
        }
    }
}

#[tokio::test]
async fn client_tool_round_is_not_replaced_by_final_json() {
    for stream in [false, true] {
        let mut req = request_body(stream, json!({"type":"tool","name":"run"}));
        req["output_config"] =
            json!({"format":{"type":"json_schema","schema":{"type":"object","required":["ok"]}}});
        let f = fixture(Mode::Tools).await;
        let body = body_string(send(&f, false, req.clone()).await).await;
        assert!(
            body.contains("call_1") && body.contains("tool_use") && body.contains("hello"),
            "{body}"
        );
        req["tool_choice"] = json!({"type":"none"});
        req["messages"].as_array_mut().unwrap().extend([
            json!({"role":"assistant","content":[{"type":"tool_use","name":"run","id":"call_1","input":{"command":"hello"}}]}),
            json!({"role":"user","content":[{"type":"tool_result","tool_use_id":"call_1","content":"done"}]})
        ]);
        let second = fixture(Mode::Reply(&[r#"result: {"ok":true}"#])).await;
        let body = body_string(send(&second, false, req).await).await;
        assert!(
            !body.contains("result:") && body.contains(r#"{\"ok\":true}"#),
            "{body}"
        );
    }
}

#[tokio::test]
async fn range_check_selects_last_valid_value_and_rejects_a_single_outlier() {
    for endpoint in ["messages", "cc"] {
        for stream in [false, true] {
            for (reply, valid) in [
                (&[r#"{"n":7} then {"n":99}"#][..], true),
                (&[r#"{"n":7} then {"n":10.000000"#, "0000000001}"][..], true),
                (&[r#"{"n":10.0000000000000001}"#][..], false),
                (&[r#"{"n":99}"#][..], false),
                (&["```json\n{\"n\":99}\n```"][..], false),
            ] {
                let f = fixture(Mode::Reply(reply)).await;
                let config = json!({"format":{"type":"json_schema","schema":{"type":"object","required":["n"],
                    "properties":{"n":{"type":"integer","minimum":1,"maximum":10}}}}});
                let resp =
                    goal_request(f.state.clone(), endpoint, stream, false, Some(config)).await;
                let status = resp.status();
                let body = body_string(resp).await;
                if valid {
                    let text = if stream {
                        sse_text(&parse_sse(&body))
                    } else {
                        serde_json::from_str::<Value>(&body).unwrap()["content"][0]["text"]
                            .as_str()
                            .unwrap()
                            .to_string()
                    };
                    assert_eq!(text, r#"{"n":7}"#, "{reply:?}");
                } else {
                    assert!(
                        body.contains(super::super::structured_rewrite::MISMATCH),
                        "{body}"
                    );
                    assert!(!body.contains("message_stop"));
                    if !stream {
                        assert_eq!(status, StatusCode::BAD_GATEWAY);
                    }
                }
            }
        }
    }
}
