//! 按上游事件顺序组装非流式内容。文字、工具和加密思考都是签名的分界。
use crate::admin::trace_db::returned_thinking_mode as rtm;
use crate::kiro::model::events::{ReasoningContentEvent, ToolUseXmlLeakFilter};
use serde_json::{Value, json};
use super::stream::ToolJsonAccumulatorError;

/// 仅清空思考正文，原生签名、加密块和工具参数都必须原样返回。
pub(super) fn omit_thinking_text(blocks: &mut [Value]) {
    // 完整的前导标签已由 flush_text 拆块。只在第一块检查可能被截断的标签。
    if let Some(first) = blocks.first_mut()
        && first["type"] == "text"
        && let Value::String(text) = &mut first["text"]
    {
        super::stream::omit_initial_thinking(text);
    }
    for block in blocks {
        if block["type"] == "thinking" {
            block["thinking"] = json!("");
        }
    }
}

#[derive(Default)]
pub(super) struct Content<'a> {
    model: &'a str,
    enabled: bool,
    blocks: Vec<Value>,
    tool_positions: std::collections::HashMap<String, usize>,
    text: String,
    filter: ToolUseXmlLeakFilter,
    visible: bool,
    thinking: String,
    signature: String,
    native: bool,
    native_chars: u64,
    redacted_chars: u64,
    tag_chars: u64,
}

impl<'a> Content<'a> {
    pub fn new(model: &'a str, enabled: bool) -> Self {
        Self {
            model,
            enabled,
            ..Default::default()
        }
    }

    pub fn has_visible_text(&self) -> bool {
        self.visible
    }

    pub fn text(&mut self, text: &str) {
        self.visible |= !text.trim().is_empty();
        let filtered = self.filter.filter(text);
        if !filtered.is_empty() {
            self.flush_thinking();
            self.text.push_str(&filtered);
        }
    }

    pub fn reasoning(&mut self, event: ReasoningContentEvent) {
        let text = event.text.as_deref().unwrap_or_default();
        let signature = event.signature.as_deref().unwrap_or_default();
        let redacted = event.redacted_content.as_deref().unwrap_or_default();
        self.native_chars += text.chars().count() as u64;
        self.redacted_chars += redacted.chars().count() as u64;
        if !self.enabled || (text.is_empty() && signature.is_empty() && redacted.is_empty()) {
            return;
        }
        self.flush_text();
        self.thinking.push_str(text);
        self.signature.push_str(signature);
        if !redacted.is_empty() {
            self.flush_thinking();
            self.blocks
                .push(json!({"type":"redacted_thinking","data":redacted}));
        }
    }

    // 工具参数可能分成多帧，第一帧就需要截断上一块的签名。
    pub fn tool_boundary(&mut self) {
        self.flush_thinking();
        self.flush_text();
    }

    pub fn tool(&mut self, block: Value) -> Result<(), ToolJsonAccumulatorError> {
        self.tool_boundary();
        // 只比较本轮已拼完的工具块，不能按参数分片或工具名去重。
        if let Some(id) = block["id"].as_str().filter(|id| !id.is_empty()) {
            if let Some(&pos) = self.tool_positions.get(id) {
                if self.blocks[pos] == block {
                    return Ok(());
                }
                return Err(ToolJsonAccumulatorError::ConflictingCall {
                    tool_use_id: id.to_owned(),
                });
            }
            self.tool_positions.insert(id.to_owned(), self.blocks.len());
        }
        self.blocks.push(block);
        Ok(())
    }

    fn flush_thinking(&mut self) {
        if self.thinking.is_empty() && self.signature.trim().is_empty() {
            self.signature.clear();
            return;
        }
        self.native = true;
        let text = std::mem::take(&mut self.thinking);
        let mut signature = std::mem::take(&mut self.signature);
        if signature.trim().is_empty() {
            signature = super::signature::for_text(self.model, &text);
        }
        self.blocks
            .push(json!({"type":"thinking","thinking":text,"signature":signature}));
    }

    fn flush_text(&mut self) {
        if self.text.is_empty() {
            return;
        }
        let mut text = std::mem::take(&mut self.text);
        if self.enabled && self.blocks.is_empty() {
            let (thinking, remaining) = super::stream::extract_thinking_from_complete_text(&text);
            if let Some(thinking) = thinking {
                self.tag_chars = thinking.chars().count() as u64;
                let signature = super::signature::for_text(self.model, &thinking);
                self.blocks
                    .push(json!({"type":"thinking","thinking":thinking,"signature":signature}));
            }
            text = remaining;
        }
        if !text.trim().is_empty() {
            self.blocks.push(json!({"type":"text","text":text}));
        }
    }

    pub fn finish(mut self) -> (Vec<Value>, &'static str, u64) {
        self.flush_thinking();
        self.text.push_str(&self.filter.finish());
        self.flush_text();
        let chars = self.native_chars + self.redacted_chars + self.tag_chars;
        let mode = if self.native {
            rtm::NATIVE
        } else if !self.enabled && chars > 0 {
            rtm::SUPPRESSED
        } else if self.redacted_chars > 0 {
            rtm::REDACTED
        } else if self.tag_chars > 0 {
            rtm::TAG
        } else {
            rtm::NONE
        };
        (self.blocks, mode, chars)
    }
}
