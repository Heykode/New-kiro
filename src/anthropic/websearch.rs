//! WebSearch 工具处理模块
//!
//! 实现 Anthropic WebSearch 请求到 Kiro MCP 的转换和响应生成

use std::convert::Infallible;

use axum::{
    body::Body,
    http::{StatusCode, header},
    response::{IntoResponse, Json, Response},
};
use bytes::Bytes;
use futures::stream;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use uuid::Uuid;

use crate::admin::trace_db::TraceSink;

use super::stream::SseEvent;
use super::types::{ErrorResponse, MessagesRequest};

/// MCP 请求
#[derive(Debug, Serialize)]
pub struct McpRequest {
    pub id: String,
    pub jsonrpc: String,
    pub method: String,
    pub params: McpParams,
}

/// MCP 请求参数
#[derive(Debug, Serialize)]
pub struct McpParams {
    pub name: String,
    pub arguments: McpArguments,
}

/// MCP 参数
#[derive(Debug, Serialize)]
pub struct McpArguments {
    pub query: String,
}

/// MCP 响应
#[derive(Debug, Deserialize)]
#[allow(dead_code)]
pub struct McpResponse {
    pub error: Option<McpError>,
    pub id: String,
    pub jsonrpc: String,
    pub result: Option<McpResult>,
}

/// MCP 错误
#[derive(Debug, Deserialize)]
pub struct McpError {
    pub code: Option<i32>,
    pub message: Option<String>,
}

/// MCP 结果
#[derive(Debug, Deserialize)]
#[allow(dead_code)]
pub struct McpResult {
    pub content: Vec<McpContent>,
    #[serde(rename = "isError")]
    pub is_error: bool,
}

/// MCP 内容
#[derive(Debug, Deserialize)]
pub struct McpContent {
    #[serde(rename = "type")]
    pub content_type: String,
    pub text: String,
}

/// WebSearch 搜索结果
#[derive(Debug, Deserialize, Clone)]
#[allow(dead_code)]
pub struct WebSearchResults {
    pub results: Vec<WebSearchResult>,
    #[serde(rename = "totalResults")]
    pub total_results: Option<i32>,
    pub query: Option<String>,
    pub error: Option<String>,
}

/// 单个搜索结果
#[derive(Debug, Deserialize, Clone)]
#[allow(dead_code)]
pub struct WebSearchResult {
    pub title: String,
    pub url: String,
    pub snippet: Option<String>,
    #[serde(rename = "publishedDate")]
    pub published_date: Option<i64>,
    pub id: Option<String>,
    pub domain: Option<String>,
    #[serde(skip)]
    pub context: Option<String>,
    #[serde(rename = "maxVerbatimWordLimit")]
    pub max_verbatim_word_limit: Option<i32>,
    #[serde(rename = "publicDomain")]
    pub public_domain: Option<bool>,
}

pub(super) fn is_native_web_search_tool(t: &crate::anthropic::types::Tool) -> bool {
    t.name == "web_search"
        && t.tool_type
            .as_deref()
            .is_some_and(|typ| typ.starts_with("web_search_"))
}

/// max_uses 按对话轮次计。只回传工具结果或续传 assistant 时，需要扣除本轮历史搜索。
pub(super) fn search_limit(req: &MessagesRequest) -> Option<usize> {
    let mut left = req.tools.as_ref()?.iter()
        .filter(|tool| is_native_web_search_tool(tool))
        .filter_map(|tool| tool.max_uses)
        .min()?.max(0) as usize;
    for message in req.messages.iter().rev() {
        let blocks = message.content.as_array();
        match message.role.as_str() {
            "user" if !blocks.is_some_and(|items| {
                !items.is_empty() && items.iter().all(|b| b["type"] == "tool_result")
            }) => break,
            "assistant" => {
                let blocks = blocks.map(Vec::as_slice).unwrap_or_default();
                // 与 prepare_search 保持一致，网关拒绝的调用没有请求 MCP。
                let skipped: std::collections::HashSet<_> = blocks.iter()
                    .filter(|b| b["type"] == "web_search_tool_result"
                        && b["content"]["type"] == "web_search_tool_result_error"
                        && matches!(b["content"]["error_code"].as_str(),
                            Some("invalid_tool_input" | "max_uses_exceeded")))
                    .filter_map(|b| b["tool_use_id"].as_str())
                    .collect();
                for block in blocks {
                    if block["type"] == "server_tool_use" && block["name"] == "web_search"
                        && !block["id"].as_str().is_some_and(|id| skipped.contains(id))
                    {
                        left = left.saturating_sub(1);
                    }
                }
            }
            _ => {}
        }
    }
    Some(left)
}

// Ok(None) 表示执行了搜索但没有结果，不能与未发出请求的工具错误混淆。
pub(super) type SearchOutcome = Result<Option<WebSearchResults>, &'static str>;

pub(super) fn result_content(outcome: &SearchOutcome) -> Value {
    match outcome {
        Ok(results) => Value::Array(websearch_result_content(results)),
        Err(code) => json!({"type": "web_search_tool_result_error", "error_code": code}),
    }
}

/// 检查请求是否为纯 WebSearch 请求
///
/// 条件：tools 有且只有一个，且为 Anthropic 原生 web_search 工具。
pub fn has_web_search_tool(req: &MessagesRequest) -> bool {
    req.tools.as_ref().is_some_and(|tools| {
        tools.len() == 1 && tools.first().is_some_and(is_native_web_search_tool)
    })
}

/// Checks whether the request is a "mixed-tools set that contains web_search" case
///
/// Mutually exclusive with [`has_web_search_tool`]: that one is the pure single-tool fast path, while this one detects
/// the case where native web_search coexists with other tools (exec, etc.) - such a request falls onto the normal chat
/// path, where the upstream may return a tool_use with name=web_search, requiring the internal agentic loop.
pub(crate) fn has_web_search_among_tools(req: &MessagesRequest) -> bool {
    req.tools
        .as_ref()
        .is_some_and(|tools| tools.len() > 1 && tools.iter().any(is_native_web_search_tool))
}

/// 从消息中提取搜索查询
///
/// Claude Code 可能在查询前后附带独立的指令块。只认最后一条 user 消息中
/// 以固定前缀开头的显式查询；普通请求仍取第一个有效文本块。
pub fn extract_search_query(req: &MessagesRequest) -> Option<String> {
    const PREFIX: &str = "Perform a web search for the query:";
    let last_user = req.messages.iter().rev().find(|m| m.role == "user")?;
    let text = match &last_user.content {
        Value::String(s) => s.trim(),
        Value::Array(blocks) => {
            let mut texts = blocks
                .iter()
                .filter(|b| b["type"] == "text")
                .filter_map(|b| b["text"].as_str())
                .map(str::trim)
                .filter(|s| !s.is_empty());
            let first = texts.next()?;
            if first.starts_with(PREFIX) {
                first
            } else {
                texts.find(|s| s.starts_with(PREFIX)).unwrap_or(first)
            }
        }
        _ => return None,
    };
    let query = text.strip_prefix(PREFIX).unwrap_or(text).trim();
    (!query.is_empty()).then(|| query.to_owned())
}

/// 生成22位大小写字母和数字的随机字符串
fn generate_random_id_22() -> String {
    const CHARSET: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789";
    (0..22)
        .map(|_| {
            let idx = fastrand::usize(..CHARSET.len());
            CHARSET[idx] as char
        })
        .collect()
}

/// 生成8位小写字母和数字的随机字符串
fn generate_random_id_8() -> String {
    const CHARSET: &[u8] = b"abcdefghijklmnopqrstuvwxyz0123456789";
    (0..8)
        .map(|_| {
            let idx = fastrand::usize(..CHARSET.len());
            CHARSET[idx] as char
        })
        .collect()
}

/// 创建 MCP 请求
///
/// ID 格式: web_search_tooluse_{22位随机}_{毫秒时间戳}_{8位随机}
pub fn create_mcp_request(query: &str) -> (String, McpRequest) {
    let random_22 = generate_random_id_22();
    let timestamp = chrono::Utc::now().timestamp_millis();
    let random_8 = generate_random_id_8();

    let request_id = format!(
        "web_search_tooluse_{}_{}_{}",
        random_22, timestamp, random_8
    );

    // tool_use_id 使用相同格式
    let tool_use_id = format!(
        "srvtoolu_{}",
        Uuid::new_v4().to_string().replace('-', "")[..32].to_string()
    );

    let request = McpRequest {
        id: request_id,
        jsonrpc: "2.0".to_string(),
        method: "tools/call".to_string(),
        params: McpParams {
            name: "web_search".to_string(),
            arguments: McpArguments {
                query: query.to_string(),
            },
        },
    };

    (tool_use_id, request)
}

/// 解析 MCP 响应中的搜索结果
pub fn parse_search_results(mcp_response: &McpResponse) -> Option<WebSearchResults> {
    let result = mcp_response.result.as_ref()?;
    if result.is_error {
        return None;
    }
    let content = result.content.first()?;

    if content.content_type != "text" {
        return None;
    }

    let parsed: WebSearchResults = serde_json::from_str(&content.text).ok()?;
    parsed.error.as_deref().is_none_or(|e| e.trim().is_empty()).then_some(parsed)
}

/// 与 Anthropic 的 server_tool_use 流格式一致。纯搜索和混合工具必须发送相同的参数事件。
pub(super) fn search_input_events(index: i32, id: &str, query: &str) -> [SseEvent; 2] {
    [
        SseEvent::new(
            "content_block_start",
            json!({
                "type": "content_block_start", "index": index,
                "content_block": {
                    "type": "server_tool_use", "id": id, "name": "web_search", "input": {}
                }
            }),
        ),
        SseEvent::new(
            "content_block_delta",
            json!({
                "type": "content_block_delta", "index": index,
                "delta": {
                    "type": "input_json_delta",
                    "partial_json": json!({"query": query}).to_string()
                }
            }),
        ),
    ]
}

/// 生成 WebSearch SSE 事件序列
fn generate_websearch_events(
    model: &str,
    query: &str,
    tool_use_id: &str,
    search_results: SearchOutcome,
    input_tokens: i32,
) -> (Vec<SseEvent>, i32) {
    let mut events = Vec::new();
    let message_id = format!(
        "msg_{}",
        Uuid::new_v4().to_string().replace('-', "")[..24].to_string()
    );

    // 1. message_start
    events.push(SseEvent::new(
        "message_start",
        json!({
            "type": "message_start",
            "message": {
                "id": message_id,
                "type": "message",
                "role": "assistant",
                "model": model,
                "content": [],
                "stop_reason": null,
                "stop_sequence": null,
                "usage": {
                    "input_tokens": input_tokens,
                    "output_tokens": 0,
                    "cache_creation_input_tokens": 0,
                    "cache_read_input_tokens": 0
                }
            }
        }),
    ));

    // 这条路径没有调用模型，回包里的文字全是网关生成的；不替模型写
    // "I'll search for …" 这类它没说过的话，只给工具调用、结果和结果列表。

    events.extend(search_input_events(0, tool_use_id, query));

    // 3. content_block_stop (server_tool_use)
    events.push(SseEvent::new(
        "content_block_stop",
        json!({
            "type": "content_block_stop",
            "index": 0
        }),
    ));

    // 4. content_block_start (web_search_tool_result, index 1)
    // 官方 API 要求 tool_use_id 指向对应的 server_tool_use，AI SDK 等严格客户端缺了会解析失败
    let search_content = result_content(&search_results);

    events.push(SseEvent::new(
        "content_block_start",
        json!({
            "type": "content_block_start",
            "index": 1,
            "content_block": {
                "type": "web_search_tool_result",
                "tool_use_id": tool_use_id,
                "content": search_content
            }
        }),
    ));

    // 5. content_block_stop (web_search_tool_result)
    events.push(SseEvent::new(
        "content_block_stop",
        json!({
            "type": "content_block_stop",
            "index": 1
        }),
    ));

    let summary = search_results.as_ref()
        .map(|results| generate_search_summary(query, results))
        .unwrap_or_default();
    if !summary.is_empty() {
        // 6. content_block_start (text, index 2)
        events.push(SseEvent::new(
            "content_block_start",
            json!({
                "type": "content_block_start",
                "index": 2,
                "content_block": {
                    "type": "text",
                    "text": ""
                }
            }),
        ));

        // 7. content_block_delta (text_delta) - 搜索结果列表
        // 分块发送文本
        let chunk_size = 100;
        let mut chars = summary.chars();
        loop {
            let text: String = chars.by_ref().take(chunk_size).collect();
            if text.is_empty() {
                break;
            }
            events.push(SseEvent::new(
                "content_block_delta",
                json!({
                    "type": "content_block_delta",
                    "index": 2,
                    "delta": {
                        "type": "text_delta",
                        "text": text
                    }
                }),
            ));
        }
        for citation in listing_citations(&search_results) {
            events.push(super::websearch_loop::citation_event(2, citation));
        }

        // 8. content_block_stop (text)
        events.push(SseEvent::new(
            "content_block_stop",
            json!({
                "type": "content_block_stop",
                "index": 2
            }),
        ));
    }

    // 9. message_delta
    let output_tokens = (summary.len() as i32 + 3) / 4; // 简单估算
    events.push(SseEvent::new(
        "message_delta",
        json!({
            "type": "message_delta",
            "delta": {
                "stop_reason": "end_turn",
                "stop_sequence": null
            },
            "usage": {
                "output_tokens": output_tokens,
                "server_tool_use": {
                    "web_search_requests": usize::from(search_results.is_ok())
                }
            }
        }),
    ));

    // 10. message_stop
    events.push(SseEvent::new(
        "message_stop",
        json!({
            "type": "message_stop"
        }),
    ));

    (events, output_tokens)
}

/// 生成搜索结果列表文字（纯 WebSearch 回包的正文，也是 websearch_loop 回给上游的 tool_result）。
/// 只列结果，不加网关自己的评论或免责声明。
pub(crate) fn generate_search_summary(query: &str, results: &Option<WebSearchResults>) -> String {
    let mut summary = format!("Search results for \"{}\":\n\n", query);

    if let Some(results) = results {
        for (i, result) in results.results.iter().enumerate() {
            summary.push_str(&format!("{}. **{}**\n", i + 1, result.title));
            if let Some(ref snippet) = result.snippet {
                // 截断过长的摘要（安全处理 UTF-8 多字节字符）
                let truncated = match snippet.char_indices().nth(200) {
                    Some((idx, _)) => format!("{}...", &snippet[..idx]),
                    None => snippet.clone(),
                };
                summary.push_str(&format!("   {}\n", truncated));
            }
            summary.push_str(&format!("   Source: {}\n\n", result.url));
        }
    } else {
        summary.push_str("No results found.\n");
    }

    summary
}

fn websearch_result_content(search_results: &Option<WebSearchResults>) -> Vec<Value> {
    search_results
        .as_ref()
        .map(|results| {
            results
                .results
                .iter()
                .map(|result| {
                    let page_age = result.published_date.and_then(|ms| {
                        chrono::DateTime::from_timestamp_millis(ms)
                            .map(|dt| dt.format("%B %-d, %Y").to_string())
                    });
                    json!({
                        "type": "web_search_result",
                        "title": result.title,
                        "url": result.url,
                        "encrypted_content": result.context.as_ref().or(result.snippet.as_ref()).map(String::as_str).unwrap_or_default(),
                        "page_age": page_age
                    })
                })
                .collect()
        })
        .unwrap_or_default()
}

/// 直连 MCP 的正文逐条列出了过滤后的结果。只引用实际展示的摘要，
/// 并使用本轮 SearchPolicy 创建的记录标识，不把原始片段当作索引。
fn listing_citations(outcome: &SearchOutcome) -> Vec<Value> {
    let Ok(Some(results)) = outcome else {
        return Vec::new();
    };
    results
        .results
        .iter()
        .filter_map(|item| {
            let index = item.context.as_deref()?;
            let snippet = item.snippet.as_deref()?;
            super::search_policy::citation(&item.url, &item.title, index, snippet)
        })
        .collect()
}

fn build_websearch_content(
    query: &str,
    tool_use_id: &str,
    search_results: &SearchOutcome,
) -> Vec<Value> {
    let mut blocks = vec![
        json!({
            "id": tool_use_id,
            "type": "server_tool_use",
            "name": "web_search",
            "input": {"query": query}
        }),
        json!({
            "type": "web_search_tool_result",
            "tool_use_id": tool_use_id,
            "content": result_content(search_results)
        }),
    ];
    if let Ok(results) = search_results {
        let mut text = json!({"type": "text", "text": generate_search_summary(query, results)});
        let citations = listing_citations(search_results);
        if !citations.is_empty() {
            text["citations"] = Value::Array(citations);
        }
        blocks.push(text);
    }
    blocks
}

fn finish_mcp_call(
    result: anyhow::Result<WebSearchResults>,
) -> Result<Option<WebSearchResults>, Response> {
    match result {
        Ok(results) => Ok(Some(results)),
        Err(error) if is_no_results_mcp_error(&error) => Ok(None),
        Err(error) => {
            tracing::warn!("MCP API 调用失败: {}", error);
            Err(super::handlers::map_provider_error(error))
        }
    }
}

pub(super) struct DirectSearchResult {
    query: String,
    tool_use_id: String,
    search_results: SearchOutcome,
}

/// 直搜没有模型计量帧。用响应本身的摘要估算量结算，流式只在发出 usage 时提交成功。
pub(super) fn render_websearch_response(
    stream_response: bool,
    model: &str,
    result: DirectSearchResult,
    input_tokens: i32,
    stops: super::stop_sequence::Stops,
    mut settlement: super::websearch_loop::WebSearchUsageSettlement,
) -> Response {
    let DirectSearchResult { query, tool_use_id, search_results } = result;
    if stream_response {
        let (events, output_tokens) =
            generate_websearch_events(model, &query, &tool_use_id, search_results, input_tokens);
        let mut filter = super::stop_sequence::Filter::new(stops);
        let events = filter.apply(events);
        let stop_reason = if filter.matched.is_some() { "stop_sequence" } else { "end_turn" };
        let stream = stream::iter(events.into_iter().map(move |event| {
            settlement.observe_direct_event(&event);
            if event.event == "message_delta" {
                settlement.finish_direct(output_tokens, stop_reason);
            }
            Ok::<_, Infallible>(Bytes::from(event.to_sse_string()))
        }));
        Response::builder()
            .status(StatusCode::OK)
            .header(header::CONTENT_TYPE, "text/event-stream")
            .header(header::CACHE_CONTROL, "no-cache")
            .header("x-accel-buffering", "no")
            .header(header::CONNECTION, "keep-alive")
            .body(Body::from_stream(stream))
            .unwrap()
    } else {
        let mut content = build_websearch_content(&query, &tool_use_id, &search_results);
        let summary = content.last().and_then(|block| block["text"].as_str()).unwrap_or("");
        let output_tokens = (summary.len() as i32 + 3) / 4;
        let matched = stops.truncate(&mut content);
        let stop_reason = if matched.is_some() { "stop_sequence" } else { "end_turn" };
        settlement.finish_direct(output_tokens, stop_reason);
        super::websearch_loop::render_json(
            model,
            content,
            stop_reason,
            matched.as_deref(),
            crate::kiro::model::events::TokenUsage {
                uncached_input_tokens: input_tokens,
                output_tokens,
                cache_read_input_tokens: 0,
                cache_write_input_tokens: 0,
            },
            "",
            None,
        )
    }
}

/// 直接搜索只调用 MCP，使用外层请求的追踪 ID 关联成本和最终凭据。
pub(super) async fn prepare_direct_search(
    provider: &crate::kiro::provider::KiroProvider,
    payload: &MessagesRequest,
    policy: &super::search_policy::SearchPolicy,
    group: Option<&str>,
    tracer: &dyn TraceSink,
) -> Result<DirectSearchResult, Response> {
    // 1. 提取搜索查询
    let query = match extract_search_query(payload) {
        Some(q) => q,
        None => {
            return Err((
                StatusCode::BAD_REQUEST,
                Json(ErrorResponse::new(
                    "invalid_request_error",
                    "无法从消息中提取搜索查询",
                )),
            )
                .into_response());
        }
    };

    tracing::info!(query = %query, "处理 WebSearch 请求");

    // 2. 创建 MCP 请求
    let (tool_use_id, mcp_request) = create_mcp_request(&policy.query(&query));

    // 3. 纯搜索只调用一次 MCP，同样遵守请求上限。
    let search_results = if search_limit(payload) == Some(0) {
        Err("max_uses_exceeded")
    } else {
        match finish_mcp_call(call_mcp_api(provider, &mcp_request, Some(tracer), group).await) {
            Ok(mut results) => {
                if let Some(found) = &mut results {
                    policy.process(&query, found);
                }
                Ok(results)
            }
            Err(response) => return Err(response),
        }
    };

    Ok(DirectSearchResult { query, tool_use_id, search_results })
}

/// 调用 Kiro MCP API
pub(crate) async fn call_mcp_api(
    provider: &crate::kiro::provider::KiroProvider,
    request: &McpRequest,
    sink: Option<&dyn TraceSink>,
    group: Option<&str>,
) -> anyhow::Result<WebSearchResults> {
    let request_body = serde_json::to_string(request)?;
    provider.call_mcp_with_trace(
        &request_body,
        sink,
        group,
        |body| parse_mcp_response(body, &request.id),
        is_no_results_mcp_error,
    ).await
}

fn parse_mcp_response(body: &str, expected_id: &str) -> anyhow::Result<WebSearchResults> {
    let mcp_response: McpResponse = serde_json::from_str(body)
        .map_err(|_| anyhow::anyhow!("MCP error: malformed response"))?;
    anyhow::ensure!(mcp_response.jsonrpc == "2.0" && mcp_response.id == expected_id,
        "MCP error: response version or request ID mismatch");
    if let Some(ref error) = mcp_response.error {
        anyhow::bail!(
            "MCP error: {} - {}",
            error.code.unwrap_or(-1),
            error.message.as_deref().unwrap_or("Unknown error")
        );
    }

    parse_search_results(&mcp_response)
        .ok_or_else(|| anyhow::anyhow!("MCP error: failed tool call or invalid search results"))
}

pub(crate) fn is_no_results_mcp_error(error: &anyhow::Error) -> bool {
    error.to_string().trim() == "MCP error: -32602 - Tool returned no results"
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_mcp_rate_limit_is_not_converted_to_empty_results() {
        let error = crate::kiro::error::UpstreamRateLimitError::new(Some("60".to_string()));
        let response = finish_mcp_call(Err(error.into())).unwrap_err();

        assert_eq!(response.status(), StatusCode::TOO_MANY_REQUESTS);
        assert_eq!(response.headers().get(header::RETRY_AFTER).unwrap(), "60");
    }

    #[test]
    fn parse_mcp_response_rejects_json_rpc_errors() {
        let error = parse_mcp_response(
            r#"{"jsonrpc":"2.0","id":"1","error":{"code":-32603,"message":"search failed"}}"#, "1",
        )
        .unwrap_err();

        assert_eq!(error.to_string(), "MCP error: -32603 - search failed");
    }

    #[test]
    fn parse_mcp_response_rejects_malformed_bodies() {
        assert!(parse_mcp_response("not-json", "1").is_err());
    }

    #[test]
    fn search_does_not_treat_a_wrong_envelope_or_invalid_payload_as_no_results() {
        let valid = json!({"jsonrpc":"2.0","id":"x","result":{
            "isError":false, "content":[{"type":"text","text":r#"{"results":[]}"#}]
        }});
        for (pointer, bad) in [
            ("/id",json!("other")), ("/jsonrpc",json!("1.0")),
            ("/result/isError",json!(true)), ("/result/content",json!([])),
            ("/result/content/0/type",json!("image")),
            ("/result/content/0/text",json!(r#"{"results":[],"error":"failed"}"#)),
            ("/result/content/0/text",json!("{")),
        ] {
            let mut body = valid.clone();
            *body.pointer_mut(pointer).unwrap() = bad;
            let error = parse_mcp_response(&body.to_string(),"x").unwrap_err();
            assert!(!is_no_results_mcp_error(&error));
        }
        let empty = json!({"jsonrpc":"2.0","id":"x","error":{
            "code":-32602,"message":"Tool returned no results"
        }});
        assert!(finish_mcp_call(parse_mcp_response(&empty.to_string(),"x")).unwrap().is_none());
    }

    #[test]
    fn parse_mcp_response_accepts_successful_results() {
        let response = parse_mcp_response(
            r#"{"jsonrpc":"2.0","id":"1","error":null,"result":{"content":[{"type":"text","text":"{\"results\":[]}"}],"isError":false}}"#, "1",
        )
        .unwrap();

        assert!(response.results.is_empty());
    }

    #[tokio::test]
    async fn test_non_stream_websearch_response_is_json() {
        let state = crate::anthropic::middleware::AppState::new(false, Default::default());
        let hook = crate::anthropic::handlers::UsageRecordHook::from_state(
            &state, 0, None, "claude-sonnet-4".into(),
        );
        let response = render_websearch_response(
            false,
            "claude-sonnet-4",
            DirectSearchResult {
                query: "rust".into(),
                tool_use_id: "srvtoolu_test".into(),
                search_results: Ok(None),
            },
            12,
            Default::default(),
            crate::anthropic::websearch_loop::WebSearchUsageSettlement::without_trace(hook),
        );

        assert_eq!(response.status(), StatusCode::OK);
        assert_eq!(
            response.headers().get(header::CONTENT_TYPE).unwrap(),
            "application/json"
        );
        let body = axum::body::to_bytes(response.into_body(), usize::MAX)
            .await
            .unwrap();
        let body: Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(body["type"], "message");
        assert_eq!(body["usage"]["server_tool_use"]["web_search_requests"], 1);
        assert_eq!(body["stop_reason"], "end_turn");
        assert!(
            body["content"].as_array().unwrap().iter().any(|block| {
                block["type"] == "server_tool_use" && block["name"] == "web_search"
            })
        );
    }

    #[test]
    fn search_limit_counts_tool_continuations_until_new_user_content() {
        let mut body = json!({
            "model":"test", "tools":[{"type":"web_search_20250305","name":"web_search","max_uses":2}],
            "messages":[
                {"role":"user","content":"new query"},
                {"role":"assistant","content":[
                    {"type":"server_tool_use","name":"web_search","id":"a"},
                    {"type":"web_search_tool_result","tool_use_id":"a","content":[]},
                    {"type":"server_tool_use","name":"web_search","id":"bad"},
                    {"type":"web_search_tool_result","tool_use_id":"bad","content":{
                        "type":"web_search_tool_result_error","error_code":"invalid_tool_input"
                    }},
                    {"type":"tool_use","name":"web_search","id":"b"}
                ]}
            ]
        });
        let left = |request: &Value| search_limit(&serde_json::from_value(request.clone()).unwrap());
        assert_eq!(left(&body), Some(1));
        body["messages"].as_array_mut().unwrap().push(
            json!({"role":"user","content":[{"type":"tool_result","tool_use_id":"b","content":"done"}]})
        );
        assert_eq!(left(&body), Some(1));
        body["messages"][2]["content"].as_array_mut().unwrap().push(json!({"type":"text","text":"new"}));
        assert_eq!(left(&body), Some(2));
    }

    #[test]
    fn limited_search_has_an_error_without_fabricated_text_or_usage() {
        let result = Err("max_uses_exceeded");
        let content = build_websearch_content("query", "id", &result);
        assert_eq!(content.len(), 2);
        assert_eq!(content[1]["content"]["type"], "web_search_tool_result_error");
        let (events, _) = generate_websearch_events("m", "query", "id", result, 1);
        assert_eq!(events[4].data["content_block"], content[1]);
        assert!(events.iter().all(|event| event.data["delta"]["type"] != "text_delta"));
        let delta = events.iter().find(|event| event.event == "message_delta").unwrap();
        assert_eq!(delta.data["usage"]["server_tool_use"]["web_search_requests"], 0);
    }

    #[test]
    fn test_has_web_search_tool_only_one() {
        use crate::anthropic::types::{Message, Tool};

        let req = MessagesRequest {
            stop_sequences: None,
            model: "claude-sonnet-4".to_string(),
            max_tokens: 1024,
            messages: vec![Message {
                clear_at: None,
                role: "user".to_string(),
                content: serde_json::json!("test"),
            }],
            stream: true,
            system: None,
            tools: Some(vec![Tool {
                tool_type: Some("web_search_20250305".to_string()),
                name: "web_search".to_string(),
                description: String::new(),
                input_schema: Default::default(),
                max_uses: Some(8),
                allowed_domains: None,
                blocked_domains: None,
                cache_control: None,
            }]),
            tool_choice: None,
            thinking: None,
            output_config: None,
            metadata: None,
            cache_control: None,
        };

        assert!(has_web_search_tool(&req));
    }

    #[test]
    fn test_has_web_search_tool_multiple_tools() {
        use crate::anthropic::types::{Message, Tool};

        let req = MessagesRequest {
            stop_sequences: None,
            model: "claude-sonnet-4".to_string(),
            max_tokens: 1024,
            messages: vec![Message {
                clear_at: None,
                role: "user".to_string(),
                content: serde_json::json!("test"),
            }],
            stream: true,
            system: None,
            tools: Some(vec![
                Tool {
                    tool_type: Some("web_search_20250305".to_string()),
                    name: "web_search".to_string(),
                    description: String::new(),
                    input_schema: Default::default(),
                    max_uses: Some(8),
                    allowed_domains: None,
                    blocked_domains: None,
                    cache_control: None,
                },
                Tool {
                    tool_type: None,
                    name: "other_tool".to_string(),
                    description: "Other tool".to_string(),
                    input_schema: Default::default(),
                    max_uses: None,
                    allowed_domains: None,
                    blocked_domains: None,
                    cache_control: None,
                },
            ]),
            tool_choice: None,
            thinking: None,
            output_config: None,
            metadata: None,
            cache_control: None,
        };

        // 多个工具时不应该被识别为纯 websearch 请求
        assert!(!has_web_search_tool(&req));
        assert!(has_web_search_among_tools(&req));
    }

    #[test]
    fn test_regular_tool_named_web_search_does_not_trigger_native_websearch() {
        use crate::anthropic::types::{Message, Tool};

        let req = MessagesRequest {
            stop_sequences: None,
            model: "claude-sonnet-4".to_string(),
            max_tokens: 1024,
            messages: vec![Message {
                clear_at: None,
                role: "user".to_string(),
                content: serde_json::json!("test"),
            }],
            stream: true,
            system: None,
            tools: Some(vec![
                Tool {
                    tool_type: None,
                    name: "web_search".to_string(),
                    description: "Regular client-side search tool".to_string(),
                    input_schema: Default::default(),
                    max_uses: None,
                    allowed_domains: None,
                    blocked_domains: None,
                    cache_control: None,
                },
                Tool {
                    tool_type: None,
                    name: "other_tool".to_string(),
                    description: "Other tool".to_string(),
                    input_schema: Default::default(),
                    max_uses: None,
                    allowed_domains: None,
                    blocked_domains: None,
                    cache_control: None,
                },
            ]),
            tool_choice: None,
            thinking: None,
            output_config: None,
            metadata: None,
            cache_control: None,
        };

        // A regular client-defined tool can be named web_search, but only
        // Anthropic's native web search tool has type=web_search_*.
        assert!(!has_web_search_tool(&req));
        assert!(!has_web_search_among_tools(&req));
    }

    #[test]
    fn direct_search_uses_explicit_query_inside_latest_user_turn() {
        let query = |content: Value| {
            let req = serde_json::from_value(json!({
                "model":"test","max_tokens":256,
                "messages":[
                    {"role":"user","content":"Perform a web search for the query: old"},
                    {"role":"assistant","content":"previous answer"},
                    {"role":"user","content":content}
                ]
            }))
            .unwrap();
            extract_search_query(&req)
        };
        assert_eq!(
            query(json!([
                {"type":"text","text":"Use the search tool."},
                {"type":"tool_result","content":"Perform a web search for the query: ignored"},
                {"type":"text","text":"  Perform a web search for the query:上海 天气  "},
                {"type":"text","text":"Show sources."}
            ]))
            .as_deref(),
            Some("上海 天气")
        );
        assert_eq!(
            query(json!("  Perform a web search for the query:   ")),
            None
        );
        assert_eq!(
            query(json!([{"type":"text","text":"  "},{"type":"image"}])),
            None
        );
        assert_eq!(
            query(json!([
                {"type":"text","text":"ordinary query"}, {"type":"text","text":"other text"}
            ]))
            .as_deref(),
            Some("ordinary query")
        );
    }

    #[test]
    fn direct_search_skips_uncitable_hits_and_keeps_unicode_text_intact() {
        use super::super::search_policy::{SearchHistory, SearchPolicy};

        let snippet = "中文🌏".repeat(80);
        let mut results: WebSearchResults = serde_json::from_value(json!({"results":[
            {"title":"Valid","url":"https://example.org/a","snippet":snippet},
            {"title":"Empty","url":"https://example.org/b","snippet":"  "},
            {"title":"Missing","url":"https://example.org/c"},
            {"title":"Invalid","url":"not a URL","snippet":"not a source"}
        ]}))
        .unwrap();
        let policy = SearchPolicy::new(None, &SearchHistory::default(), 1, None).unwrap();
        policy.process("query", &mut results);
        let result = Ok(Some(results));
        let blocks = build_websearch_content("query", "id", &result);
        let citations = blocks[2]["citations"].as_array().unwrap();
        assert_eq!(citations.len(), 1);
        assert_eq!(citations[0]["cited_text"], "中文🌏".repeat(50));
        let (events, _) = generate_websearch_events("m", "query", "id", result, 1);
        let text: String = events
            .iter()
            .filter_map(|e| e.data["delta"]["text"].as_str())
            .collect();
        assert_eq!(blocks[2]["text"], text);
        assert!(text.contains(citations[0]["cited_text"].as_str().unwrap()));
    }

    #[test]
    fn test_extract_search_query_with_prefix() {
        use crate::anthropic::types::Message;

        let req = MessagesRequest {
            stop_sequences: None,
            model: "claude-sonnet-4".to_string(),
            max_tokens: 1024,
            messages: vec![Message {
                clear_at: None,
                role: "user".to_string(),
                content: serde_json::json!([{
                    "type": "text",
                    "text": "Perform a web search for the query: rust latest version 2026"
                }]),
            }],
            stream: true,
            system: None,
            tools: None,
            tool_choice: None,
            thinking: None,
            output_config: None,
            metadata: None,
            cache_control: None,
        };

        let query = extract_search_query(&req);
        // 前缀应该被去除
        assert_eq!(query, Some("rust latest version 2026".to_string()));
    }

    #[test]
    fn test_extract_search_query_plain_text() {
        use crate::anthropic::types::Message;

        let req = MessagesRequest {
            stop_sequences: None,
            model: "claude-sonnet-4".to_string(),
            max_tokens: 1024,
            messages: vec![Message {
                clear_at: None,
                role: "user".to_string(),
                content: serde_json::json!("What is the weather today?"),
            }],
            stream: true,
            system: None,
            tools: None,
            tool_choice: None,
            thinking: None,
            output_config: None,
            metadata: None,
            cache_control: None,
        };

        let query = extract_search_query(&req);
        assert_eq!(query, Some("What is the weather today?".to_string()));
    }

    #[test]
    fn test_create_mcp_request() {
        let (tool_use_id, request) = create_mcp_request("test query");

        assert!(tool_use_id.starts_with("srvtoolu_"));
        assert_eq!(request.jsonrpc, "2.0");
        assert_eq!(request.method, "tools/call");
        assert_eq!(request.params.name, "web_search");
        assert_eq!(request.params.arguments.query, "test query");

        // 验证 ID 格式: web_search_tooluse_{22位}_{时间戳}_{8位}
        assert!(request.id.starts_with("web_search_tooluse_"));
    }

    #[test]
    fn test_mcp_request_id_format() {
        let (_, request) = create_mcp_request("test");

        // 格式: web_search_tooluse_{22位}_{毫秒时间戳}_{8位}
        let id = &request.id;
        assert!(id.starts_with("web_search_tooluse_"));

        let suffix = &id["web_search_tooluse_".len()..];
        let parts: Vec<&str> = suffix.split('_').collect();
        assert_eq!(parts.len(), 3, "应该有3个部分: 22位随机_时间戳_8位随机");

        // 第一部分: 22位大小写字母和数字
        assert_eq!(parts[0].len(), 22);
        assert!(parts[0].chars().all(|c| c.is_ascii_alphanumeric()));

        // 第二部分: 毫秒时间戳
        assert!(parts[1].parse::<i64>().is_ok());

        // 第三部分: 8位小写字母和数字
        assert_eq!(parts[2].len(), 8);
        assert!(
            parts[2]
                .chars()
                .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit())
        );
    }

    #[test]
    fn test_parse_search_results() {
        let response = McpResponse {
            error: None,
            id: "test_id".to_string(),
            jsonrpc: "2.0".to_string(),
            result: Some(McpResult {
                content: vec![McpContent {
                    content_type: "text".to_string(),
                    text: r#"{"results":[{"title":"Test","url":"https://example.com","snippet":"Test snippet"}],"totalResults":1}"#.to_string(),
                }],
                is_error: false,
            }),
        };

        let results = parse_search_results(&response);
        assert!(results.is_some());
        let results = results.unwrap();
        assert_eq!(results.results.len(), 1);
        assert_eq!(results.results[0].title, "Test");
    }

    #[test]
    fn test_generate_search_summary() {
        let results = WebSearchResults {
            results: vec![WebSearchResult {
                title: "Test Result".to_string(),
                url: "https://example.com".to_string(),
                snippet: Some("This is a test snippet".to_string()),
                published_date: None,
                id: None,
                domain: None,
                context: None,
                max_verbatim_word_limit: None,
                public_domain: None,
            }],
            total_results: Some(1),
            query: Some("test".to_string()),
            error: None,
        };

        let summary = generate_search_summary("test", &Some(results));

        assert!(summary.contains("Test Result"));
        assert!(summary.contains("https://example.com"));
        assert!(summary.contains("This is a test snippet"));
    }

    #[test]
    fn web_search_tool_result_references_server_tool_use_id() {
        let (events, _) = generate_websearch_events("claude-sonnet-4.5", "q", "srvtoolu_abc", Ok(None), 1);
        assert_eq!(events[1].data["content_block"]["input"], json!({}));
        assert_eq!(events[2].data["delta"]["type"], "input_json_delta");
        assert_eq!(events[2].data["delta"]["partial_json"], r#"{"query":"q"}"#);
        assert_eq!(events[3].event, "content_block_stop");
        let result_block = events
            .iter()
            .find(|e| e.data["content_block"]["type"] == "web_search_tool_result")
            .expect("web_search_tool_result block");
        assert_eq!(result_block.data["content_block"]["tool_use_id"], "srvtoolu_abc");

        let content = build_websearch_content("q", "srvtoolu_abc", &Ok(None));
        let block = content
            .iter()
            .find(|b| b["type"] == "web_search_tool_result")
            .expect("web_search_tool_result block");
        assert_eq!(block["tool_use_id"], "srvtoolu_abc");
    }

    // ---- fix-req L8：查询取最后一条 user，网关不替模型写话 ----
    #[test]
    fn fixreq_l8_query_comes_from_last_user_message() {
        let req: MessagesRequest = serde_json::from_value(json!({
            "model": "claude-sonnet-4",
            "max_tokens": 1024,
            "messages": [
                {"role": "user", "content": "first question"},
                {"role": "assistant", "content": [{"type": "text", "text": "answer"}]},
                {"role": "user", "content": [
                    {"type": "text", "text": "Perform a web search for the query: rust 1.90 release"}
                ]}
            ]
        }))
        .unwrap();
        assert_eq!(extract_search_query(&req).as_deref(), Some("rust 1.90 release"));
    }

    #[test]
    fn fixreq_l8_no_fabricated_assistant_text() {
        let content = build_websearch_content("q", "srvtoolu_x", &Ok(None));
        assert!(
            !content
                .iter()
                .filter_map(|b| b["text"].as_str())
                .any(|t| t.contains("I'll search for")),
            "{content:?}"
        );
        assert!(!generate_search_summary("q", &None).contains("Please note"));

        let (events, _) = generate_websearch_events("m", "q", "srvtoolu_x", Ok(None), 1);
        assert!(!events.iter().any(|e| e.data.to_string().contains("I'll search for")));
        let starts: Vec<(i64, String)> = events
            .iter()
            .filter(|e| e.data["type"] == "content_block_start")
            .map(|e| {
                (
                    e.data["index"].as_i64().unwrap(),
                    e.data["content_block"]["type"].as_str().unwrap().to_string(),
                )
            })
            .collect();
        assert_eq!(
            starts,
            vec![
                (0, "server_tool_use".to_string()),
                (1, "web_search_tool_result".to_string()),
                (2, "text".to_string()),
            ]
        );
    }
}
