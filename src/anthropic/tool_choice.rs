//! 本轮工具限制。请求筛选参考 chaogei 7aa41e1f，历史占位与响应检查参考 2ue a0f90b34。
use super::types::{MessagesRequest, Tool};
use serde_json::{Value, json};
use std::collections::HashSet;

pub(super) const VIOLATION: &str = "Upstream did not honor the requested tool choice";
pub(super) const MISSING_CALL: &str = "Upstream reported tool use without a tool call";

// tanu360/kiro-reverse-api 98183247d：仅在所有工具帧和可恢复的正文调用都处理完后判断。
pub(super) fn is_tool_stop(reason: Option<&str>) -> bool {
    reason.is_some_and(|reason| {
        matches!(
            reason
                .trim()
                .replace(['_', '-', ' '], "")
                .to_ascii_lowercase()
                .as_str(),
            "tooluse" | "toolcall" | "toolcalls"
        )
    })
}

// 按声明类型识别，不按工具名；客户端自有的同名工具仍可调用。
fn unavailable_server_tool(tool: &Tool) -> bool {
    let Some(kind) = tool.tool_type.as_deref() else {
        return false;
    };
    let kind = kind.trim();
    let family = kind
        .rsplit_once('_')
        .filter(|(_, date)| date.len() == 8 && date.bytes().all(|b| b.is_ascii_digit()))
        .map_or(kind, |(name, _)| name);
    matches!(
        family,
        "web_fetch" | "code_execution" | "bash_code_execution" | "text_editor_code_execution"
    )
}

#[derive(Clone, Debug, Default)]
pub(super) struct ToolChoice {
    disabled: bool,
    named: Option<String>,
    required: bool,
    single: bool,
    allowed: Option<HashSet<String>>,
    // 被筛掉的定义仍可由上一轮 ToolSearch 的结果引用，不能据此执行。
    pub(super) excluded: Vec<String>,
}

impl ToolChoice {
    pub fn parse(req: &MessagesRequest) -> Result<Self, &'static str> {
        let Some(raw) = &req.tool_choice else {
            return Ok(Self::default());
        };
        let kind = raw.as_str().or_else(|| raw["type"].as_str());
        let tools = req.tools.as_deref().unwrap_or_default();
        let mut choice = Self {
            single: raw["disable_parallel_tool_use"] == true,
            ..Self::default()
        };
        match kind {
            Some("none") => choice.disabled = true,
            Some("tool") => {
                let name = raw["name"]
                    .as_str()
                    .filter(|s| !s.trim().is_empty())
                    .ok_or("tool_choice requires a tool name")?;
                if !tools.iter().any(|t| t.name == name) {
                    return Err("tool_choice references an undeclared tool");
                }
                choice.named = Some(name.to_owned());
                choice.required = true;
            }
            Some("any" | "required") => {
                if tools.is_empty() {
                    return Err("tool_choice requires at least one tool");
                }
                choice.required = true;
            }
            Some("auto") => {}
            _ => return Err("Unsupported tool_choice"),
        }
        if choice.disabled || choice.named.is_some() {
            choice.excluded = tools
                .iter()
                .filter(|tool| choice.named.as_ref() != Some(&tool.name))
                .map(|tool| tool.name.clone())
                .collect();
        } else if choice.required || choice.single {
            choice.allowed = Some(tools.iter().map(|tool| tool.name.clone()).collect());
        }
        Ok(choice)
    }

    // 在判断纯搜索 / 混合搜索之前先筛选，禁用时不能触发 MCP。
    pub fn prepare(req: &mut MessagesRequest) -> Result<Self, &'static str> {
        let mut policy = Self::parse(req)?;
        if policy.disabled {
            req.tools = None;
        } else if let Some(tools) = &mut req.tools {
            if let Some(name) = &policy.named {
                tools.retain(|t| t.name == *name);
            }
            // Kiro-Go-Plus 拒绝无法执行的服务端工具；kiro-gateway2 保留混合请求中的可用工具。
            if tools.iter().any(unavailable_server_tool) {
                tools.retain(|tool| {
                    if unavailable_server_tool(tool) {
                        policy.excluded.push(tool.name.clone());
                        return false;
                    }
                    true
                });
                if tools.is_empty() {
                    return Err(
                        "Server-side code execution and web fetch are unavailable; use a client tool instead",
                    );
                }
                // 历史占位定义可能让上游仍尝试发起已移除的调用。
                policy.allowed = Some(tools.iter().map(|t| t.name.clone()).collect());
            }
        }
        Ok(policy)
    }

    // 原本是混合请求时，仍让模型决定是否搜索，不能把普通问题直接发给 MCP。
    pub fn allows_direct_search(&self) -> bool {
        self.excluded.is_empty() || self.named.is_some()
    }

    pub fn selected<'a>(&self, tools: Option<&'a [Tool]>) -> &'a [Tool] {
        let tools = tools.unwrap_or_default();
        if self.disabled {
            &[]
        } else if let Some(name) = &self.named {
            tools
                .iter()
                .find(|t| t.name == *name)
                .map_or(&[], std::slice::from_ref)
        } else {
            tools
        }
    }

    pub fn instruct(&self, text: &mut String, has_tools: bool) {
        if self.disabled && has_tools {
            text.push_str("\nDo not call any tools this turn. Prior tool calls are history only.");
        } else if has_tools {
            if self.required {
                text.push_str(
                    "\nUse a declared tool this turn. Do not call historical placeholders.",
                );
            }
            if self.single {
                text.push_str("\nCall at most one tool this turn.");
            }
        }
    }

    // 按还原后的客户端名称判断。历史占位定义即使出现在上游 tools 中也不可执行。
    pub fn accepts(&self, name: &str, already_called: bool) -> bool {
        !self.disabled
            && self.named.as_deref().is_none_or(|n| n == name)
            && self
                .allowed
                .as_ref()
                .is_none_or(|tools| tools.contains(name))
            && !(self.single && already_called)
    }

    pub fn search_completed(&mut self) {
        // 搜索已经满足本次必选要求。保留工具范围和每轮禁止并行的约束。
        self.required = false;
    }

    pub fn missing(&self, called: bool, stop: &str) -> bool {
        self.required && !called && matches!(stop, "end_turn" | "tool_use")
    }

    pub fn filter_blocks(&self, blocks: &mut Vec<Value>) -> bool {
        let mut called = false;
        blocks.retain(|b| {
            if b["type"] != "tool_use" {
                return true;
            }
            if !self.accepts(b["name"].as_str().unwrap_or_default(), called) {
                return false;
            }
            called = true;
            true
        });
        called
    }

    pub fn restrict_parallel(choice: &mut Option<Value>, parallel: bool) {
        if !parallel {
            let value = choice.get_or_insert_with(|| json!({"type":"auto"}));
            if value["type"] != "none" {
                value["disable_parallel_tool_use"] = json!(true);
            }
        }
    }
}
