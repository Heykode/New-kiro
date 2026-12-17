//! 参考 zhouyu123666/kiro.rs-admin 1cf64d31。文字页保留文字，扫描页交给视觉模型。
use super::{PdfBudget, scan};
use crate::anthropic::types::Message;
use base64::{Engine, engine::general_purpose::STANDARD};
use serde_json::{Value, json};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::Arc;
use std::time::{Duration, Instant};

static SLOTS: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(2);

// 在写入过程中限制每页的提取结果，避免先分配超大字符串、再丢弃。
struct PageText {
    text: String,
    limit: usize,
    full: bool,
}

impl std::io::Write for PageText {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        if bytes.len() > self.limit - self.text.len() {
            self.full = true;
            return Err(std::io::Error::other("PDF text limit reached"));
        }
        let text = std::str::from_utf8(bytes).map_err(std::io::Error::other)?;
        self.text.push_str(text);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

struct Budget {
    pdf: PdfBudget,
    pages: usize,
    images: usize,
    output: usize,
    deadline: Instant,
}

impl Default for Budget {
    fn default() -> Self {
        Self {
            pdf: PdfBudget::default(),
            pages: 256,
            images: 10,
            output: 8 * 1024 * 1024,
            deadline: Instant::now() + Duration::from_secs(30),
        }
    }
}

fn is_pdf(block: &Value) -> bool {
    block["type"] == "document"
        && block["source"]["type"] == "base64"
        && block["source"]["media_type"]
            .as_str()
            .is_some_and(|s| s.eq_ignore_ascii_case("application/pdf"))
}

fn contains_pdf(content: &Value) -> bool {
    content.as_array().is_some_and(|items| {
        items.iter().any(|b| {
            is_pdf(b)
                || (b["type"] == "tool_result"
                    && b["content"]
                        .as_array()
                        .is_some_and(|nested| nested.iter().any(is_pdf)))
        })
    })
}

/// 在搜索续轮和拒答回退之前只做一次。普通请求不进入阻塞线程池。
pub(in crate::anthropic) async fn prepare(messages: &mut Vec<Message>) -> Result<(), &'static str> {
    if !messages
        .iter()
        .any(|m| m.role == "user" && contains_pdf(&m.content))
    {
        return Ok(());
    }
    let until = tokio::time::Instant::now() + Duration::from_secs(45);
    let permit = tokio::time::timeout_at(until, SLOTS.acquire())
        .await
        .map_err(|_| "PDF processing timed out")?
        .map_err(|_| "PDF processing unavailable")?;
    let mut input = std::mem::take(messages);
    let task = tokio::task::spawn_blocking(move || {
        let _permit = permit;
        let mut budget = Budget::default();
        for message in &mut input {
            if message.role == "user" && contains_pdf(&message.content) {
                expand(&mut message.content, &mut budget, false);
            }
        }
        input
    });
    *messages = tokio::time::timeout_at(until, task)
        .await
        .map_err(|_| "PDF processing timed out")?
        .map_err(|_| "PDF processing failed")?;
    Ok(())
}

fn expand(content: &mut Value, budget: &mut Budget, nested: bool) {
    let Some(items) = content.as_array_mut() else {
        return;
    };
    for mut block in std::mem::take(items) {
        if !nested && block["type"] == "tool_result" && block["content"].is_array() {
            expand(&mut block["content"], budget, true);
        }
        if !is_pdf(&block) {
            items.push(block);
            continue;
        }
        let result = block["source"]["data"]
            .as_str()
            .and_then(|data| budget.document(data));
        let (text, images) = if let Some((text, images)) = result {
            let title = block["title"]
                .as_str()
                .filter(|s| !s.is_empty())
                .map(|s| format!("Title: {s}\n"))
                .unwrap_or_default();
            let context = block["context"]
                .as_str()
                .filter(|s| !s.is_empty())
                .map(|s| format!("Context: {s}\n"))
                .unwrap_or_default();
            (
                format!(
                    "<document media_type=\"application/pdf\">\n{title}{context}{text}\n</document>"
                ),
                images,
            )
        } else {
            (
                super::super::converter::unsupported_block_placeholder(&block),
                vec![],
            )
        };
        items.push(json!({"type":"text","text":text}));
        for image in images {
            items.push(json!({"type":"image","source":{"type":"base64","media_type":"image/jpeg","data":STANDARD.encode(image)}}));
        }
        if let Some(cache) = block.get("cache_control")
            && let Some(last) = items.last_mut()
        {
            last["cache_control"] = cache.clone();
        }
    }
}

impl Budget {
    // lopdf 对普通 Flate 内容流直接 read_to_end。先按旧扫描器的共享预算计数，
    // 超限则不进入逐页提取。图片、字体解析器等内部资源不属于这一计数。
    fn check_text_streams(&mut self, doc: &pdf_extract::Document) -> Option<()> {
        use std::io::Read;
        for object in doc.objects.values() {
            let Ok(stream) = object.as_stream() else {
                continue;
            };
            if stream.dict.get(b"Subtype").and_then(|v| v.as_name()).ok() == Some(b"Image") {
                continue;
            }
            let Ok(filters) = stream.filters() else {
                continue;
            };
            let decoded;
            let compressed = match filters.as_slice() {
                [b"FlateDecode"] => &stream.content[..],
                [b"ASCII85Decode", b"FlateDecode"] => {
                    decoded = super::ascii85(&stream.content, &mut self.pdf.expanded)?;
                    &decoded[..]
                }
                _ => continue,
            };
            let mut reader =
                flate2::read::ZlibDecoder::new(compressed).take(self.pdf.expanded as u64 + 1);
            let size = std::io::copy(&mut reader, &mut std::io::sink()).ok()? as usize;
            if size > self.pdf.expanded {
                self.pdf.expanded = 0;
                return None;
            }
            self.pdf.expanded -= size;
        }
        Some(())
    }

    fn document(&mut self, data: &str) -> Option<(String, Vec<Vec<u8>>)> {
        if self.pages == 0 || self.output == 0 || Instant::now() >= self.deadline {
            return None;
        }
        let bytes = Arc::new(self.pdf.decode(data)?);
        let parsed = catch_unwind(|| pdf_extract::Document::load_mem(&bytes))
            .ok()
            .and_then(Result::ok);
        let Some(doc) = parsed else {
            // 保留旧扫描器对简易和不完整 PDF 文本流的支持。
            let text = scan(&bytes, &mut self.pdf.expanded)?;
            self.output = self.output.checked_sub(text.len())?;
            return Some((text, vec![]));
        };
        if doc.is_encrypted() {
            return None;
        }
        self.check_text_streams(&doc)?;
        let mut pages = Vec::new();
        let mut images = Vec::new();
        let mut renderer = None;
        let mut readable = false;
        let numbers = catch_unwind(AssertUnwindSafe(|| doc.get_pages())).ok()?;
        for (index, number) in numbers.into_keys().enumerate() {
            if self.pages == 0 || Instant::now() >= self.deadline {
                pages.push("[remaining PDF pages omitted: processing limit]".into());
                break;
            }
            self.pages -= 1;
            let mut page = PageText {
                text: String::new(),
                limit: self.output,
                full: false,
            };
            let extracted = catch_unwind(AssertUnwindSafe(|| {
                let mut output =
                    pdf_extract::PlainTextOutput::new(&mut page as &mut dyn std::io::Write);
                pdf_extract::output_doc_page(&doc, &mut output, number).is_ok()
            }))
            .unwrap_or(false);
            if page.full {
                pages.push("[remaining PDF pages omitted: output limit]".into());
                break;
            }
            let text = page.text.trim();
            if extracted && !text.is_empty() {
                self.output -= text.len();
                pages.push(text.to_owned());
                readable = true;
                continue;
            }
            if self.images > 0 && Instant::now() < self.deadline {
                let image = catch_unwind(AssertUnwindSafe(|| {
                    let pdf = renderer
                        .get_or_insert_with(|| hayro::hayro_syntax::Pdf::new(bytes.clone()).ok());
                    render(pdf.as_ref()?, index)
                }))
                .ok()
                .flatten();
                if let Some(image) = image.filter(|i| i.len() <= self.output) {
                    self.images -= 1;
                    self.output -= image.len();
                    images.push(image);
                    pages.push(format!(
                        "[PDF page {number}: attached image {}]",
                        images.len()
                    ));
                    readable = true;
                    continue;
                }
            }
            pages.push(format!(
                "[PDF page {number} omitted: blank, unreadable or limit reached]"
            ));
        }
        readable.then(|| (pages.join("\n"), images))
    }
}

fn render(pdf: &hayro::hayro_syntax::Pdf, index: usize) -> Option<Vec<u8>> {
    use hayro::vello_cpu::color::palette::css::WHITE;
    let page = pdf.pages().get(index)?;
    let (w, h) = page.render_dimensions();
    if !w.is_finite() || !h.is_finite() || w <= 0.0 || h <= 0.0 {
        return None;
    }
    let scale = (1536.0 / w.max(h)).min(4.0);
    let pixmap = hayro::render(
        page,
        &hayro::RenderCache::new(),
        &hayro::hayro_interpret::InterpreterSettings::default(),
        &hayro::RenderSettings::default(),
        &hayro::PixmapSettings {
            x_scale: scale,
            y_scale: scale,
            bg_color: WHITE,
        },
    );
    let rgba = pixmap.data_as_u8_slice();
    if rgba
        .chunks_exact(4)
        .all(|px| px[..3].iter().all(|c| *c >= 250))
    {
        return None;
    }
    let rgb: Vec<u8> = rgba
        .chunks_exact(4)
        .flat_map(|px| px[..3].iter().copied())
        .collect();
    let mut jpeg = Vec::new();
    image::codecs::jpeg::JpegEncoder::new_with_quality(&mut jpeg, 85)
        .encode(
            &rgb,
            pixmap.width() as u32,
            pixmap.height() as u32,
            image::ExtendedColorType::Rgb8,
        )
        .ok()?;
    Some(jpeg)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::anthropic::{converter::convert_request_with_mode, types::MessagesRequest};
    use crate::model::config::ToolCompatibilityMode;
    use pdf_extract::{Document, Object, Stream, dictionary};

    fn mixed_pdf() -> Value {
        let mut doc = Document::with_version("1.5");
        let pages = doc.new_object_id();
        let font = doc.add_object(dictionary! {
            "Type"=>"Font", "Subtype"=>"Type1", "BaseFont"=>"Helvetica", "Encoding"=>"WinAnsiEncoding"
        });
        let picture = doc.add_object(Stream::new(
            dictionary! {
                "Type"=>"XObject", "Subtype"=>"Image", "Width"=>2, "Height"=>2,
                "BitsPerComponent"=>8, "ColorSpace"=>"DeviceGray"
            },
            vec![0, 255, 255, 0],
        ));
        let mut kids = Vec::new();
        for command in [
            "BT /F1 12 Tf 20 80 Td (first page) Tj ET",
            "q 120 0 0 120 10 10 cm /Scan Do Q",
        ] {
            let contents = doc.add_object(Stream::new(dictionary! {}, command.as_bytes().to_vec()));
            let id = doc.add_object(dictionary! {
                "Type"=>"Page","Parent"=>pages,"Contents"=>contents,
                "MediaBox"=>vec![0.into(),0.into(),144.into(),144.into()],
                "Resources"=>dictionary!{"Font"=>dictionary!{"F1"=>font},"XObject"=>dictionary!{"Scan"=>picture}}
            });
            kids.push(Object::Reference(id));
        }
        doc.objects.insert(
            pages,
            dictionary! {"Type"=>"Pages", "Count"=>2,"Kids"=>kids}.into(),
        );
        let root = doc.add_object(dictionary! {"Type"=>"Catalog","Pages"=>pages});
        doc.trailer.set("Root", root);
        doc.compress();
        let mut bytes = Vec::new();
        doc.save_to(&mut bytes).unwrap();
        json!({"type":"document","title":"mixed","source":{"type":"base64","media_type":"application/pdf","data":STANDARD.encode(bytes)}})
    }

    #[tokio::test]
    async fn scan_is_visible_to_model_alongside_text_and_tool_results() {
        for nested in [false, true] {
            let mut req: MessagesRequest = serde_json::from_value(json!({
                "model":"claude-sonnet-4-5",
                "messages":if nested { json!([
                    {"role":"user","content":"run"},
                    {"role":"assistant","content":[{"type":"tool_use","id":"t","name":"read","input":{}}]},
                    {"role":"user","content":[{"type":"tool_result","tool_use_id":"t","content":[mixed_pdf()]}]}
                ]) } else {json!([{"role":"user","content":[mixed_pdf()]}])}
            })).unwrap();
            prepare(&mut req.messages).await.unwrap();
            let converted = convert_request_with_mode(&req, ToolCompatibilityMode::Raw).unwrap();
            let msg = &converted
                .conversation_state
                .current_message
                .user_input_message;
            let wire = serde_json::to_value(msg).unwrap();
            let text = if nested {
                wire["userInputMessageContext"]["toolResults"].to_string()
            } else {
                msg.content.clone()
            };
            assert!(
                text.contains("first page") && text.contains("PDF page 2"),
                "{text}"
            );
            assert_eq!(msg.images.len(), 1);
            let image = STANDARD
                .decode(wire["images"][0]["source"]["bytes"].as_str().unwrap())
                .unwrap();
            let decoded = image::load_from_memory(&image).unwrap().to_luma8();
            assert!(decoded.width() <= 1536 && decoded.height() <= 1536);
            assert!(decoded.pixels().any(|p| p.0[0] < 50));
        }
    }

    #[test]
    fn compressed_text_and_cache_boundaries_survive_pdf_expansion() {
        let mut doc = Document::with_version("1.5");
        doc.add_object(Stream::new(dictionary! {}, vec![b'a'; 4096]));
        doc.compress();
        let mut budget = Budget::default();
        budget.pdf.expanded = 1024;
        assert!(budget.check_text_streams(&doc).is_none());
        assert_eq!(budget.pdf.expanded, 0);
        let mut input = json!([mixed_pdf()]);
        input[0]["cache_control"] = json!({"type":"ephemeral"});
        input[0]["context"] = json!("a useful note");
        expand(&mut input, &mut Budget::default(), false);
        assert!(input[0]["text"].as_str().unwrap().contains("a useful note"));
        assert!(input[0].get("cache_control").is_none());
        assert_eq!(input[1]["cache_control"]["type"], "ephemeral");
    }

    #[test]
    fn no_image_budget_keeps_text_and_marks_omitted_page() {
        let mut input = json!([mixed_pdf()]);
        expand(
            &mut input,
            &mut Budget {
                images: 0,
                ..Default::default()
            },
            false,
        );
        assert_eq!(input.as_array().unwrap().len(), 1);
        assert!(input[0]["text"].as_str().unwrap().contains("first page"));
        assert!(
            input[0]["text"]
                .as_str()
                .unwrap()
                .contains("page 2 omitted")
        );
    }
}
