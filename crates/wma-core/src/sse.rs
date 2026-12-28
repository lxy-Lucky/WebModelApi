//! 新版 conversation SSE：帧解析 + 事件语义 + 回合状态机。
//!
//! 实测帧形（2026-12-27）：
//! ```text
//! event: delta_encoding
//! data: "v1"
//!
//! event: delta
//! data: {"p":"","o":"add","v":{"message":{...},"conversation_id":"..."},"c":0}
//! ```
//! 文本可能整段出现在 message 里，也可能走 `/message/content/parts/0` 的 `append`，
//! 两条路径都必须支持。

use serde_json::{json, Value};
use std::collections::HashMap;

/// SSE 帧：一个 `event:` + 若干 `data:`，空行分隔。
#[derive(Debug, Clone, Default)]
pub struct SseFrame {
    pub event: Option<String>,
    pub data: String,
}

/// 增量解析器。喂字节，吐帧。
#[derive(Default)]
pub struct SseParser {
    event: Option<String>,
    data: String,
    pending: bool,
}

impl SseParser {
    pub fn new() -> Self {
        Self::default()
    }

    /// 喂一段文本（可跨调用），返回本次解析出的完整帧。
    pub fn feed(&mut self, chunk: &str) -> Vec<SseFrame> {
        let mut out = Vec::new();
        for line in chunk.split('\n') {
            let line = line.strip_suffix('\r').unwrap_or(line);
            if line.is_empty() {
                if self.pending {
                    out.push(SseFrame {
                        event: self.event.take(),
                        data: std::mem::take(&mut self.data),
                    });
                    self.pending = false;
                }
                continue;
            }
            self.pending = true;
            if let Some(rest) = line.strip_prefix("event:") {
                self.event = Some(rest.trim().to_string());
            } else if let Some(rest) = line.strip_prefix("data:") {
                if !self.data.is_empty() {
                    self.data.push('\n');
                }
                // 官方偶发 data: 前带空格
                self.data.push_str(rest.strip_prefix(' ').unwrap_or(rest));
            } else if let Some(rest) = line.strip_prefix("id:") {
                let _ = rest;
            } else if let Some(rest) = line.strip_prefix("retry:") {
                let _ = rest;
            }
        }
        out
    }

    /// 流结束时冲刷未闭合的帧。
    pub fn flush(&mut self) -> Vec<SseFrame> {
        if self.pending {
            self.pending = false;
            vec![SseFrame {
                event: self.event.take(),
                data: std::mem::take(&mut self.data),
            }]
        } else {
            vec![]
        }
    }
}

/// 对外暴露的回合输出。
#[derive(Debug, Clone)]
pub enum TurnOutput {
    Text(String),
    ConversationId(String),
    ModelSlug(String),
    Finish(String),
    /// 上游生成的图片（role=tool + image_gen/t2uay3k + metadata.generation）
    Image {
        file_id: String,
        conversation_id: Option<String>,
    },
    /// assistant 消息 id，续聊时作为 parent_message_id 回传
    MessageId(String),
    Done,
    /// 需要忽略（隐藏系统消息、marker、ads 等）
    Skip,
}

/// 回合状态机：维护消息表，产出增量文本。
#[derive(Default)]
pub struct TurnState {
    pub conversation_id: Option<String>,
    pub model_slug: Option<String>,
    /// 最后一条 assistant 消息 id（续聊用）
    pub last_message_id: Option<String>,
    /// 当前 assistant 消息 id
    current: Option<String>,
    /// 最近一次消息事件的 id —— 补丁本身不带消息 id，靠它判断补丁属于谁
    patch_target: Option<String>,
    /// 已产出的文本长度（字节）
    emitted: usize,
    /// 当前 assistant 全文
    text: String,
    pub finish: Option<String>,
    pub done: bool,
    pub hidden_messages: usize,
    pub assistant_messages: usize,
    pub images: usize,
    cursor_order: Vec<String>,
    messages: HashMap<String, Msg>,
}

#[derive(Debug, Clone, Default)]
struct Msg {
    role: Option<String>,
    /// author.name —— 图片工具是 `image_gen` 或以 `t2uay3k` 开头
    name: Option<String>,
    channel: Option<String>,
    /// 发送目标；非 `all` 表示发给内部工具，不能当正文
    recipient: String,
    hidden: bool,
    text: String,
    model_slug: Option<String>,
}

impl TurnState {
    pub fn new() -> Self {
        Self::default()
    }

    /// 完整文本（非流式聚合用）。
    pub fn full_text(&self) -> &str {
        &self.text
    }

    pub fn feed_payload(&mut self, data: &str) -> Vec<TurnOutput> {
        let mut out = Vec::new();
        let trimmed = data.trim();
        if trimmed.is_empty() {
            return out;
        }

        // 纯字符串帧：协议标记 "v1"，或省略路径的文本增量
        if trimmed.starts_with('"') {
            if let Ok(Value::String(s)) = serde_json::from_str::<Value>(trimmed) {
                if s == "v1" || s.is_empty() {
                    return out;
                }
                // 被当成文本增量
                self.append_text(&s, &mut out);
            }
            return out;
        }

        let obj: Value = match serde_json::from_str(trimmed) {
            Ok(v) => v,
            Err(_) => return out,
        };

        // 事件对象
        if let Some(ty) = obj.get("type").and_then(|v| v.as_str()) {
            self.on_typed(ty, &obj, &mut out);
            return out;
        }

        self.on_patch(&obj, &mut out);
        out
    }

    fn on_typed(&mut self, ty: &str, obj: &Value, out: &mut Vec<TurnOutput>) {
        match ty {
            "resume_conversation_token" => {
                if let Some(cid) = obj.get("conversation_id").and_then(|v| v.as_str()) {
                    if self.conversation_id.as_deref() != Some(cid) {
                        self.conversation_id = Some(cid.to_string());
                        out.push(TurnOutput::ConversationId(cid.to_string()));
                    }
                }
            }
            "message_stream_complete" => {
                if let Some(cid) = obj.get("conversation_id").and_then(|v| v.as_str()) {
                    if self.conversation_id.is_none() {
                        self.conversation_id = Some(cid.to_string());
                        out.push(TurnOutput::ConversationId(cid.to_string()));
                    }
                }
                self.emit_remaining(out);
                if !self.done {
                    self.done = true;
                    out.push(TurnOutput::Done);
                }
            }
            "server_ste_metadata" => {
                if let Some(slug) = obj
                    .pointer("/metadata/model_slug")
                    .and_then(|v| v.as_str())
                {
                    if self.model_slug.as_deref() != Some(slug) {
                        self.model_slug = Some(slug.to_string());
                        out.push(TurnOutput::ModelSlug(slug.to_string()));
                    }
                }
            }
            // marker / ads / title_generation / input_message 等
            _ => {}
        }
    }

    fn on_patch(&mut self, obj: &Value, out: &mut Vec<TurnOutput>) {
        // conversation_id 可能在顶层
        if let Some(cid) = obj.get("conversation_id").and_then(|v| v.as_str()) {
            if self.conversation_id.as_deref() != Some(cid) {
                self.conversation_id = Some(cid.to_string());
                out.push(TurnOutput::ConversationId(cid.to_string()));
            }
        }

        match obj.get("o").and_then(|v| v.as_str()) {
            Some("add") => {
                if let Some(v) = obj.get("v") {
                    self.ingest_message_value(v, out);
                }
            }
            Some("patch") => {
                if let Some(arr) = obj.get("v").and_then(|v| v.as_array()) {
                    for op in arr {
                        self.apply_op(op, out);
                    }
                }
            }
            Some("append") => {
                let p = obj.get("p").and_then(|v| v.as_str()).unwrap_or("");
                // 上游两种文本路径都出现过：/message/content/parts/0 与 /message/content/text
                if p.contains("content/parts") || p.contains("content/text") {
                    if let Some(s) = obj.get("v").and_then(|v| v.as_str()) {
                        self.append_text(s, out);
                    }
                }
            }
            Some("replace") => {
                self.apply_op(obj, out);
            }
            _ => {
                // 没有 o：可能是 {"v":{"message":...},"c":N} 或 {"v":"文本"}
                match obj.get("v") {
                    Some(Value::Object(_)) => {
                        if let Some(v) = obj.get("v") {
                            self.ingest_message_value(v, out);
                        }
                    }
                    Some(Value::String(s)) => {
                        if !s.is_empty() {
                            self.append_text(s, out);
                        }
                    }
                    Some(Value::Array(arr)) => {
                        for op in arr {
                            self.apply_op(op, out);
                        }
                    }
                    _ => {}
                }
            }
        }
    }

    fn apply_op(&mut self, op: &Value, out: &mut Vec<TurnOutput>) {
        let p = op.get("p").and_then(|v| v.as_str()).unwrap_or("");
        let o = op.get("o").and_then(|v| v.as_str()).unwrap_or("");
        let v = op.get("v");

        if (p.ends_with("/content/parts/0") || p.ends_with("/content/text"))
            && (o == "append" || o == "replace")
        {
            if let Some(Value::String(s)) = v {
                if o == "replace" {
                    self.text.clear();
                    self.emitted = 0;
                }
                self.append_text(s, out);
            }
            return;
        }
        if p.ends_with("/status") {
            if let Some(Value::String(s)) = v {
                if s == "finished_successfully" || s == "finished_error" {
                    self.emit_remaining(out);
                }
            }
            return;
        }
        if p.ends_with("/end_turn") {
            if v == Some(&Value::Bool(true)) {
                self.emit_remaining(out);
                if self.finish.is_none() {
                    self.finish = Some("stop".into());
                    out.push(TurnOutput::Finish("stop".into()));
                }
            }
            return;
        }
        if p.ends_with("/metadata") {
            if let Some(md) = v {
                if let Some(slug) = md.get("model_slug").and_then(|x| x.as_str()) {
                    if self.model_slug.as_deref() != Some(slug) {
                        self.model_slug = Some(slug.to_string());
                        out.push(TurnOutput::ModelSlug(slug.to_string()));
                    }
                }
                if let Some(fd) = md.get("finish_details").and_then(|x| x.get("type")) {
                    if let Some(s) = fd.as_str() {
                        if self.finish.is_none() {
                            self.finish = Some(s.to_string());
                            out.push(TurnOutput::Finish(s.to_string()));
                        }
                    }
                }
            }
            return;
        }
        if p.ends_with("/content_type") || p.ends_with("/author") || p.ends_with("/channel") {
            // 结构变化，忽略
        }
    }

    fn ingest_message_value(&mut self, v: &Value, out: &mut Vec<TurnOutput>) {
        let msg = match v.get("message") {
            Some(m) => m,
            None => return,
        };
        if let Some(cid) = v.get("conversation_id").and_then(|x| x.as_str()) {
            if self.conversation_id.as_deref() != Some(cid) {
                self.conversation_id = Some(cid.to_string());
                out.push(TurnOutput::ConversationId(cid.to_string()));
            }
        }

        let id = msg
            .get("id")
            .and_then(|x| x.as_str())
            .unwrap_or("")
            .to_string();
        let role = msg
            .pointer("/author/role")
            .and_then(|x| x.as_str())
            .map(|s| s.to_string());
        let name = msg
            .pointer("/author/name")
            .and_then(|x| x.as_str())
            .map(|s| s.to_string());
        let channel = msg
            .get("channel")
            .and_then(|x| x.as_str())
            .map(|s| s.to_string());
        let hidden = msg
            .pointer("/metadata/is_visually_hidden_from_conversation")
            .and_then(|x| x.as_bool())
            .unwrap_or(false);
        // recipient != "all" 的是发给内部工具的消息（例如画图参数 JSON），
        // 绝对不能当成正文输出
        let recipient = msg
            .get("recipient")
            .and_then(|x| x.as_str())
            .unwrap_or("")
            .to_string();
        let text = first_text_part(msg);
        let slug = msg
            .pointer("/metadata/model_slug")
            .and_then(|x| x.as_str())
            .map(|s| s.to_string());

        if hidden {
            self.hidden_messages += 1;
        }

        // ---- 图片输出：role=tool + 图片工具名 + part.metadata.generation 非空 ----
        if role.as_deref() == Some("tool") {
            if let Some(file_id) = image_result_file_id(msg, name.as_deref()) {
                self.images += 1;
                out.push(TurnOutput::Image {
                    file_id,
                    conversation_id: self.conversation_id.clone(),
                });
            }
        }

        let visible_assistant = role.as_deref() == Some("assistant")
            && !hidden
            && matches!(channel.as_deref(), None | Some("final"))
            && (recipient.is_empty() || recipient == "all");

        let entry = self.messages.entry(id.clone()).or_default();
        entry.role = role.clone();
        entry.name = name;
        entry.channel = channel;
        entry.hidden = hidden;
        entry.recipient = recipient;
        // 补丁不带消息 id，用最近一次消息事件来归属
        self.patch_target = Some(id.clone());
        if !text.is_empty() {
            entry.text = text.clone();
        }
        if slug.is_some() {
            entry.model_slug = slug.clone();
        }

        if !self.cursor_order.contains(&id) {
            self.cursor_order.push(id.clone());
        }

        if visible_assistant {
            if slug.is_some() {
                self.model_slug = slug.clone();
                out.push(TurnOutput::ModelSlug(slug.clone().unwrap()));
            }
            // 切换到新的 assistant 消息
            if self.current.as_deref() != Some(id.as_str()) {
                self.current = Some(id.clone());
                self.text.clear();
                self.emitted = 0;
                self.assistant_messages += 1;
            }
            if !id.is_empty() && self.last_message_id.as_deref() != Some(id.as_str()) {
                self.last_message_id = Some(id.clone());
                out.push(TurnOutput::MessageId(id.clone()));
            }
            self.text = text.clone();
            self.emit_remaining(out);
        } else if role.as_deref() == Some("assistant") {
            self.assistant_messages += 1;
        }
    }

    fn append_text(&mut self, s: &str, out: &mut Vec<TurnOutput>) {
        // 补丁不带消息 id：只有当它确实属于当前可见 assistant 消息时才追加。
        // 否则会把画图工具的参数 JSON、system 消息等误当成正文吐出去。
        match (&self.current, &self.patch_target) {
            (Some(cur), Some(tgt)) if cur == tgt => {}
            _ => return,
        }
        self.text.push_str(s);
        self.emit_remaining(out);
    }

    fn emit_remaining(&mut self, out: &mut Vec<TurnOutput>) {
        let bytes = self.text.as_bytes();
        if self.emitted < bytes.len() {
            // 按 char 边界切
            let mut start = self.emitted;
            while start < bytes.len() && !self.text.is_char_boundary(start) {
                start += 1;
            }
            if start < bytes.len() {
                let piece = self.text[start..].to_string();
                self.emitted = bytes.len();
                if !piece.is_empty() {
                    out.push(TurnOutput::Text(piece));
                }
            }
        }
    }
}

/// 从 `role=tool` 的图片工具消息里取出**输出图**的 file_id。
///
/// 三个条件必须同时满足，缺一不可（否则会把用户上传的参考图当结果返回）：
/// 1. `author.name` 是 `image_gen` 或以 `t2uay3k` 开头
/// 2. part 的 `content_type` 是 `image_asset_pointer`
/// 3. part 的 `metadata.generation` 非空（输入附件没有这个字段）
fn image_result_file_id(msg: &Value, name: Option<&str>) -> Option<String> {
    let name = name?;
    if !(name == "image_gen" || name.starts_with("t2uay3k")) {
        return None;
    }
    let parts = msg.pointer("/content/parts")?.as_array()?;
    for p in parts {
        if p.get("content_type").and_then(|x| x.as_str()) != Some("image_asset_pointer") {
            continue;
        }
        let has_generation = p
            .pointer("/metadata/generation")
            .map(|g| !g.is_null())
            .unwrap_or(false);
        if !has_generation {
            continue;
        }
        let pointer = p.get("asset_pointer").and_then(|x| x.as_str())?;
        let file_id = pointer
            .strip_prefix("file-service://")
            .or_else(|| pointer.strip_prefix("sediment://"))?;
        if !file_id.is_empty() {
            return Some(file_id.to_string());
        }
    }
    None
}

fn first_text_part(msg: &Value) -> String {
    let parts = match msg.pointer("/content/parts").and_then(|p| p.as_array()) {
        Some(p) => p,
        None => return String::new(),
    };
    for p in parts {
        if let Value::String(s) = p {
            if !s.is_empty() {
                return s.clone();
            }
        }
    }
    String::new()
}

/// 从一条 SSE data 里取 conversation_id（顶层或嵌套）。
pub fn extract_conversation_id(data: &str) -> Option<String> {
    let v: Value = serde_json::from_str(data).ok()?;
    v.get("conversation_id")
        .and_then(|x| x.as_str())
        .map(|s| s.to_string())
        .or_else(|| v.pointer("/v/conversation_id").and_then(|x| x.as_str()).map(|s| s.to_string()))
}

/// 构造 OpenAI 风格的 chat.completion.chunk（首个 chunk）。
pub fn initial_chunk(id: &str, created: i64, model: &str) -> Value {
    json!({
        "id": id,
        "object": "chat.completion.chunk",
        "created": created,
        "model": model,
        "choices": [{
            "index": 0,
            "delta": {"role": "assistant", "content": ""},
            "logprobs": null,
            "finish_reason": null
        }]
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_frames() {
        let mut p = SseParser::new();
        let frames = p.feed("event: delta_encoding\ndata: \"v1\"\n\ndata: {\"a\":1}\n\n");
        assert_eq!(frames.len(), 2);
        assert_eq!(frames[0].event.as_deref(), Some("delta_encoding"));
        assert_eq!(frames[0].data, "\"v1\"");
        assert_eq!(frames[1].data, "{\"a\":1}");
    }

    #[test]
    fn accumulates_full_message() {
        let mut t = TurnState::new();
        let payload = r#"{"p":"","o":"add","v":{"message":{"id":"m1","author":{"role":"assistant"},"content":{"content_type":"text","parts":["你好世界"]},"channel":"final","metadata":{}},"conversation_id":"c1"},"c":0}"#;
        let out = t.feed_payload(payload);
        let text: String = out
            .iter()
            .filter_map(|o| match o {
                TurnOutput::Text(s) => Some(s.as_str()),
                _ => None,
            })
            .collect();
        assert_eq!(text, "你好世界");
        assert_eq!(t.conversation_id.as_deref(), Some("c1"));
    }

    #[test]
    fn accumulates_append_patches() {
        let mut t = TurnState::new();
        t.feed_payload(r#"{"v":{"message":{"id":"m1","author":{"role":"assistant"},"content":{"content_type":"text","parts":[""]},"channel":"final","metadata":{}}},"c":0}"#);
        let out1 = t.feed_payload(r#"{"p":"/message/content/parts/0","o":"append","v":"abc"}"#);
        let out2 = t.feed_payload(r#"{"p":"/message/content/parts/0","o":"append","v":"def"}"#);
        let s1: String = out1.iter().filter_map(|o| match o { TurnOutput::Text(s)=>Some(s.as_str()), _=>None }).collect();
        let s2: String = out2.iter().filter_map(|o| match o { TurnOutput::Text(s)=>Some(s.as_str()), _=>None }).collect();
        assert_eq!(s1, "abc");
        assert_eq!(s2, "def");
        assert_eq!(t.full_text(), "abcdef");
    }

    #[test]
    fn skips_hidden_system_messages() {
        let mut t = TurnState::new();
        let payload = r#"{"v":{"message":{"id":"s1","author":{"role":"system"},"content":{"content_type":"text","parts":["secret"]},"metadata":{"is_visually_hidden_from_conversation":true}}},"c":1}"#;
        let out = t.feed_payload(payload);
        assert!(out.is_empty());
        assert_eq!(t.hidden_messages, 1);
    }

    #[test]
    fn detects_image_result_but_not_upload() {
        let result = r#"{"v":{"message":{"id":"t1","author":{"role":"tool","name":"image_gen"},
            "content":{"content_type":"multimodal_text","parts":[
              {"content_type":"image_asset_pointer","asset_pointer":"file-service://file_abc",
               "metadata":{"generation":{"gen_id":"g1"}}}]},"channel":"commentary"}}}"#;
        let upload = r#"{"v":{"message":{"id":"u1","author":{"role":"user"},
            "content":{"content_type":"multimodal_text","parts":[
              {"content_type":"image_asset_pointer","asset_pointer":"sediment://file_xyz"},
              "改个背景"]},"metadata":{"attachments":[{"id":"file_xyz"}]}}}"#;

        let mut t = TurnState::new();
        let out = t.feed_payload(result);
        assert!(matches!(
            out.iter().find(|o| matches!(o, TurnOutput::Image { .. })),
            Some(TurnOutput::Image { file_id, .. }) if file_id == "file_abc"
        ));

        let mut t2 = TurnState::new();
        let out2 = t2.feed_payload(upload);
        assert!(!out2.iter().any(|o| matches!(o, TurnOutput::Image { .. })));
    }

    #[test]
    fn emits_message_id_for_assistant() {
        let mut t = TurnState::new();
        let payload = r#"{"v":{"message":{"id":"m9","author":{"role":"assistant"},
            "content":{"content_type":"text","parts":["hi"]},"channel":"final","metadata":{}}},"c":7}"#;
        let out = t.feed_payload(payload);
        assert!(matches!(
            out.iter().find(|o| matches!(o, TurnOutput::MessageId(_))),
            Some(TurnOutput::MessageId(id)) if id == "m9"
        ));
        assert_eq!(t.last_message_id.as_deref(), Some("m9"));
    }

    /// 画图工具的参数消息（recipient != all）不能被当成正文。
    /// 实测上游会发 `{"p":"/message/content/text","o":"append"}` 以及
    /// 省略路径的裸 `{"v":"..."}`，两者都要按归属过滤。
    #[test]
    fn ignores_patches_belonging_to_tool_messages() {
        let mut t = TurnState::new();
        // 可见 assistant（空文本，等增量）
        t.feed_payload(
            r#"{"v":{"message":{"id":"a1","author":{"role":"assistant"},
            "content":{"content_type":"text","parts":[""]},"channel":"final",
            "recipient":"all","metadata":{}}},"c":0}"#,
        );
        // 画图工具调用参数
        t.feed_payload(
            r#"{"v":{"message":{"id":"t1","author":{"role":"assistant"},
            "content":{"content_type":"text","parts":["{\"size\":\"1024\""]},
            "channel":"final","recipient":"t2uay3k.sj1i4kz","metadata":{}}},"c":1}"#,
        );
        // 后续裸增量 —— 归属 t1，不该落到 a1 的正文里
        let out = t.feed_payload(r#"{"v":"1024\",\"n\":1,\"transparent_background"}"#);
        assert!(
            !out.iter().any(|o| matches!(o, TurnOutput::Text(_))),
            "tool 参数泄漏进了正文: {out:?}"
        );
        assert_eq!(t.full_text(), "");
    }

    /// 正常流：assistant 消息先到，之后的裸增量必须能接上。
    #[test]
    fn bare_string_patch_appends_to_current_assistant() {
        let mut t = TurnState::new();
        t.feed_payload(
            r#"{"v":{"message":{"id":"a1","author":{"role":"assistant"},
            "content":{"content_type":"text","parts":[""]},"channel":"final",
            "recipient":"all","metadata":{}}},"c":0}"#,
        );
        let o1 = t.feed_payload(r#"{"p":"/message/content/text","o":"append","v":"你好"}"#);
        let o2 = t.feed_payload(r#"{"v":"，世界"}"#);
        let s1: String = o1
            .iter()
            .filter_map(|o| match o {
                TurnOutput::Text(x) => Some(x.as_str()),
                _ => None,
            })
            .collect();
        let s2: String = o2
            .iter()
            .filter_map(|o| match o {
                TurnOutput::Text(x) => Some(x.as_str()),
                _ => None,
            })
            .collect();
        assert_eq!(s1, "你好");
        assert_eq!(s2, "，世界");
        assert_eq!(t.full_text(), "你好，世界");
    }
}
