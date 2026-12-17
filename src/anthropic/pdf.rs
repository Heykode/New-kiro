//! 简单文本 PDF 提取。基于 TsinHzl/kiro2cc-proxy 5b0430af 的词法扫描器。
//! 增加了请求级解压上限和压缩文本流支持。
/*
MIT License

Copyright (c) 2026 Harllan He

Permission is hereby granted, free of charge, to any person obtaining a copy
of this software and associated documentation files (the "Software"), to deal
in the Software without restriction, including without limitation the rights
to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
copies of the Software, and to permit persons to whom the Software is
furnished to do so, subject to the following conditions:

The above copyright notice and this permission notice shall be included in all
copies or substantial portions of the Software.

THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE
SOFTWARE.
*/

use base64::Engine;
mod pages;
pub(super) use pages::prepare;

const MAX_PDF_LITERAL_BYTES: usize = 64 * 1024;
const MAX_PDF_SCAN_BYTES: usize = 16 * 1024 * 1024;

/// 同一个请求的历史、当前消息和工具结果共享上限，避免多个小附件累积解压。
pub(super) struct PdfBudget {
    input: usize,
    expanded: usize,
}

impl Default for PdfBudget {
    fn default() -> Self {
        Self {
            input: MAX_PDF_SCAN_BYTES,
            expanded: MAX_PDF_SCAN_BYTES,
        }
    }
}

impl PdfBudget {
    pub fn extract(&mut self, data: &str) -> Option<String> {
        let bytes = self.decode(data)?;
        scan(&bytes, &mut self.expanded)
    }

    fn decode(&mut self, data: &str) -> Option<Vec<u8>> {
        let data = data.trim();
        let data = data
            .strip_prefix("data:application/pdf;base64,")
            .unwrap_or(data);
        if data.len() > self.input.div_ceil(3) * 4 {
            return None;
        }
        let bytes = base64::engine::general_purpose::STANDARD
            .decode(data)
            .ok()?;
        self.input = self.input.checked_sub(bytes.len())?;
        if !bytes.trim_ascii_start().starts_with(b"%PDF-") {
            return None;
        }
        Some(bytes)
    }
}

#[cfg(test)]
fn extract_pdf_text_from_bytes(bytes: &[u8]) -> Option<String> {
    scan(bytes, &mut PdfBudget::default().expanded)
}

#[derive(Clone, Copy, Default)]
enum Filter {
    #[default]
    Plain,
    Flate,
    Ascii85Flate,
    Unsupported,
}

fn stream_filter(word: &[u8], bytes: &[u8], mut cursor: usize) -> Filter {
    match word {
        b"null" => Filter::Plain,
        b"/FlateDecode" | b"/Fl" => Filter::Flate,
        b"[" => {
            let mut next = || next_pdf_token(bytes, &mut cursor).map(|t| t.word());
            match (next(), next()) {
                (Some(b"/FlateDecode" | b"/Fl"), Some(b"]")) => Filter::Flate,
                (Some(b"/ASCII85Decode" | b"/A85"), Some(b"/FlateDecode" | b"/Fl"))
                    if next() == Some(b"]") =>
                {
                    Filter::Ascii85Flate
                }
                _ => Filter::Unsupported,
            }
        }
        _ => Filter::Unsupported,
    }
}

fn ascii85(bytes: &[u8], budget: &mut usize) -> Option<Vec<u8>> {
    let bytes = bytes.trim_ascii().strip_suffix(b"~>")?;
    let mut out = Vec::new();
    let mut group = 0u64;
    let mut count = 0;
    let mut emit = |value: u64, size: usize| {
        *budget = budget.checked_sub(size)?;
        out.extend_from_slice(&u32::try_from(value).ok()?.to_be_bytes()[..size]);
        Some(())
    };
    for &b in bytes {
        match b {
            b'z' if count == 0 => emit(0, 4)?,
            b'!'..=b'u' => {
                group = group * 85 + u64::from(b - b'!');
                count += 1;
                if count == 5 {
                    emit(group, 4)?;
                    group = 0;
                    count = 0;
                }
            }
            _ if pdf_space(b) => continue,
            _ => return None,
        }
    }
    if count == 1 {
        return None;
    }
    if count > 1 {
        for _ in count..5 {
            group = group * 85 + 84;
        }
        emit(group, count - 1)?;
    }
    Some(out)
}

fn inflate(bytes: &[u8], budget: &mut usize) -> Option<Vec<u8>> {
    use std::io::Read;
    let mut decoded = Vec::new();
    let mut reader = flate2::read::ZlibDecoder::new(bytes).take(*budget as u64 + 1);
    let result = reader.read_to_end(&mut decoded);
    let remaining = budget.checked_sub(decoded.len());
    *budget = remaining.unwrap_or(0);
    remaining?;
    result.ok()?;
    Some(decoded)
}

fn scan(bytes: &[u8], budget: &mut usize) -> Option<String> {
    if bytes.len() > MAX_PDF_SCAN_BYTES {
        return None;
    }

    let mut texts = String::new();
    let mut bare_content = ContentState::default();
    let mut document = bytes.trim_ascii_start().starts_with(b"%PDF-");
    let mut depth = 0usize;
    let mut length = None;
    let mut skip_stream = false;
    let mut filter = Filter::Plain;
    let mut previous: &[u8] = b"";
    let mut i = 0;
    while let Some(token) = next_pdf_token(bytes, &mut i) {
        let word = token.word();
        match word {
            b"<<" => {
                if depth == 0 {
                    length = None;
                    skip_stream = false;
                    filter = Filter::Plain;
                }
                depth += 1;
            }
            b">>" => depth = depth.saturating_sub(1),
            b"/Image" | b"/XML" if depth == 1 && previous == b"/Subtype" => skip_stream = true,
            b"/EmbeddedFile" | b"/XRef" | b"/ObjStm" | b"/Metadata"
                if depth == 1 && previous == b"/Type" =>
            {
                skip_stream = true
            }
            b"/Encrypt" if depth == 1 => return None,
            // `/Filter null` 等价于未设置过滤器，流内容仍是未压缩文本
            value if depth == 1 && previous == b"/Filter" => {
                filter = stream_filter(value, bytes, i);
            }
            value if depth == 1 && previous == b"/Length" => {
                // `/Length 7 0 R` 的 7 是对象编号而非字节数，按间接长度处理
                let mut peek = i;
                let indirect = matches!(next_pdf_token(bytes, &mut peek), Some(PdfToken::Word(w)) if w.iter().all(u8::is_ascii_digit))
                    && matches!(next_pdf_token(bytes, &mut peek), Some(PdfToken::Word(b"R")));
                length = if indirect {
                    None
                } else {
                    std::str::from_utf8(value)
                        .ok()
                        .and_then(|s| s.parse::<usize>().ok())
                };
            }
            b"endobj" => {
                length = None;
                skip_stream = false;
                filter = Filter::Plain;
            }
            b"stream" if depth == 0 => {
                if !document {
                    texts.clear();
                    document = true;
                }
                let data = &bytes[i..];
                let data = data
                    .strip_prefix(b"\r\n")
                    .or_else(|| data.strip_prefix(b"\n"))
                    .or_else(|| data.strip_prefix(b"\r"))
                    .unwrap_or(data);
                let Some(end) = stream_end(
                    data,
                    length,
                    skip_stream || !matches!(filter, Filter::Plain),
                ) else {
                    break;
                };
                if !skip_stream {
                    let raw = &data[..end];
                    let decoded;
                    let stream = match filter {
                        Filter::Plain => Some(raw),
                        Filter::Flate => {
                            decoded = inflate(raw, budget);
                            decoded.as_deref()
                        }
                        Filter::Ascii85Flate => {
                            decoded = ascii85(raw, budget).and_then(|z| inflate(&z, budget));
                            decoded.as_deref()
                        }
                        Filter::Unsupported => None,
                    };
                    if let Some(stream) = stream {
                        let mut content = ContentState::default();
                        let mut pos = 0;
                        while let Some(token) = next_pdf_token(stream, &mut pos) {
                            content.consume(token, stream, &mut pos, &mut texts);
                        }
                    }
                }
                filter = Filter::Plain;
                length = None;
                skip_stream = false;
                i = bytes.len() - data.len() + end + b"endstream".len();
            }
            _ => {}
        }
        previous = word;
        if !document {
            bare_content.consume(token, bytes, &mut i, &mut texts);
        }
    }
    (!texts.is_empty()).then_some(texts)
}

// A direct /Length takes precedence over marker-like pixel or string data.
// Indirect lengths need an endstream fallback: text streams are tokenized so that an
// `endstream` inside a literal string is not taken as the terminator (no byte-search
// fallback if tokenizing fails, to keep total work linear), while skipped
// (binary/filtered) streams use a delimiter-bounded byte search.
fn stream_end(data: &[u8], length: Option<usize>, skipped: bool) -> Option<usize> {
    const END: &[u8] = b"endstream";
    if let Some(length) = length
        && let Some(tail) = data.get(length..)
    {
        let suffix = tail
            .strip_prefix(b"\r\n")
            .or_else(|| tail.strip_prefix(b"\n"))
            .or_else(|| tail.strip_prefix(b"\r"))
            .unwrap_or(tail);
        if suffix
            .strip_prefix(END)
            .is_some_and(|rest| rest.first().is_none_or(|&b| pdf_boundary(b)))
        {
            return Some(data.len() - suffix.len());
        }
    }
    if skipped {
        find_delimited_end(data, END)
    } else {
        // 词法扫描失败（如未闭合的字面量）时不再回退字节查找：失败的扫描会读到文档末尾，
        // 回退后游标只前进到当前流末尾，多个坏流会使累计扫描量平方增长。边界无法确认就停止提取。
        find_text_stream_end(data)
    }
}

/// 按 PDF 词法扫描未压缩文本流，跳过字面量字符串、注释与内联图像，返回 `endstream` 的偏移。
fn find_text_stream_end(data: &[u8]) -> Option<usize> {
    const END: &[u8] = b"endstream";
    let mut cursor = 0;
    while let Some(token) = next_pdf_token(data, &mut cursor) {
        match token.word() {
            END => return Some(cursor - END.len()),
            b"BI" => skip_inline_image(data, &mut cursor),
            _ => {}
        }
    }
    None
}

fn find_delimited_end(data: &[u8], marker: &[u8]) -> Option<usize> {
    data.windows(marker.len())
        .enumerate()
        .find_map(|(start, window)| {
            (window == marker
                && (start == 0 || pdf_space(data[start - 1]))
                && data
                    .get(start + marker.len())
                    .is_none_or(|&b| pdf_boundary(b)))
            .then_some(start)
        })
}

#[derive(Default)]
struct ContentState {
    pending: String,
    array: bool,
    array_closed: bool,
}

impl ContentState {
    fn consume(
        &mut self,
        token: PdfToken<'_>,
        bytes: &[u8],
        cursor: &mut usize,
        texts: &mut String,
    ) {
        match token {
            PdfToken::Literal(raw) => {
                if !self.array {
                    self.pending.clear();
                }
                self.array_closed = false;
                if let Some(raw) = raw {
                    append_text(&mut self.pending, decode_pdf_bytes(&raw).trim());
                }
            }
            PdfToken::Word(b"[") => {
                self.pending.clear();
                self.array = true;
                self.array_closed = false;
            }
            PdfToken::Word(b"]") => {
                self.array_closed = self.array;
                self.array = false;
            }
            PdfToken::Word(b"BI") => {
                skip_inline_image(bytes, cursor);
                *self = Self::default();
            }
            PdfToken::Word(operator) if !self.array => {
                if (self.array_closed && operator == b"TJ")
                    || (!self.array_closed && matches!(operator, b"Tj" | b"'" | b"\""))
                {
                    append_text(texts, &self.pending);
                }
                self.pending.clear();
                self.array_closed = false;
            }
            _ => {}
        }
    }
}

// Row boundaries in unfiltered images are byte-aligned, even for 1-bit masks.
// Use those dimensions before searching for EI, which may occur inside pixels.
fn skip_inline_image(bytes: &[u8], cursor: &mut usize) {
    let mut width = None;
    let mut height = None;
    let mut components = None;
    let mut bits = None;
    let mut filtered = false;
    let mut mask = false;
    let mut key: &[u8] = b"";
    while let Some(token) = next_pdf_token(bytes, cursor) {
        let word = token.word();
        if word == b"ID" {
            break;
        }
        let integer = || std::str::from_utf8(word).ok()?.parse::<usize>().ok();
        match key {
            b"/W" | b"/Width" => width = integer(),
            b"/H" | b"/Height" => height = integer(),
            b"/BPC" | b"/BitsPerComponent" => bits = integer(),
            b"/IM" | b"/ImageMask" => mask = word == b"true",
            b"/CS" | b"/ColorSpace" => {
                components = match word {
                    b"/G" | b"/DeviceGray" => Some(1),
                    b"/RGB" | b"/DeviceRGB" => Some(3),
                    b"/CMYK" | b"/DeviceCMYK" => Some(4),
                    _ => None,
                };
            }
            b"/F" | b"/Filter" => filtered = true,
            _ => {}
        }
        key = word;
    }
    if mask {
        components = Some(1);
        bits = Some(1);
    }

    let data = &bytes[*cursor..];
    let separator = if data.starts_with(b"\r\n") { 2 } else { 1 };
    let pixel_end = (|| {
        if filtered || !pdf_space(*data.first()?) {
            return None;
        }
        let row_bits = width?.checked_mul(components?)?.checked_mul(bits?)?;
        row_bits
            .div_ceil(8)
            .checked_mul(height?)?
            .checked_add(separator)
    })();
    let mut search = 0;
    if let Some(end) = pixel_end.filter(|&end| end < data.len()) {
        let suffix = &data[end..];
        let spaces = suffix.iter().take_while(|&&b| pdf_space(b)).count();
        let marker = &suffix[spaces..];
        if spaces > 0
            && marker
                .strip_prefix(b"EI")
                .is_some_and(|rest| rest.first().is_none_or(|&b| pdf_boundary(b)))
        {
            *cursor += end + spaces + 2;
            return;
        }
        search = end;
    }
    *cursor = find_delimited_end(&data[search..], b"EI")
        .map_or(bytes.len(), |pos| *cursor + search + pos + 2);
}

enum PdfToken<'a> {
    Word(&'a [u8]),
    Literal(Option<Vec<u8>>),
}

impl<'a> PdfToken<'a> {
    fn word(&self) -> &'a [u8] {
        match self {
            Self::Word(word) => word,
            Self::Literal(_) => b"",
        }
    }
}

fn next_pdf_token<'a>(bytes: &'a [u8], i: &mut usize) -> Option<PdfToken<'a>> {
    while let Some(&b) = bytes.get(*i) {
        let start = *i;
        *i += 1;
        match b {
            b if pdf_space(b) => continue,
            b'%' => {
                while *i < bytes.len() && !matches!(bytes[*i], b'\r' | b'\n') {
                    *i += 1;
                }
                continue;
            }
            b'(' => return Some(PdfToken::Literal(parse_pdf_literal_string(bytes, i))),
            b'<' | b'>' if bytes.get(*i) == Some(&b) => *i += 1,
            b'<' => {
                while *i < bytes.len() && bytes[*i] != b'>' {
                    *i += 1;
                }
                *i += usize::from(*i < bytes.len());
            }
            b if b == b'/' || !pdf_boundary(b) => {
                while *i < bytes.len() && !pdf_boundary(bytes[*i]) {
                    *i += 1;
                }
            }
            _ => {}
        }
        return Some(PdfToken::Word(&bytes[start..*i]));
    }
    None
}

fn append_text(output: &mut String, text: &str) {
    if !text.is_empty() {
        if !output.is_empty() {
            output.push('\n');
        }
        output.push_str(text);
    }
}

fn pdf_space(b: u8) -> bool {
    matches!(b, 0 | b'\t' | b'\n' | 0x0c | b'\r' | b' ')
}

fn pdf_boundary(b: u8) -> bool {
    pdf_space(b) || b"()<>[]{}/%".contains(&b)
}

/// 将 PDF 字面量字节按 UTF-16BE (BOM) → UTF-8 → Latin-1 顺序无损解码
fn decode_pdf_bytes(raw: &[u8]) -> String {
    if raw.len() >= 2 && raw[0] == 0xFE && raw[1] == 0xFF {
        let u16s: Vec<u16> = raw[2..]
            .as_chunks::<2>()
            .0
            .iter()
            .map(|&pair| u16::from_be_bytes(pair))
            .collect();
        return String::from_utf16_lossy(&u16s);
    }
    if let Ok(s) = std::str::from_utf8(raw) {
        return s.to_string();
    }
    raw.iter().map(|&b| b as char).collect()
}

// cursor points just after '('. Even for oversized literals, consume through
// the matching ')' (or EOF) before returning to the token scanner.
fn parse_pdf_literal_string(bytes: &[u8], cursor: &mut usize) -> Option<Vec<u8>> {
    let start = *cursor;
    let limit = bytes.len();
    let mut out = Vec::new();
    let mut depth: usize = 1;
    let mut i = start;
    while i < limit {
        if i - start >= MAX_PDF_LITERAL_BYTES {
            // Once too long, only track nesting and escapes, without allocating.
            match bytes[i] {
                b'\\' => i += usize::from(i + 1 < limit),
                b'(' => depth += 1,
                b')' => {
                    depth -= 1;
                    if depth == 0 {
                        *cursor = i + 1;
                        return None;
                    }
                }
                _ => {}
            }
            i += 1;
            continue;
        }
        match bytes[i] {
            b'\\' => {
                i += 1;
                if i >= limit {
                    break;
                }
                match bytes[i] {
                    b'n' => out.push(b'\n'),
                    b'r' => out.push(b'\r'),
                    b't' => out.push(b'\t'),
                    b'b' => out.push(0x08),
                    b'f' => out.push(0x0C),
                    b'(' => out.push(b'('),
                    b')' => out.push(b')'),
                    b'\\' => out.push(b'\\'),
                    b'\r' => {
                        if i + 1 < limit && bytes[i + 1] == b'\n' {
                            i += 1;
                        }
                    }
                    b'\n' => {}
                    c if (b'0'..=b'7').contains(&c) => {
                        let mut val = (c - b'0') as u16;
                        for _ in 0..2 {
                            if i + 1 < limit && (b'0'..=b'7').contains(&bytes[i + 1]) {
                                i += 1;
                                val = val * 8 + (bytes[i] - b'0') as u16;
                            } else {
                                break;
                            }
                        }
                        out.push((val & 0xFF) as u8);
                    }
                    other => out.push(other),
                }
            }
            b'(' => {
                depth += 1;
                out.push(b'(');
            }
            b')' => {
                depth -= 1;
                if depth == 0 {
                    *cursor = i + 1;
                    return Some(out);
                }
                out.push(b')');
            }
            other => out.push(other),
        }
        i += 1;
    }

    *cursor = limit;
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compressed_pages_share_a_single_inflation_budget() {
        use std::io::Write;
        let content = b"BT (report) Tj ET";
        let mut encoder =
            flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::default());
        encoder.write_all(content).unwrap();
        let z = encoder.finish().unwrap();
        let mut pdf = b"%PDF-1.5\n".to_vec();
        for filter in ["/FlateDecode", "[/FlateDecode]"] {
            writeln!(pdf, "<< /Filter {filter} /Length {} >>\nstream", z.len()).unwrap();
            pdf.extend_from_slice(&z);
            pdf.extend_from_slice(b"\nendstream\nendobj\n");
        }
        let data = base64::engine::general_purpose::STANDARD.encode(pdf);
        let mut budget = PdfBudget::default();
        assert_eq!(budget.extract(&data).as_deref(), Some("report\nreport"));
        budget.expanded = content.len() - 1;
        assert!(budget.extract(&data).is_none());
        assert_eq!(budget.expanded, 0);
        assert!(budget.extract(&data).is_none());
    }

    #[test]
    fn invalid_or_unsupported_sources_do_not_become_text() {
        for data in [
            b"BT (not PDF) Tj ET".as_slice(),
            b"%PDF-1.4\n<< /Filter /FlateDecode >>\nstream\n(fake) Tj\nendstream",
            b"%PDF-1.4\n<< /Type /EmbeddedFile >>\nstream\n(fake) Tj\nendstream",
            b"%PDF-1.4\nstream\n(secret) Tj\nendstream\ntrailer\n<< /Encrypt 1 0 R >>",
        ] {
            let encoded = base64::engine::general_purpose::STANDARD.encode(data);
            assert!(PdfBudget::default().extract(&encoded).is_none());
        }
    }

    #[test]
    fn recognizes_comments_and_exact_text_operator_tokens() {
        let pdf = b"% comment (\r\n(OK) Tj (two) '%comment\r(three)\0\"\x0c[(four) -20 (five)]TJ/ignored (no) /Tj (no) Tjunk";
        assert_eq!(
            extract_pdf_text_from_bytes(pdf).as_deref(),
            Some("OK\ntwo\nthree\nfour\nfive")
        );
    }

    #[test]
    fn decodes_utf16_and_nested_and_escaped_parentheses() {
        let pdf = b"(\xfe\xff\x4f\x60\x59\x7d) Tj (a(b)\\(c\\)) Tj";
        assert_eq!(
            extract_pdf_text_from_bytes(pdf).as_deref(),
            Some("你好\na(b)(c)")
        );
    }

    #[test]
    fn image_xobject_preceding_page_content_does_not_capture_text() {
        use std::io::Write;

        let content = "q 20 0 0 20 0 0 cm /Im1 Do Q\nBT /F1 12 Tf 20 40 Td (OK) Tj ET";
        let page_stream = format!(
            "<< /Length {} >>\nstream\n{content}\nendstream",
            content.len()
        );
        let objects = [
            "<< /Type /Catalog /Pages 2 0 R >>",
            "<< /Type /Pages /Kids [3 0 R] /Count 1 >>",
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 200] /Resources << /XObject << /Im1 4 0 R >> /Font << /F1 5 0 R >> >> /Contents 6 0 R >>",
            "<< /Type /XObject /Subtype /Image /Width 1 /Height 1 /ColorSpace /DeviceGray /BitsPerComponent 8 /Length 1 >>\nstream\n[\nendstream",
            "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>",
            &page_stream,
        ];
        let mut pdf = b"%PDF-1.4\n".to_vec();
        let mut offsets = Vec::new();
        for (i, object) in objects.iter().enumerate() {
            offsets.push(pdf.len());
            writeln!(pdf, "{} 0 obj\n{object}\nendobj", i + 1).unwrap();
        }
        let xref = pdf.len();
        let size = objects.len() + 1;
        writeln!(pdf, "xref\n0 {size}\n0000000000 65535 f ").unwrap();
        for offset in offsets {
            writeln!(pdf, "{offset:010} 00000 n ").unwrap();
        }
        writeln!(
            pdf,
            "trailer\n<< /Size {size} /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF"
        )
        .unwrap();
        assert_eq!(extract_pdf_text_from_bytes(&pdf).as_deref(), Some("OK"));
    }

    #[test]
    fn skips_inline_image_bytes_before_text() {
        let pdf = b"stream\nBI /W 11 /H 1 /CS /G /BPC 8 ID (fake) Tj [ EI BT (OK) Tj ET\nendstream";
        assert_eq!(extract_pdf_text_from_bytes(pdf).as_deref(), Some("OK"));
    }

    #[test]
    fn inline_image_pixels_can_contain_an_ei_token_and_text_operator() {
        let pixels = format!("{:<24}", " EI (fake) Tj [");
        for dictionary in [
            "/W 24 /H 1 /CS /G /BPC 8",
            "/Width 8 /Height 1 /ColorSpace /DeviceRGB /BitsPerComponent 8",
            "/W 3 /H 2 /CS /CMYK /BPC 8",
            "/W 31 /H 6 /IM true",
        ] {
            let content = format!("BI {dictionary} ID\r\n{pixels} EI BT (OK) Tj ET");
            assert_eq!(
                extract_pdf_text_from_bytes(content.as_bytes()).as_deref(),
                Some("OK"),
                "{dictionary}"
            );
        }
    }

    #[test]
    fn image_stream_is_opaque_and_text_operands_stay_in_their_stream() {
        let image = b"(fake) Tj\nendstream\n(other) Tj";
        let pdf = format!(
            "<< /Subtype/Image /Length {} >>\nstream\n{}\nendstream\nendobj\n\
            stream\n(dangling)\nendstream\nstream\nTj [(unclosed)\nendstream\nstream\n(OK) Tj\nendstream",
            image.len(),
            std::str::from_utf8(image).unwrap()
        );
        assert_eq!(
            extract_pdf_text_from_bytes(pdf.as_bytes()).as_deref(),
            Some("OK")
        );
    }

    #[test]
    fn oversized_literals_resume_at_their_end_and_document_work_is_bounded() {
        let mut pdf = vec![b'('; MAX_PDF_LITERAL_BYTES + 1];
        pdf.extend(std::iter::repeat_n(b')', pdf.len()));
        pdf.extend_from_slice(b" Tj (valid) Tj");
        assert_eq!(extract_pdf_text_from_bytes(&pdf).as_deref(), Some("valid"));
        pdf.resize(MAX_PDF_SCAN_BYTES + 1, b' ');
        assert!(extract_pdf_text_from_bytes(&pdf).is_none());
    }
}
