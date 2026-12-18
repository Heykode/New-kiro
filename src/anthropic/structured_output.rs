//! Structured output (`output_config.format = json_schema`) emulation.
//!
//! The upstream has no native JSON-schema mode, so we instruct the model via the
//! system prompt and then pull the last conforming JSON value out of its reply.

use serde_json::Value;

mod precision;

/// 固定标记行，便于测试/调试识别
const MARKER: &str = "[Structured output requirement]";

/// Schema 递归深度上限，防止恶意 schema 打爆栈
const MAX_DEPTH: usize = 64;
const MAX_VALIDATION_STEPS: usize = 100_000;

/// 提取时最多尝试的失败解析次数，避免病态输入造成二次方开销
const MAX_FAILED_PARSES: usize = 2000;

/// System-prompt text instructing the model to answer with a single JSON value
/// conforming to `schema` (schema pretty-printed inside).
pub fn system_instruction(schema: &Value) -> String {
    let pretty = serde_json::to_string_pretty(schema).unwrap_or_else(|_| schema.to_string());
    format!(
        "{MARKER}\n\
         Respond with ONLY a single JSON value that validates against the JSON Schema below. \
         Do not include any prose, explanation, markdown, or code fences, and nothing before \
         or after the JSON value.\n\
         \n\
         JSON Schema:\n\
         {pretty}"
    )
}

// 只沿着仍在校验同一份值的分支展开引用。properties、items 等会下钻至子值，
// 允许它们递归定义树结构。不能仅靠预检拦截循环，因为 anyOf 可能提前返回。
fn check_reference_chain(
    root: &Value,
    node: &Value,
    depth: usize,
    remaining: &mut usize,
) -> Result<(), &'static str> {
    if depth > MAX_DEPTH || *remaining == 0 {
        return Err("JSON schema references are cyclic or too complex");
    }
    *remaining -= 1;
    let Some(obj) = node.as_object() else {
        return Ok(());
    };
    for key in ["$ref", "$dynamicRef", "$recursiveRef"] {
        if let Some(reference) = obj.get(key).and_then(Value::as_str) {
            let target = reference
                .strip_prefix('#')
                .and_then(|p| root.pointer(p))
                .ok_or("Only local JSON schema pointer references are supported")?;
            check_reference_chain(root, target, depth + 1, remaining)?;
        }
    }
    for key in ["not", "if", "then", "else"] {
        if let Some(child) = obj.get(key) {
            check_reference_chain(root, child, depth + 1, remaining)?;
        }
    }
    for key in ["anyOf", "oneOf", "allOf"] {
        if let Some(children) = obj.get(key).and_then(Value::as_array) {
            for child in children {
                check_reference_chain(root, child, depth + 1, remaining)?;
            }
        }
    }
    for key in ["dependentSchemas", "dependencies"] {
        if let Some(children) = obj.get(key).and_then(Value::as_object) {
            for child in children.values() {
                check_reference_chain(root, child, depth + 1, remaining)?;
            }
        }
    }
    Ok(())
}

/// 参考 Lyozc 39dcdd07。禁用 HTTP 和文件解析，所有候选共享编译结果和原有的校验预算。
pub(super) struct Schema {
    raw: Value,
    validator: jsonschema::Validator,
}

impl Schema {
    pub fn compile(raw: Value) -> Result<Self, &'static str> {
        if raw.to_string().len() > 64 * 1024 {
            return Err("JSON schema exceeds 64 KiB");
        }
        let mut stack = vec![(&raw, 0)];
        let mut reference_steps = MAX_VALIDATION_STEPS;
        while let Some((value, depth)) = stack.pop() {
            if depth > MAX_DEPTH {
                return Err("JSON schema is nested too deeply");
            }
            match value {
                Value::Object(obj) => {
                    if ["$ref", "$dynamicRef", "$recursiveRef"]
                        .iter()
                        .any(|key| obj.get(*key).is_some_and(Value::is_string))
                    {
                        check_reference_chain(&raw, value, 0, &mut reference_steps)?;
                    }
                    stack.extend(obj.values().map(|v| (v, depth + 1)));
                }
                Value::Array(list) => stack.extend(list.iter().map(|v| (v, depth + 1))),
                _ => {}
            }
        }
        let validator = jsonschema::options()
            .with_pattern_options(
                jsonschema::PatternOptions::fancy_regex().backtrack_limit(100_000),
            )
            .build(&raw)
            .map_err(|_| "Invalid or unsupported JSON schema")?;
        Ok(Self { raw, validator })
    }

    fn candidate(&self, text: &str, value: &Value, remaining: &mut usize) -> Option<String> {
        let original = precision::rounded_numbers(text, value)?;
        if !conforms_at(&self.raw, &self.raw, value, &original, 0, remaining)
            || *remaining == 0
            || !self.validator.is_valid(value)
        {
            return None;
        }
        serde_json::to_string(&precision::Exact(value, &original)).ok()
    }
}

/// 预检保留原有递归预算和大整数精度保护，复杂约束交给编译后的校验器。
#[cfg(test)]
fn conforms(schema: &Value, value: &Value) -> bool {
    let mut remaining = MAX_VALIDATION_STEPS;
    conforms_with_budget(schema, value, &mut remaining)
        && Schema::compile(schema.clone()).is_ok_and(|s| s.validator.is_valid(value))
}

#[cfg(test)]
fn conforms_with_budget(schema: &Value, value: &Value, remaining: &mut usize) -> bool {
    conforms_at(schema, schema, value, &Value::Null, 0, remaining) && *remaining > 0
}

fn conforms_at(
    root: &Value,
    schema: &Value,
    value: &Value,
    original: &Value,
    depth: usize,
    remaining: &mut usize,
) -> bool {
    if depth > MAX_DEPTH || *remaining == 0 {
        return false;
    }
    *remaining -= 1;
    let obj = match schema {
        Value::Bool(b) => return *b,
        Value::Object(o) => o,
        // 非 object/boolean 的 schema 视为接受一切
        _ => return true,
    };
    // 超长数字遇到大量 anyOf/$ref 时，重复比较也计入现有递归预算。
    if let Some(raw) = original.as_str() {
        *remaining = remaining.saturating_sub(raw.len() / 32);
        if *remaining == 0 {
            return false;
        }
    }
    let mut sub = |schema: &Value, value: &Value, raw: &Value| {
        conforms_at(root, schema, value, raw, depth + 1, remaining)
    };

    // 本地 `$ref`（如 `#/$defs/X`）按 JSON Pointer 解析；远程/无法解析的引用忽略。
    if let Some(Value::String(reference)) = obj.get("$ref")
        && let Some(pointer) = reference.strip_prefix('#')
        && let Some(target) = root.pointer(pointer)
        && !sub(target, value, original)
    {
        return false;
    }

    if !original.is_null() && !precision::accepts(schema, original) {
        return false;
    }

    if let Some(t) = obj.get("type") {
        match t {
            Value::String(name) if !type_matches(name, value) => return false,
            Value::Array(names)
                if !names
                    .iter()
                    .any(|n| n.as_str().is_some_and(|n| type_matches(n, value))) =>
            {
                return false;
            }
            _ => {}
        }
    }

    if let Some(Value::Array(options)) = obj.get("enum")
        && !options.iter().any(|o| json_eq(o, value))
    {
        return false;
    }
    if let Some(c) = obj.get("const")
        && !json_eq(c, value)
    {
        return false;
    }

    if let Value::Object(map) = value {
        if let Some(Value::Array(req)) = obj.get("required")
            && !req
                .iter()
                .filter_map(Value::as_str)
                .all(|k| map.contains_key(k))
        {
            return false;
        }
        let props = obj.get("properties").and_then(Value::as_object);
        if let Some(props) = props {
            for (k, ps) in props {
                if let Some(v) = map.get(k)
                    && !sub(ps, v, &original[k])
                {
                    return false;
                }
            }
        }
        // 有 patternProperties 时无法在不引入正则的情况下判断“额外”属性，放行。
        let has_pattern_properties = obj.contains_key("patternProperties");
        match obj.get("additionalProperties") {
            _ if has_pattern_properties => {}
            Some(Value::Bool(false)) => {
                if map
                    .keys()
                    .any(|k| !props.is_some_and(|p| p.contains_key(k)))
                {
                    return false;
                }
            }
            Some(extra @ Value::Object(_)) => {
                for (k, v) in map {
                    if !props.is_some_and(|p| p.contains_key(k)) && !sub(extra, v, &original[k]) {
                        return false;
                    }
                }
            }
            _ => {}
        }
    }

    // prefixItems 占用的前缀不受 items 约束。仅对有舍入风险的元组成员补做精度检查。
    if !original.is_null()
        && let Value::Array(arr) = value
        && let Some(prefix) = obj.get("prefixItems").and_then(Value::as_array)
        && !arr
            .iter()
            .zip(prefix)
            .enumerate()
            .all(|(i, (v, ps))| original[i].is_null() || sub(ps, v, &original[i]))
    {
        return false;
    }
    if let Value::Array(arr) = value
        && let Some(items @ (Value::Object(_) | Value::Bool(_))) = obj.get("items")
        && !arr
            .iter()
            .enumerate()
            .skip(
                obj.get("prefixItems")
                    .and_then(Value::as_array)
                    .map_or(0, Vec::len),
            )
            .all(|(i, v)| sub(items, v, &original[i]))
    {
        return false;
    }

    if let Some(Value::Array(list)) = obj.get("allOf")
        && !list.iter().all(|s| sub(s, value, original))
    {
        return false;
    }
    if let Some(Value::Array(list)) = obj.get("anyOf")
        && !list.iter().any(|s| sub(s, value, original))
    {
        return false;
    }
    if let Some(Value::Array(list)) = obj.get("oneOf")
        && !list.iter().any(|s| sub(s, value, original))
    {
        return false;
    }

    true
}

fn type_matches(name: &str, value: &Value) -> bool {
    match name {
        "object" => value.is_object(),
        "array" => value.is_array(),
        "string" => value.is_string(),
        "boolean" => value.is_boolean(),
        "null" => value.is_null(),
        "number" => value.is_number(),
        "integer" => match value {
            Value::Number(n) => {
                n.is_i64()
                    || n.is_u64()
                    || n.as_f64()
                        .is_some_and(|f| f.is_finite() && f.fract() == 0.0)
            }
            _ => false,
        },
        _ => false,
    }
}

fn exact_integer(number: &serde_json::Number) -> Option<i128> {
    number
        .as_i64()
        .map(i128::from)
        .or_else(|| number.as_u64().map(i128::from))
        .or_else(|| {
            let value = number.as_f64()?;
            (value.fract() == 0.0 && value >= i64::MIN as f64 && value < u64::MAX as f64)
                .then_some(value as i128)
        })
}

fn json_eq(a: &Value, b: &Value) -> bool {
    match (a, b) {
        (Value::Number(x), Value::Number(y)) => {
            if x == y {
                return true;
            }
            match (exact_integer(x), exact_integer(y)) {
                (Some(x), Some(y)) => x == y,
                _ => false,
            }
        }
        (Value::Array(x), Value::Array(y)) => {
            x.len() == y.len() && x.iter().zip(y).all(|(a, b)| json_eq(a, b))
        }
        (Value::Object(x), Value::Object(y)) => {
            x.len() == y.len()
                && x.iter()
                    .all(|(k, v)| y.get(k).is_some_and(|w| json_eq(v, w)))
        }
        _ => a == b,
    }
}

/// Finds the last JSON value in `text` (scanning every `{` / `[`candidate, also
/// inside ```json fences) that parses AND conforms to `schema`; returns its compact
/// serialization, preserving the original digits of decimals that would be rounded.
/// The last one wins because models put the verdict after their
/// reasoning, and a loose schema may also match example values quoted earlier.
///
/// Every parsed candidate is skipped as a whole (scanning resumes after its end),
/// so sub-objects nested inside an outer value are never picked. Scalar roots are
/// only accepted when the whole trimmed text (optionally wrapped in a code fence)
/// is that JSON value.
pub(super) fn extract_conforming_json(text: &str, schema: &Schema) -> Option<String> {
    let mut remaining = MAX_VALIDATION_STEPS;
    // 整段文本（或围栏内容）本身就是一个合法值，覆盖标量根
    let whole = strip_fence(text.trim());
    if let Ok(v) = serde_json::from_str::<Value>(whole) {
        return schema.candidate(whole, &v, &mut remaining);
    }

    let bytes = text.as_bytes();
    let mut pos = 0;
    let mut failed = 0;
    let mut last = None;
    while pos < bytes.len() && remaining > 0 {
        // '{' 和 '[' 都是 ASCII，按字节定位必在 char 边界上
        let Some(rel) = bytes[pos..].iter().position(|&b| b == b'{' || b == b'[') else {
            break;
        };
        let start = pos + rel;
        let mut stream = serde_json::Deserializer::from_str(&text[start..]).into_iter::<Value>();
        match stream.next() {
            Some(Ok(v)) => {
                pos = start + stream.byte_offset().max(1);
                if let Some(candidate) = schema.candidate(&text[start..pos], &v, &mut remaining) {
                    last = Some(candidate);
                }
            }
            _ => {
                failed += 1;
                if failed >= MAX_FAILED_PARSES {
                    break;
                }
                pos = start + 1;
            }
        }
    }
    last
}

/// 去掉最外层 ``` / ```json 围栏（若存在）
pub(super) fn strip_fence(s: &str) -> &str {
    let Some(rest) = s.strip_prefix("```") else {
        return s;
    };
    let Some(rest) = rest.strip_suffix("```") else {
        return s;
    };
    // 跳过围栏首行的语言标记
    match rest.find('\n') {
        Some(i) => rest[i + 1..].trim(),
        None => rest.trim(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn range_and_pattern_validation_exclude_invalid_later_candidates() {
        let schema = json!({"type":"object","required":["n"],"properties":{"n":{"type":"integer","minimum":1,"maximum":10}}});
        assert_eq!(
            extract_conforming_json(r#"result {"n":7} then {"n":99}"#, &schema).as_deref(),
            Some(r#"{"n":7}"#)
        );
        for input in [r#"{"n":0}"#, r#"{"n":99}"#] {
            assert!(extract_conforming_json(input, &schema).is_none());
        }
        let code = json!({"oneOf":[{"pattern":"^[A-Z]+$"},{"pattern":"^[0-9]+$"}]});
        assert!(conforms(&code, &json!("ABC")));
        assert!(!conforms(&code, &json!("ABC1")));
        assert!(!conforms(&json!({"minItems":2}), &json!([1])));
        let tuple = json!({"prefixItems":[{"type":"integer"}],"items":false});
        assert!(conforms(&tuple, &json!([1])));
        assert!(!conforms(&tuple, &json!([1, 2])));
    }

    fn extract_conforming_json(text: &str, schema: &Value) -> Option<String> {
        super::extract_conforming_json(text, &Schema::compile(schema.clone()).ok()?)
    }

    #[test]
    fn validation_budget_bounds_recursive_and_branching_references() {
        assert!(Schema::compile(json!({"anyOf":[true,{"not":{"$ref":"#"}}]})).is_err());
        let tree = json!({"type":"object","properties":{"child":{"$ref":"#"}}});
        assert!(conforms(&tree, &json!({"child":{"child":{}}})));
        for keyword in ["anyOf", "oneOf"] {
            let schema = json!({keyword: [{"$ref": "#"}, {"$ref": "#"}]});
            let mut remaining = 500;
            assert!(!conforms_with_budget(&schema, &json!({}), &mut remaining));
            assert_eq!(remaining, 0);
            assert_eq!(extract_conforming_json("{} {}", &schema), None);
        }
    }

    #[test]
    fn numeric_constraints_preserve_integer_precision() {
        assert!(!conforms(
            &json!({"const": 9007199254740992u64}),
            &json!(9007199254740993u64)
        ));
        assert!(!conforms(
            &json!({"enum": [9007199254740992.0]}),
            &json!(9007199254740993u64)
        ));
        assert!(!json_eq(&json!(u64::MAX), &json!(u64::MAX as f64)));
        assert!(json_eq(&json!(i64::MIN), &json!(i64::MIN as f64)));
        assert!(json_eq(
            &json!(9007199254740992u64),
            &json!(9007199254740992.0)
        ));
        assert!(json_eq(&json!(1), &json!(1.0)));
        assert!(json_eq(&json!(1.5), &json!(1.5)));
    }

    #[test]
    fn numeric_candidates_must_not_round_into_valid_answers() {
        for (input, schema) in [
            ("9007199254740992.5", json!({"type":"integer"})),
            ("10.0000000000000001", json!({"maximum":10})),
            ("-10.0000000000000001", json!({"minimum":-10})),
            ("1e-999999", json!({"const":0})),
            ("1e-999999", json!({"type":["integer","null"]})),
            (
                "[9007199254740992.5]",
                json!({"prefixItems":[{"type":"integer"}]}),
            ),
            ("10.0000000000000001", json!({"multipleOf":0.01})),
            (r#"{"n":1.0000000000000001}"#, json!({"enum":[{"n":1}]})),
            (
                r#"{"n":[100000000000000001e-16]}"#,
                json!({"properties":{"n":{"items":{"$ref":"#/$defs/n"}}},"$defs":{"n":{"maximum":10}}}),
            ),
        ] {
            assert_eq!(extract_conforming_json(input, &schema), None, "{input}");
        }
        let schema = json!({"items":{"type":"integer"}});
        assert_eq!(
            extract_conforming_json("first [7] then [9007199254740992.5]", &schema).as_deref(),
            Some("[7]")
        );
    }

    #[test]
    fn valid_decimal_candidates_survive_without_mutation() {
        let schema = json!({"type":"object","properties":{"n":{"type":"array","items":{
            "type":"number","minimum":-11,"maximum":11}}}});
        let raw =
            r#"{"a":"1.0000000000000001","n":[1,10.0000000000000001,-10.0000000000000001,0.125]}"#;
        assert_eq!(extract_conforming_json(raw, &schema).as_deref(), Some(raw));
        let text = format!("first {raw} then {{\"n\":[11.0000000000000001]}}");
        assert_eq!(
            extract_conforming_json(&text, &schema).as_deref(),
            Some(raw)
        );
        for text in ["-0.0", "10e-1", "1.00000000000000000000"] {
            assert!(extract_conforming_json(text, &json!({"type":"integer"})).is_some());
        }
        assert_eq!(
            extract_conforming_json(r#"{"n":0, "n": [ 1.0000000000000001 ]}"#, &schema).as_deref(),
            Some(r#"{"n":[1.0000000000000001]}"#)
        );
    }

    #[test]
    fn numeric_candidates_keep_distinct_large_integers() {
        for (keyword, bound, first, last) in [
            (
                "maximum",
                9007199254740992u64,
                "9007199254740992",
                "9007199254740993",
            ),
            (
                "minimum",
                9007199254740993u64,
                "9007199254740993",
                "9007199254740992",
            ),
            (
                "exclusiveMinimum",
                9007199254740992u64,
                "9007199254740993",
                "9007199254740992",
            ),
        ] {
            let schema = json!({"items":{keyword:bound}});
            let text = format!("first [{first}] then [{last}]");
            assert_eq!(
                extract_conforming_json(&text, &schema),
                Some(format!("[{first}]")),
                "{keyword}"
            );
        }
    }

    fn goal_schema() -> Value {
        json!({
            "type": "object",
            "properties": {
                "ok": {"type": "boolean"},
                "reason": {"type": "string"},
                "impossible": {"type": "boolean"}
            },
            "required": ["ok", "reason"],
            "additionalProperties": false
        })
    }

    fn extract(text: &str) -> Option<String> {
        extract_conforming_json(text, &goal_schema())
    }

    // ---- system_instruction ----

    #[test]
    fn instruction_has_marker_and_pretty_schema() {
        let schema = goal_schema();
        let s = system_instruction(&schema);
        assert!(s.starts_with(MARKER));
        assert!(s.contains(&serde_json::to_string_pretty(&schema).unwrap()));
        assert!(s.contains("ONLY a single JSON value"));
        assert!(s.contains("code fences"));
    }

    // ---- conforms ----

    #[test]
    fn type_keyword() {
        assert!(conforms(&json!({"type": "object"}), &json!({})));
        assert!(!conforms(&json!({"type": "object"}), &json!([])));
        assert!(conforms(&json!({"type": "array"}), &json!([1])));
        assert!(!conforms(&json!({"type": "array"}), &json!({})));
        assert!(conforms(&json!({"type": "string"}), &json!("a")));
        assert!(!conforms(&json!({"type": "string"}), &json!(1)));
        assert!(conforms(&json!({"type": "boolean"}), &json!(false)));
        assert!(!conforms(&json!({"type": "boolean"}), &json!("false")));
        assert!(conforms(&json!({"type": "null"}), &json!(null)));
        assert!(!conforms(&json!({"type": "null"}), &json!(0)));
        assert!(conforms(&json!({"type": "number"}), &json!(1.5)));
        assert!(!conforms(&json!({"type": "number"}), &json!("1.5")));
        assert!(!conforms(&json!({"type": "bogus"}), &json!(1)));
    }

    #[test]
    fn type_array() {
        let s = json!({"type": ["string", "null"]});
        assert!(conforms(&s, &json!("x")));
        assert!(conforms(&s, &json!(null)));
        assert!(!conforms(&s, &json!(1)));
    }

    #[test]
    fn integer_vs_number() {
        let int = json!({"type": "integer"});
        assert!(conforms(&int, &json!(1)));
        assert!(conforms(&int, &json!(1.0)));
        assert!(conforms(&int, &json!(-7)));
        assert!(!conforms(&int, &json!(1.5)));
        assert!(!conforms(&int, &json!("1")));
        let num = json!({"type": "number"});
        assert!(conforms(&num, &json!(1)));
        assert!(conforms(&num, &json!(1.0)));
    }

    #[test]
    fn required_keyword() {
        let s = json!({"required": ["a", "b"]});
        assert!(conforms(&s, &json!({"a": 1, "b": 2, "c": 3})));
        assert!(!conforms(&s, &json!({"a": 1})));
        // 非 object 时忽略
        assert!(conforms(&s, &json!([1])));
    }

    #[test]
    fn properties_keyword() {
        let s = json!({"properties": {"a": {"type": "integer"}}});
        assert!(conforms(&s, &json!({})));
        assert!(conforms(&s, &json!({"a": 1, "other": "x"})));
        assert!(!conforms(&s, &json!({"a": "x"})));
        // 非 object 时忽略
        assert!(conforms(&s, &json!("str")));
    }

    #[test]
    fn nested_properties() {
        let s = json!({
            "type": "object",
            "properties": {
                "a": {
                    "type": "object",
                    "properties": {"b": {"type": "array", "items": {"type": "string"}}},
                    "required": ["b"]
                }
            },
            "required": ["a"]
        });
        assert!(conforms(&s, &json!({"a": {"b": ["x", "y"]}})));
        assert!(!conforms(&s, &json!({"a": {}})));
        assert!(!conforms(&s, &json!({"a": {"b": ["x", 1]}})));
        assert!(!conforms(&s, &json!({"a": 1})));
    }

    #[test]
    fn additional_properties_false() {
        let s = json!({"properties": {"a": {}}, "additionalProperties": false});
        assert!(conforms(&s, &json!({"a": 1})));
        assert!(conforms(&s, &json!({})));
        assert!(!conforms(&s, &json!({"a": 1, "b": 2})));
        // 无 properties 时任何 key 都是额外的
        let s = json!({"additionalProperties": false});
        assert!(conforms(&s, &json!({})));
        assert!(!conforms(&s, &json!({"x": 1})));
        // 非 object 值忽略
        assert!(conforms(&s, &json!([1])));
    }

    #[test]
    fn additional_properties_schema_and_true() {
        let s = json!({"properties": {"a": {}}, "additionalProperties": {"type": "integer"}});
        assert!(conforms(&s, &json!({"a": "anything", "b": 1})));
        assert!(!conforms(&s, &json!({"a": 1, "b": "x"})));
        let s = json!({"properties": {"a": {}}, "additionalProperties": true});
        assert!(conforms(&s, &json!({"a": 1, "b": "x"})));
        let s = json!({"properties": {"a": {}}});
        assert!(conforms(&s, &json!({"a": 1, "b": "x"})));
    }

    #[test]
    fn enum_keyword() {
        let s = json!({"enum": ["a", 1, null, {"k": [1]}]});
        assert!(conforms(&s, &json!("a")));
        assert!(conforms(&s, &json!(1)));
        assert!(conforms(&s, &json!(1.0)));
        assert!(conforms(&s, &json!(null)));
        assert!(conforms(&s, &json!({"k": [1]})));
        assert!(!conforms(&s, &json!("b")));
        assert!(!conforms(&s, &json!({"k": [2]})));
    }

    #[test]
    fn const_keyword() {
        let s = json!({"const": {"a": 1}});
        assert!(conforms(&s, &json!({"a": 1})));
        assert!(!conforms(&s, &json!({"a": 2})));
        assert!(!conforms(&json!({"const": "x"}), &json!("y")));
        assert!(conforms(&json!({"const": null}), &json!(null)));
    }

    #[test]
    fn items_keyword() {
        let s = json!({"type": "array", "items": {"type": "number"}});
        assert!(conforms(&s, &json!([])));
        assert!(conforms(&s, &json!([1, 2.5])));
        assert!(!conforms(&s, &json!([1, "x"])));
        // 当前草案的 tuple 使用 prefixItems
        let s = json!({"prefixItems": [{"type": "string"}]});
        assert!(!conforms(&s, &json!([1, 2])));
        // 非数组忽略
        let s = json!({"items": {"type": "string"}});
        assert!(conforms(&s, &json!({"a": 1})));
    }

    #[test]
    fn any_one_all_of() {
        let any = json!({"anyOf": [{"type": "string"}, {"type": "integer"}]});
        assert!(conforms(&any, &json!("x")));
        assert!(conforms(&any, &json!(2)));
        assert!(!conforms(&any, &json!(true)));

        // 1 同时匹配 number 与 integer -> oneOf 失败
        let one = json!({"oneOf": [{"type": "number"}, {"type": "integer"}]});
        assert!(!conforms(&one, &json!(1)));
        assert!(conforms(&one, &json!(1.5)));
        assert!(!conforms(&one, &json!("x")));

        let all = json!({"allOf": [{"type": "object"}, {"required": ["a"]}]});
        assert!(conforms(&all, &json!({"a": 1})));
        assert!(!conforms(&all, &json!({})));
    }

    #[test]
    fn boolean_and_trivial_schemas() {
        assert!(conforms(&json!(true), &json!({"x": 1})));
        assert!(!conforms(&json!(false), &json!(null)));
        assert!(conforms(&json!({}), &json!([1, 2])));
        assert!(!conforms(&json!("weird"), &json!(1)));
        assert!(!conforms(&json!(null), &json!(1)));
        // 属性 schema 为 false：出现即失败
        let s = json!({"properties": {"a": false}});
        assert!(conforms(&s, &json!({})));
        assert!(!conforms(&s, &json!({"a": 1})));
    }

    #[test]
    fn unknown_keywords_ignored() {
        let s = json!({"type": "string", "x-foo": 1});
        assert!(conforms(&s, &json!("a")));
    }

    #[test]
    fn local_ref_and_defs() {
        let schema = json!({
            "$ref": "#/$defs/R",
            "$defs": {
                "R": {
                    "type": "object",
                    "properties": {"inner": {"$ref": "#/$defs/I"}},
                    "required": ["inner"]
                },
                "I": {"type": "string"}
            }
        });
        assert!(conforms(&schema, &json!({"inner": "x"})));
        assert!(!conforms(&schema, &json!({"inner": 1})));
        assert!(!conforms(&schema, &json!({})));
        assert!(!conforms(&schema, &json!([1])));
        // 无法解析的引用不能通过校验
        assert!(!conforms(&json!({"$ref": "#/$defs/missing"}), &json!(1)));
        assert!(!conforms(
            &json!({"$ref": "https://example.com/s.json"}),
            &json!(1)
        ));
        // 不会因自引用 schema 栈溢出
        assert!(!conforms(&json!({"$ref": "#"}), &json!(1)));
        assert_eq!(
            extract_conforming_json("see [1] and {\"note\":1} then {\"inner\":\"ok\"}", &schema)
                .as_deref(),
            Some("{\"inner\":\"ok\"}")
        );
    }

    #[test]
    fn pattern_properties_relaxes_additional_properties() {
        let schema = json!({
            "type": "object",
            "patternProperties": {"^x-": {"type": "string"}},
            "additionalProperties": false
        });
        assert!(conforms(&schema, &json!({"x-a": "v"})));
    }

    #[test]
    fn recursion_guard() {
        // 构造远超深度上限的嵌套 schema 和对应 value
        let depth = 500;
        let mut schema = json!({"type": "integer"});
        let mut value = json!(1);
        for _ in 0..depth {
            schema = json!({"type": "array", "items": schema});
            value = json!([value]);
        }
        // 不 panic / 不栈溢出，超限视为不符合
        assert!(!conforms(&schema, &value));
        // 浅层仍然正常
        let mut schema = json!({"type": "integer"});
        let mut value = json!(1);
        for _ in 0..10 {
            schema = json!({"type": "array", "items": schema});
            value = json!([value]);
        }
        assert!(conforms(&schema, &value));
    }

    // ---- extract_conforming_json ----

    #[test]
    fn extract_pure_json() {
        assert_eq!(
            extract(r#"{"ok":true,"reason":"done"}"#).as_deref(),
            Some(r#"{"ok":true,"reason":"done"}"#)
        );
        // 紧凑化
        assert_eq!(
            extract("  {\n \"ok\": false,\n \"reason\": \"no\"\n}\n").as_deref(),
            Some(r#"{"ok":false,"reason":"no"}"#)
        );
    }

    #[test]
    fn extract_after_prose_openings() {
        for prefix in [
            "The condition is not met yet. ",
            "I'm checking the files first. ",
            "The core condition holds.\n\n",
            "The core con",
        ] {
            let text = format!(r#"{prefix}{{"ok":true,"reason":"done"}}"#);
            assert_eq!(
                extract(&text).as_deref(),
                Some(r#"{"ok":true,"reason":"done"}"#),
                "prefix: {prefix:?}"
            );
        }
    }

    #[test]
    fn extract_none_without_json() {
        assert_eq!(extract("Nothing structured here."), None);
        assert_eq!(extract(""), None);
        assert_eq!(extract("   \n"), None);
        assert_eq!(extract("{ not json"), None);
        assert_eq!(extract("[unclosed"), None);
        assert_eq!(extract("}{]["), None);
    }

    #[test]
    fn extract_skips_nonconforming_then_picks_conforming() {
        let text = r#"First try: {"ok":"yes"} but actually {"ok":true,"reason":"fine"}"#;
        assert_eq!(
            extract(text).as_deref(),
            Some(r#"{"ok":true,"reason":"fine"}"#)
        );
        // 缺 required 与多余字段同样被跳过
        let text = r#"{"ok":true} {"ok":true,"reason":"r","extra":1} {"ok":false,"reason":"z"}"#;
        assert_eq!(
            extract(text).as_deref(),
            Some(r#"{"ok":false,"reason":"z"}"#)
        );
    }

    #[test]
    fn extract_prefers_last_conforming_value_with_loose_schema() {
        let loose = json!({"type": "object", "properties": {"answer": {"type": "string"}}});
        let text = r#"Use {} for an empty config. {"answer":"42"}"#;
        assert_eq!(
            extract_conforming_json(text, &loose).as_deref(),
            Some(r#"{"answer":"42"}"#)
        );
        // 后面的合规值胜出，但被扫过的外层值里的子对象不会被单独选中
        let text = r#"{"answer":"draft"} then {"wrapper":{"answer":"inner"}}"#;
        assert_eq!(
            extract_conforming_json(text, &loose).as_deref(),
            Some(r#"{"wrapper":{"answer":"inner"}}"#)
        );
    }

    #[test]
    fn extract_from_code_fence() {
        let text = "Here is the result:\n```json\n{\"ok\": true, \"reason\": \"all good\"}\n```\nHope that helps!";
        assert_eq!(
            extract(text).as_deref(),
            Some(r#"{"ok":true,"reason":"all good"}"#)
        );
        let text = "```\n{\"ok\": true, \"reason\": \"x\"}\n```";
        assert_eq!(
            extract(text).as_deref(),
            Some(r#"{"ok":true,"reason":"x"}"#)
        );
    }

    #[test]
    fn extract_braces_inside_strings() {
        let text = r#"Result: {"ok":true,"reason":"use {x} and } and \" quote {"} trailing"#;
        let got = extract(text).expect("should extract");
        let v: Value = serde_json::from_str(&got).unwrap();
        assert_eq!(v["reason"], "use {x} and } and \" quote {");
    }

    #[test]
    fn extract_with_stray_braces_in_prose() {
        let text = r#"I saw a { in the file and a [ too, e.g. [note]. {"ok":true,"reason":"r"}"#;
        assert_eq!(
            extract(text).as_deref(),
            Some(r#"{"ok":true,"reason":"r"}"#)
        );
    }

    #[test]
    fn extract_does_not_pick_nested_from_nonconforming_outer() {
        // 外层不符合（多余字段 wrapper），内层符合但不应被选中
        let text = r#"{"wrapper":{"ok":true,"reason":"inner"}}"#;
        assert_eq!(extract(text), None);
        let text = r#"{"ok":true,"reason":"r","extra":{"ok":true,"reason":"inner"}}"#;
        assert_eq!(extract(text), None);
        // 外层是数组同理
        let text = r#"[{"ok":true,"reason":"inner"}]"#;
        assert_eq!(extract(text), None);
    }

    #[test]
    fn extract_unicode_and_emoji() {
        let text =
            "完成了 🎉 条件已满足。\n{\"ok\":true,\"reason\":\"文件已创建 ✅ {ok}\"}\n谢谢 😀";
        let got = extract(text).expect("should extract");
        let v: Value = serde_json::from_str(&got).unwrap();
        assert_eq!(v["reason"], "文件已创建 ✅ {ok}");
        // 多字节字符紧邻 '{' / '['
        assert_eq!(extract("日本語{[é😀{"), None);
        assert!(extract("😀{\"ok\":true,\"reason\":\"😀\"}😀").is_some());
    }

    #[test]
    fn extract_array_root_and_scalar_root() {
        let arr = json!({"type": "array", "items": {"type": "integer"}});
        assert_eq!(
            extract_conforming_json("Numbers: [1, 2, 3] ok", &arr).as_deref(),
            Some("[1,2,3]")
        );
        let s = json!({"type": "string"});
        assert_eq!(
            extract_conforming_json(" \"hello\" ", &s).as_deref(),
            Some("\"hello\"")
        );
        // 标量不从 prose 中提取
        assert_eq!(extract_conforming_json("say \"hello\" now", &s), None);
        let n = json!({"type": "integer"});
        assert_eq!(extract_conforming_json("42", &n).as_deref(), Some("42"));
        assert_eq!(
            extract_conforming_json("```json\n42\n```", &n).as_deref(),
            Some("42")
        );
        assert_eq!(extract_conforming_json("the answer is 42", &n), None);
        let b = json!({"type": "boolean"});
        assert_eq!(extract_conforming_json("true", &b).as_deref(), Some("true"));
    }

    #[test]
    fn extract_pathological_inputs_finish_fast() {
        let start = std::time::Instant::now();
        assert_eq!(extract(&"{".repeat(100_000)), None);
        assert_eq!(extract(&"[".repeat(100_000)), None);
        assert_eq!(extract(&"{\"a\":".repeat(50_000)), None);
        assert_eq!(extract(&"{[".repeat(50_000)), None);
        assert_eq!(extract(&"[1,".repeat(30_000)), None);
        assert!(
            start.elapsed() < std::time::Duration::from_secs(10),
            "took {:?}",
            start.elapsed()
        );
    }

    #[test]
    fn extract_many_nonconforming_values_is_linear() {
        let mut text = r#"{"ok":1} "#.repeat(20_000);
        text.push_str(r#"{"ok":true,"reason":"end"}"#);
        assert_eq!(
            extract(&text).as_deref(),
            Some(r#"{"ok":true,"reason":"end"}"#)
        );
    }
}
