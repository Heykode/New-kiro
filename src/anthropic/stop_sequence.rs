//! Kiro 没有请求级 stop_sequences；只在可见正文上匹配，保持真实用量与工具参数。
use super::stream::SseEvent;
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet};

#[derive(Clone, Debug, Default)]
pub(super) struct Stops(Vec<String>);

impl Stops {
    pub fn new(raw: &[String]) -> Result<Self, &'static str> {
        // 限制逐片匹配的开销，不接受可放大 CPU/内存的无界列表。
        if raw.len() > 32 || raw.iter().map(String::len).sum::<usize>() > 4096 {
            return Err("stop_sequences exceeds 32 entries or 4096 bytes");
        }
        let mut values = raw.to_vec();
        values.retain(|s| !s.is_empty());
        values.sort();
        values.dedup();
        Ok(Self(values))
    }

    pub fn enabled(&self) -> bool {
        !self.0.is_empty()
    }

    // 与 2UE 相同：起点最早，同位置取最长。
    fn hit(&self, text: &str) -> Option<(usize, &str)> {
        self.0
            .iter()
            .filter_map(|s| text.find(s).map(|i| (i, s.as_str())))
            .min_by_key(|(i, s)| (*i, std::cmp::Reverse(s.len())))
    }

    pub fn find(&self, text: &str) -> Option<String> {
        self.hit(text).map(|(_, value)| value.to_owned())
    }

    pub fn truncate(&self, blocks: &mut Vec<Value>) -> Option<String> {
        if !self.enabled() {
            return None;
        }
        for (i, block) in blocks.iter_mut().enumerate() {
            if block["type"] != "text" {
                continue;
            }
            let Some(text) = block["text"].as_str() else {
                continue;
            };
            if let Some((at, hit)) = self.hit(text) {
                block["text"] = json!(&text[..at]);
                block.as_object_mut().unwrap().remove("citations");
                blocks.truncate(i + usize::from(at != 0));
                return Some(hit.to_owned());
            }
        }
        None
    }
}

#[derive(Default)]
struct TextBlock {
    start: Option<SseEvent>,
    pending: String,
}

#[derive(Default)]
pub(super) struct Filter {
    stops: Stops,
    texts: HashMap<u64, TextBlock>,
    forwarded: HashSet<u64>,
    pub matched: Option<String>,
}

impl Filter {
    pub fn new(stops: Stops) -> Self {
        Self {
            stops,
            ..Self::default()
        }
    }

    fn push_text(&mut self, index: u64, text: &str, final_chunk: bool, out: &mut Vec<SseEvent>) {
        if self.matched.is_some() {
            return;
        }
        let Some(block) = self.texts.get_mut(&index) else {
            return;
        };
        let mut combined = std::mem::take(&mut block.pending);
        combined.push_str(text);
        // A partial earlier or longer sequence must win even if the shorter
        // one is complete at an upstream frame boundary.
        let hold = if final_chunk {
            0
        } else {
            self.stops
                .0
                .iter()
                .map(|sequence| {
                    let max = (sequence.len() - 1).min(combined.len());
                    (1..=max)
                        .rev()
                        .filter(|n| sequence.is_char_boundary(*n))
                        .find(|n| combined.ends_with(&sequence[..*n]))
                        .unwrap_or(0)
                })
                .max()
                .unwrap_or(0)
        };
        let mut split = combined.len() - hold;
        if let Some((at, hit)) = self.stops.hit(&combined)
            && at < split
        {
            self.matched = Some(hit.to_owned());
            split = at;
        } else {
            block.pending.push_str(&combined[split..]);
        }
        if split > 0 {
            out.extend(block.start.take());
            self.forwarded.insert(index);
            out.push(SseEvent::new("content_block_delta",json!({
                "type":"content_block_delta","index":index,"delta":{"type":"text_delta","text":&combined[..split]}
            })));
        }
    }

    pub fn apply(&mut self, events: Vec<SseEvent>) -> Vec<SseEvent> {
        if !self.stops.enabled() {
            return events;
        }
        let mut out = Vec::with_capacity(events.len());
        for mut event in events {
            let index = event.data["index"].as_u64();
            match (event.event.as_str(), index) {
                ("content_block_start", Some(i)) => {
                    if self.matched.is_some() {
                        continue;
                    }
                    if event.data["content_block"]["type"] == "text" {
                        self.texts.insert(
                            i,
                            TextBlock {
                                start: Some(event),
                                pending: String::new(),
                            },
                        );
                        continue;
                    }
                    self.forwarded.insert(i);
                }
                ("content_block_delta", Some(i)) => {
                    if event.data["delta"]["type"] == "text_delta" {
                        self.push_text(
                            i,
                            event.data["delta"]["text"].as_str().unwrap_or_default(),
                            false,
                            &mut out,
                        );
                        continue;
                    }
                    // Complete already visible tool inputs, never cut a JSON fragment in half.
                    if !self.forwarded.contains(&i)
                        || (self.matched.is_some() && self.texts.contains_key(&i))
                    {
                        continue;
                    }
                }
                ("content_block_stop", Some(i)) => {
                    self.push_text(i, "", true, &mut out);
                    self.texts.remove(&i);
                    if !self.forwarded.remove(&i) {
                        continue;
                    }
                }
                ("message_delta", _)
                    if self.matched.is_some()
                        && event.data["delta"]["stop_reason"] != "refusal" =>
                {
                    event.data["delta"]["stop_reason"] = json!("stop_sequence");
                    event.data["delta"]["stop_sequence"] = json!(self.matched);
                }
                _ => {}
            }
            out.push(event);
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn event(name: &str, data: Value) -> SseEvent {
        SseEvent::new(name, data)
    }

    #[test]
    fn finds_split_stop_without_truncating_following_tool_input() {
        let stops = Stops::new(&["世界STOP".to_string()]).unwrap();
        let mut filter = Filter::new(stops);
        let events = vec![
            event(
                "content_block_start",
                json!({"type":"content_block_start","index":0,"content_block":{"type":"text","text":""}}),
            ),
            event(
                "content_block_delta",
                json!({"type":"content_block_delta","index":0,"delta":{"type":"text_delta","text":"hello世界"}}),
            ),
            event(
                "content_block_delta",
                json!({"type":"content_block_delta","index":0,"delta":{"type":"text_delta","text":"STOPhidden"}}),
            ),
            event(
                "content_block_stop",
                json!({"type":"content_block_stop","index":0}),
            ),
            event(
                "content_block_start",
                json!({"type":"content_block_start","index":1,"content_block":{"type":"tool_use","id":"x","name":"run","input":{}}}),
            ),
            event(
                "content_block_delta",
                json!({"type":"content_block_delta","index":1,"delta":{"type":"input_json_delta","partial_json":"{\"cmd\":\"helloSTOP\"}"}}),
            ),
            event(
                "content_block_stop",
                json!({"type":"content_block_stop","index":1}),
            ),
            event(
                "message_delta",
                json!({"type":"message_delta","delta":{"stop_reason":"end_turn","stop_sequence":null},"usage":{"output_tokens":3}}),
            ),
        ];
        let filtered = filter.apply(events);
        assert_eq!(filter.matched.as_deref(), Some("世界STOP"));
        assert_eq!(
            filtered
                .iter()
                .filter(|e| e.event == "content_block_start")
                .count(),
            1
        );
        assert_eq!(
            filtered
                .iter()
                .filter_map(|e| e.data["delta"]["text"].as_str())
                .collect::<String>(),
            "hello"
        );
        assert_eq!(
            filtered
                .iter()
                .find(|e| e.event == "message_delta")
                .unwrap()
                .data["delta"]["stop_sequence"],
            "世界STOP"
        );
    }

    #[test]
    fn validates_limits_and_flushes_suffix_without_match() {
        assert!(Stops::new(&vec!["x".to_owned(); 33]).is_err());
        for (first, last, expected, hit) in [
            ("hello E", "ND!", "hello ", Some("END!")),
            ("hello END", "", "hello ", Some("END")),
            ("hello E", "M", "hello EM", None),
            ("hello E", "", "hello E", None),
            ("hello xEND", "?", "hello ", Some("xEND?")),
        ] {
            let mut filter =
                Filter::new(Stops::new(&["END".into(), "END!".into(), "xEND?".into()]).unwrap());
            let mut output = filter.apply(vec![event(
                "content_block_start",
                json!({"index":0,"content_block":{"type":"text"}}),
            )]);
            for chunk in [first, last] {
                output.extend(filter.apply(vec![event(
                    "content_block_delta",
                    json!({"index":0,"delta":{"type":"text_delta","text":chunk}}),
                )]));
            }
            output.extend(filter.apply(vec![event("content_block_stop", json!({"index":0}))]));
            assert_eq!(
                output
                    .iter()
                    .filter_map(|e| e.data["delta"]["text"].as_str())
                    .collect::<String>(),
                expected
            );
            assert_eq!(filter.matched.as_deref(), hit);
        }
    }
}
