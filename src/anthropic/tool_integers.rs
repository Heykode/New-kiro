//! 只对已完整接收的 OpenAI 函数参数做整数兼容。严格的 i64 解码器不接受 2.0。
use serde_json::Value;

/// 只保留声明为 integer 的路径，避免为每个工具再复制一份完整 schema。
#[derive(Clone, Debug)]
pub(super) enum IntegerFields {
    Integer,
    Array(Box<Self>),
    Object(Vec<(String, Self)>),
}

impl IntegerFields {
    pub fn from_schema(schema: &Value) -> Option<Self> {
        match schema.get("type").and_then(Value::as_str) {
            Some("integer") => Some(Self::Integer),
            Some("array") if schema.get("prefixItems").is_none() => {
                Self::from_schema(schema.get("items")?).map(|items| Self::Array(Box::new(items)))
            }
            Some("object") | None if schema.get("type").is_none_or(Value::is_string) => {
                let fields: Vec<_> = schema
                    .get("properties")?
                    .as_object()?
                    .iter()
                    .filter_map(|(k, v)| Self::from_schema(v).map(|field| (k.clone(), field)))
                    .collect();
                (!fields.is_empty()).then_some(Self::Object(fields))
            }
            _ => None,
        }
    }

    pub fn normalize(&self, input: &mut Value) -> bool {
        let mut changed = false;
        match (self, input) {
            (Self::Integer, Value::Number(number)) if number.is_f64() => {
                if let Some(n) = number.as_f64()
                    && n.fract() == 0.0
                    && n.abs() < (1u64 << 53) as f64
                {
                    *number = (n as i64).into();
                    changed = true;
                }
            }
            (Self::Array(items), Value::Array(values)) => {
                for v in values {
                    changed |= items.normalize(v);
                }
            }
            (Self::Object(fields), Value::Object(values)) => {
                for (key, field) in fields {
                    if let Some(value) = values.get_mut(key) {
                        changed |= field.normalize(value);
                    }
                }
            }
            _ => {}
        }
        changed
    }

    pub fn normalize_json(&self, args: &mut String) {
        if let Ok(mut input) = serde_json::from_str(args)
            && self.normalize(&mut input)
        {
            *args = input.to_string();
        }
    }
}

#[test]
fn nested_tool_arguments_protect_untyped_and_unsafe_numbers() {
    use serde_json::json;
    let fields = IntegerFields::from_schema(&json!({"properties":{
        "counts":{"type":"array","items":{"type":"integer"}},
        "nested":{"properties":{"limit":{"type":"integer"}}},
        "ratio":{"type":"number"}, "other":{"type":["integer","string"]}
    }}))
    .unwrap();
    let mut input = json!({"counts":[2.0, 2.5, "2.0", 9007199254740992.0, 9007199254740993u64],
        "nested":{"limit":-3.0}, "ratio":1.0, "other":4.0, "extra":5.0});
    assert!(fields.normalize(&mut input));
    assert_eq!(input["nested"]["limit"].as_i64(), Some(-3));
    assert_eq!(
        input["counts"],
        json!([2, 2.5, "2.0", 9007199254740992.0, 9007199254740993u64])
    );
    for key in ["ratio", "other", "extra"] {
        assert!(input[key].is_f64());
    }
}
