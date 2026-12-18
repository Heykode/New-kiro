//! 参考 dalsoop/opencodex 的 Kiro decimal 与 mxw13579/codex2api 的精度测试。
//! 仅在已解析的 JSON 中读取原始数字，不展开指数，不改变全局 serde_json 特性。
use serde_json::{Value, value::RawValue};
use std::{cmp::Ordering, collections::BTreeMap};

// 只替换数字叶子；保留 serde_json 的转义、紧凑输出和重复键取最后一个值的行为。
pub(super) struct Exact<'a>(pub &'a Value, pub &'a Value);

impl serde::Serialize for Exact<'_> {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let Self(value, original) = *self;
        match (value, original) {
            (Value::Number(_), Value::String(raw)) => serde_json::from_str::<&RawValue>(raw)
                .map_err(serde::ser::Error::custom)?
                .serialize(serializer),
            (Value::Array(items), Value::Array(_)) => serializer.collect_seq(
                items
                    .iter()
                    .enumerate()
                    .map(|(i, v)| Exact(v, &original[i])),
            ),
            (Value::Object(map), Value::Object(_)) => {
                serializer.collect_map(map.iter().map(|(key, v)| (key, Exact(v, &original[key]))))
            }
            _ => value.serialize(serializer),
        }
    }
}

// 已经经过 JSON 解析器的语法检查。按符号、首个有效数字的位置、有效数字比较。
// 指数饱和，不创建与指数大小成比例的字符串。
fn decimal(text: &str) -> (i8, i64, String) {
    let unsigned = text.strip_prefix('-').unwrap_or(text);
    let (mantissa, exponent) = unsigned.split_once(['e', 'E']).unwrap_or((unsigned, "0"));
    let exponent = exponent.parse::<i64>().unwrap_or_else(|_| {
        if exponent.starts_with('-') {
            i64::MIN
        } else {
            i64::MAX
        }
    });
    let point = mantissa.find('.').unwrap_or(mantissa.len());
    let digits = mantissa.replace('.', "");
    let significant = digits.trim_start_matches('0');
    if significant.is_empty() {
        return (0, 0, String::new());
    }
    let offset = point as i64 - (digits.len() - significant.len()) as i64;
    let sign = if unsigned == text { 1 } else { -1 };
    (
        sign,
        exponent.saturating_add(offset),
        significant.trim_end_matches('0').to_owned(),
    )
}

fn has_float(value: &Value) -> bool {
    match value {
        Value::Object(map) => map.values().any(has_float),
        Value::Array(list) => list.iter().any(has_float),
        _ => value.is_f64(),
    }
}

// 与 value 同路径的稀疏记录：仅保存经浮点转换后数值发生改变的原文。
pub(super) fn rounded_numbers(raw: &str, value: &Value) -> Option<Value> {
    if !has_float(value) {
        return Some(Value::Null);
    }
    match value {
        Value::Number(n) if decimal(raw) != decimal(&n.to_string()) => {
            Some(Value::String(raw.into()))
        }
        Value::Array(items) => {
            let sources = serde_json::from_str::<Vec<&RawValue>>(raw).ok()?;
            let mut out = Vec::new();
            for (i, (item, source)) in items.iter().zip(sources).enumerate() {
                let child = rounded_numbers(source.get(), item)?;
                if !child.is_null() {
                    out.resize(i, Value::Null);
                    out.push(child);
                }
            }
            Some(if out.is_empty() {
                Value::Null
            } else {
                Value::Array(out)
            })
        }
        Value::Object(map) => {
            let sources = serde_json::from_str::<BTreeMap<String, &RawValue>>(raw).ok()?;
            let mut out = serde_json::Map::new();
            for (key, item) in map {
                let child = rounded_numbers(sources.get(key)?.get(), item)?;
                if !child.is_null() {
                    out.insert(key.clone(), child);
                }
            }
            Some(if out.is_empty() {
                Value::Null
            } else {
                Value::Object(out)
            })
        }
        _ => Some(Value::Null),
    }
}

pub(super) fn accepts(schema: &Value, original: &Value) -> bool {
    // const / enum 只能包含已解析的数值，不能以舍入后的相等放行（包括嵌套对象）。
    if schema.get("const").is_some() || schema.get("enum").is_some() {
        return false;
    }
    let Some(raw) = original.as_str() else {
        return true;
    };
    let value = decimal(raw);
    let types = &schema["type"];
    let requires_integer = types == "integer"
        || types.as_array().is_some_and(|list| {
            list.iter().any(|t| t == "integer") && !list.iter().any(|t| t == "number")
        });
    if requires_integer && value.1 < value.2.len() as i64 {
        return false;
    }
    // 两边的有效数字都没有尾零。除数来自已解析的 schema，最多 20 位。
    // 分段取模，无需把模型给出的整串数字或指数展开为大整数。
    if let Value::Number(divisor) = &schema["multipleOf"] {
        let (_, point, digits) = decimal(&divisor.to_string());
        let Ok(divisor) = digits.parse::<u128>() else {
            return false;
        };
        let shift = value
            .1
            .saturating_sub(value.2.len() as i64)
            .saturating_sub(point - digits.len() as i64);
        // f64 能表示的正数对应的十进制数量级在 -324 到 309 之间。
        if !(0..=700).contains(&shift) || divisor == 0 {
            return false;
        }
        let remainder = value
            .2
            .bytes()
            .chain(std::iter::repeat_n(b'0', shift as usize))
            .fold(0u128, |r, b| (r * 10 + u128::from(b - b'0')) % divisor);
        if remainder != 0 {
            return false;
        }
    }
    for (key, forbidden, exclusive) in [
        ("maximum", Ordering::Greater, false),
        ("minimum", Ordering::Less, false),
        ("exclusiveMaximum", Ordering::Greater, true),
        ("exclusiveMinimum", Ordering::Less, true),
    ] {
        if let Value::Number(bound) = &schema[key] {
            let other = decimal(&bound.to_string());
            let order = if value.0 < 0 && other.0 < 0 {
                other.cmp(&value)
            } else {
                value.cmp(&other)
            };
            if order == forbidden || (exclusive && order.is_eq()) {
                return false;
            }
        }
    }
    true
}
