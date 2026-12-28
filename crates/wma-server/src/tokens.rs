//! 极简 token 估算（无外部词表依赖）。
//!
//! 规则：CJK 字符按 1 token，其余按 4 字符 1 token。
//! 只用于 usage 字段展示，不参与任何上游逻辑。

pub fn estimate(text: &str) -> u64 {
    let mut cjk = 0u64;
    let mut other = 0u64;
    for ch in text.chars() {
        if is_cjk(ch) {
            cjk += 1;
        } else {
            other += 1;
        }
    }
    cjk + other.div_ceil(4).max(0)
}

fn is_cjk(c: char) -> bool {
    matches!(c as u32,
        0x4E00..=0x9FFF
        | 0x3400..=0x4DBF
        | 0xF900..=0xFAFF
        | 0x3040..=0x30FF
        | 0xAC00..=0xD7AF
        | 0x2E80..=0x2EFF
        | 0x3000..=0x303F
        | 0xFF00..=0xFFEF
    )
}

/// 估算一次请求的 prompt tokens。
pub fn estimate_messages(messages: &[serde_json::Value]) -> u64 {
    let mut total = 0u64;
    for m in messages {
        total += 4; // 消息框架开销
        if let Some(role) = m.get("role").and_then(|r| r.as_str()) {
            total += estimate(role);
        }
        match m.get("content") {
            Some(serde_json::Value::String(s)) => total += estimate(s),
            Some(serde_json::Value::Array(items)) => {
                for i in items {
                    if let Some(t) = i.get("text").and_then(|t| t.as_str()) {
                        total += estimate(t);
                    } else if i.get("type").and_then(|t| t.as_str()) == Some("image_url") {
                        total += 85; // 约一张图
                    }
                }
            }
            _ => {}
        }
    }
    total
}
