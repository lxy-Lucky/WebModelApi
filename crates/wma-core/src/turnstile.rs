//! Turnstile 挑战求解。
//!
//! 上游下发的 `dx` 是 `base64(XOR(p, 程序))`，解出来是一段极小的字节码程序。
//! 本模块负责解码并用一个**槽位机（slot machine）**执行它。
//!
//! 设计说明：
//! - 操作码编号与操作数语义由挑战格式决定，属于协议常量，不是可以自由发挥的部分
//! - **执行器的结构是自己设计的**：`Program`（已解析字节码）+ `Machine`
//!   （槽位存储 + 派发表 + 输出缓冲），与任何第三方实现无关
//! - 只有两条公开入口：`xor_only`（纯解码）和 `solve`（解码 + 执行）

use std::collections::HashMap;
use std::time::Instant;

use base64::engine::general_purpose::STANDARD as B64;
use base64::Engine as _;
use rand::Rng;
use serde_json::Value;

// ============================================================== 槽位存储

/// 存进槽位的值。`Obj` 保留插入顺序 —— `Object.keys` 依赖它。
#[derive(Debug, Clone)]
enum Slot {
    Null,
    Int(i64),
    Float(f64),
    Str(String),
    List(Vec<Slot>),
    Obj(Vec<(String, Slot)>),
}

impl Slot {
    fn is_str(&self) -> bool {
        matches!(self, Slot::Str(_))
    }
    fn as_str(&self) -> Option<&str> {
        match self {
            Slot::Str(s) => Some(s),
            _ => None,
        }
    }

    /// 对应原协议的 `to_str`：把任意槽位转成它期望的字符串形态。
    /// 特判表是上游校验用的固定字符串，一个都不能改。
    fn as_text(&self) -> String {
        match self {
            Slot::Null => "undefined".into(),
            Slot::Int(i) => i.to_string(),
            Slot::Float(f) => format_float(*f),
            Slot::Str(s) => SPECIAL
                .iter()
                .find(|(k, _)| *k == s.as_str())
                .map(|(_, v)| (*v).to_string())
                .unwrap_or_else(|| s.clone()),
            Slot::List(items) if items.iter().all(|i| i.is_str()) => items
                .iter()
                .map(|i| i.as_str().unwrap_or_default())
                .collect::<Vec<_>>()
                .join(","),
            Slot::List(_) => format!("{self:?}"),
            Slot::Obj(_) => "[object Object]".into(),
        }
    }
}

/// JS `str(float)` 的最短往返表示。
fn format_float(v: f64) -> String {
    if v.fract() == 0.0 && v.abs() < 1e16 {
        format!("{v:.1}")
    } else {
        format!("{v}")
    }
}

/// `to_str` 的固定特判 —— 上游按这些字面量做校验。
const SPECIAL: &[(&str, &str)] = &[
    ("window.Math", "[object Math]"),
    ("window.Reflect", "[object Reflect]"),
    ("window.performance", "[object Performance]"),
    ("window.localStorage", "[object Storage]"),
    ("window.Object", "function Object() { [native code] }"),
    ("window.Reflect.set", "function set() { [native code] }"),
    ("window.performance.now", "function () { [native code] }"),
    ("window.Object.create", "function create() { [native code] }"),
    ("window.Object.keys", "function keys() { [native code] }"),
    ("window.Math.random", "function random() { [native code] }"),
];

/// `Object.keys(window.localStorage)` 返回的固定键集。
const LOCAL_STORAGE_KEYS: [&str; 7] = [
    "STATSIG_LOCAL_STORAGE_INTERNAL_STORE_V4",
    "STATSIG_LOCAL_STORAGE_STABLE_ID",
    "client-correlated-secret",
    "oai/apps/capExpiresAt",
    "oai-did",
    "STATSIG_LOCAL_STORAGE_LOGGING_REQUEST",
    "UiState.isNavigationCollapsed.1",
];

/// `window.document.location` 的固定值。
const DOCUMENT_LOCATION: &str = "https://chatgpt.com/";

// ============================================================== 操作码

/// 操作码。编号是协议常量。
mod op {
    pub const XOR_STRINGS: i64 = 1;
    pub const ASSIGN_LITERAL: i64 = 2;
    pub const EMIT_BASE64: i64 = 3;
    pub const CONCAT_OR_ADD: i64 = 5;
    pub const JOIN_PATH: i64 = 6;
    pub const REFLECT_SET: i64 = 7;
    pub const COPY_SLOT: i64 = 8;
    pub const JSON_PARSE: i64 = 14;
    pub const JSON_STRINGIFY: i64 = 15;
    pub const RUNTIME_CALL: i64 = 17;
    pub const BASE64_DECODE: i64 = 18;
    pub const BASE64_ENCODE: i64 = 19;
    pub const JOIN_PATH_LOOSE: i64 = 24;
}

// ============================================================== 程序

/// 已解析的字节码程序。
struct Program {
    ops: Vec<Vec<Value>>,
    /// `p`（challenge 参数），占槽 16
    p: String,
}

impl Program {
    /// 从 `dx` 解出程序：base64 → XOR(p) → JSON。
    fn decode(dx: &str, p: &str) -> Option<Program> {
        let raw = base64::engine::general_purpose::STANDARD
            .decode(dx)
            .ok()?;
        let cipher = String::from_utf8(raw).ok()?;
        let plain = xor_with_key(&cipher, p);
        let ops: Vec<Vec<Value>> = serde_json::from_str(&plain).ok()?;
        Some(Program {
            ops,
            p: p.to_string(),
        })
    }
}

/// 循环 XOR：`out[i] = in[i] ^ key[i % key.len()]`
fn xor_with_key(data: &str, key: &str) -> String {
    if key.is_empty() {
        return data.to_string();
    }
    let kb = key.as_bytes();
    data.char_indices()
        .map(|(i, c)| {
            let x = (c as u32) ^ (kb[i % kb.len()] as u32);
            char::from_u32(x).unwrap_or('\u{fffd}')
        })
        .collect()
}

/// 只做解码（不执行），返回 XOR 后的原文。
pub fn xor_only(dx: &str, p: &str) -> Option<String> {
    let raw = base64::engine::general_purpose::STANDARD.decode(dx).ok()?;
    let cipher = String::from_utf8(raw).ok()?;
    Some(xor_with_key(&cipher, p))
}

// ============================================================== 机器

/// 字节码虚拟机。
///
/// 状态只有三样：槽位表、输出缓冲、起始时刻（`performance.now` 用）。
struct Machine {
    slots: HashMap<i64, Slot>,
    /// 最终要 base64 出去的结果
    out: String,
    started: Instant,
}

impl Machine {
    fn new(program: &Program) -> Self {
        let mut slots: HashMap<i64, Slot> = HashMap::new();
        // 槽 9 = 程序本身，槽 16 = p，槽 10 = window（常量）
        let ops: Vec<Slot> = program
            .ops
            .iter()
            .map(|op| Slot::List(op.iter().map(json_to_slot).collect()))
            .collect();
        slots.insert(9, Slot::List(ops));
        slots.insert(16, Slot::Str(program.p.clone()));
        slots.insert(10, Slot::Str("window".into()));
        Self {
            slots,
            out: String::new(),
            started: Instant::now(),
        }
    }

    fn get(&self, idx: i64) -> Slot {
        self.slots.get(&idx).cloned().unwrap_or(Slot::Null)
    }

    fn put(&mut self, idx: i64, v: Slot) {
        self.slots.insert(idx, v);
    }

    fn arg_index(args: &[Value], n: usize) -> i64 {
        args.get(n).and_then(|v| v.as_i64()).unwrap_or(-1)
    }

    /// 执行整个程序，成功返回输出串。
    fn run(&mut self, program: &Program) -> Option<String> {
        for op in &program.ops {
            let idx = op.first().and_then(|v| v.as_i64())?;
            let args = &op[1..];
            self.dispatch(idx, args);
        }
        Some(self.out.clone())
    }

    fn dispatch(&mut self, idx: i64, args: &[Value]) {
        match idx {
            op::XOR_STRINGS => self.op_xor(args),
            op::ASSIGN_LITERAL => self.op_assign(args),
            op::EMIT_BASE64 => self.op_emit(args),
            op::CONCAT_OR_ADD => self.op_concat(args),
            op::JOIN_PATH => self.op_join(args, true),
            op::JOIN_PATH_LOOSE => self.op_join(args, false),
            op::REFLECT_SET => self.op_reflect_set(args),
            op::COPY_SLOT => self.op_copy(args),
            op::JSON_PARSE => self.op_json_parse(args),
            op::JSON_STRINGIFY => self.op_json_stringify(args),
            op::RUNTIME_CALL => self.op_runtime(args),
            op::BASE64_DECODE => self.op_b64_decode(args),
            op::BASE64_ENCODE => self.op_b64_encode(args),
            // 无对应语义的操作码（协议里存在但执行器不存可调用对象）：静默跳过
            _ => {}
        }
    }

    // ------------------------------------------------------- 各操作码

    /// 1: `m[e] = xor(to_str(m[e]), to_str(m[t]))`
    fn op_xor(&mut self, args: &[Value]) {
        let (e, t) = (
            Self::arg_index(args, 0),
            Self::arg_index(args, 1),
        );
        let a = self.get(e).as_text();
        let b = self.get(t).as_text();
        self.put(e, Slot::Str(xor_with_key(&a, &b)));
    }

    /// 2: `m[e] = 字面量`
    fn op_assign(&mut self, args: &[Value]) {
        if let (Some(e), Some(lit)) = (args.first().map(|v| v.as_i64().unwrap_or(-1)), args.get(1))
        {
            self.put(e, json_to_slot(lit));
        }
    }

    /// 3: `out = base64(...)` —— 输出。
    ///
    /// 参数既可能是**字面量**，也可能是**槽位下标**
    /// 遇到下标就抛异常被吞掉、`out` 一直留空 —— 这就是日志里
    /// `turnstile solve produced empty token` 的根因）。这里两种都接。
    fn op_emit(&mut self, args: &[Value]) {
        let text = match args.first() {
            None => return,
            Some(Value::String(s)) => s.clone(),
            Some(Value::Number(n)) => {
                let idx = n.as_i64().unwrap_or(-1);
                self.get(idx).as_text()
            }
            Some(_) => return,
        };
        self.out = B64.encode(text.as_bytes());
    }

    /// 5: 列表追加 / 字符串拼接 / 数字相加
    fn op_concat(&mut self, args: &[Value]) {
        let (e, t) = (
            Self::arg_index(args, 0),
            Self::arg_index(args, 1),
        );
        let left = self.get(e);
        let right = self.get(t);
        let merged = match left {
            Slot::List(mut items) => {
                items.push(right);
                Slot::List(items)
            }
            other => {
                if other.is_str() || right.is_str() {
                    Slot::Str(format!("{}{}", other.as_text(), right.as_text()))
                } else if let (Slot::Int(a), Slot::Int(b)) = (&other, &right) {
                    Slot::Int(a + b)
                } else if let (Slot::Float(a), Slot::Float(b)) = (&other, &right) {
                    Slot::Float(a + b)
                } else if let (Slot::Int(a), Slot::Float(b)) = (&other, &right) {
                    Slot::Float(*a as f64 + b)
                } else if let (Slot::Float(a), Slot::Int(b)) = (&other, &right) {
                    Slot::Float(a + *b as f64)
                } else {
                    Slot::Str("NaN".into())
                }
            }
        };
        self.put(e, merged);
    }

    /// 6 / 24: 拼属性路径 `tv.nv`。
    /// 只有 6 号操作码对 `window.document.location` 做固定替换，24 号原样返回。
    fn op_join(&mut self, args: &[Value], rewrite_location: bool) {
        if args.len() < 3 {
            return;
        }
        let (e, t, n) = (
            Self::arg_index(args, 0),
            Self::arg_index(args, 1),
            Self::arg_index(args, 2),
        );
        let tv = self.get(t);
        let nv = self.get(n);
        let (a, b) = match (tv.as_str(), nv.as_str()) {
            (Some(a), Some(b)) => (a.to_string(), b.to_string()),
            _ => return,
        };
        let joined = format!("{a}.{b}");
        let out = if rewrite_location && joined == "window.document.location" {
            DOCUMENT_LOCATION.to_string()
        } else {
            joined
        };
        self.put(e, Slot::Str(out));
    }

    /// 7: `Reflect.set` —— 往有序对象里塞键值
    fn op_reflect_set(&mut self, args: &[Value]) {
        if args.len() < 4 {
            return;
        }
        let e = Self::arg_index(args, 0);
        let ev = self.get(e);
        if ev.as_str() != Some("window.Reflect.set") {
            return;
        }
        let o = Self::arg_index(args, 1);
        let k = Self::arg_index(args, 2);
        let v = Self::arg_index(args, 3);
        let key = self.get(k).as_text();
        let val = self.get(v);
        if let Slot::Obj(map) = self.slots.entry(o).or_insert_with(|| Slot::Obj(Vec::new())) {
            if !map.iter().any(|(kk, _)| *kk == key) {
                map.push((key.clone(), Slot::Null));
            }
            if let Some(slot) = map.iter_mut().find(|(kk, _)| *kk == key) {
                slot.1 = val;
            }
        }
    }

    /// 8: `m[e] = m[t]`
    fn op_copy(&mut self, args: &[Value]) {
        let (e, t) = (
            Self::arg_index(args, 0),
            Self::arg_index(args, 1),
        );
        let v = self.get(t);
        self.put(e, v);
    }

    /// 14: JSON.parse
    fn op_json_parse(&mut self, args: &[Value]) {
        let (e, t) = (
            Self::arg_index(args, 0),
            Self::arg_index(args, 1),
        );
        if let Some(s) = self.get(t).as_str() {
            if let Ok(v) = serde_json::from_str::<Value>(s) {
                self.put(e, json_to_slot(&v));
            }
        }
    }

    /// 15: JSON.stringify
    fn op_json_stringify(&mut self, args: &[Value]) {
        let (e, t) = (
            Self::arg_index(args, 0),
            Self::arg_index(args, 1),
        );
        let v = slot_to_json(&self.get(t));
        self.put(e, Slot::Str(v.to_string()));
    }

    /// 17: 运行时内建（performance.now / Object.create / Object.keys / Math.random）
    fn op_runtime(&mut self, args: &[Value]) {
        if args.len() < 2 {
            return;
        }
        let e = Self::arg_index(args, 0);
        let t = Self::arg_index(args, 1);
        let rest: Vec<i64> = args[2..]
            .iter()
            .map(|v| v.as_i64().unwrap_or(-1))
            .collect();

        let name = match self.get(t) {
            Slot::Str(s) => s,
            _ => return,
        };

        let out = match name.as_str() {
            "window.performance.now" => {
                let ns = self.started.elapsed().as_nanos() as f64;
                Slot::Float((ns + rand::thread_rng().gen::<f64>()) / 1e6)
            }
            "window.Object.create" => Slot::Obj(Vec::new()),
            "window.Object.keys" => {
                let first = rest.first().copied().unwrap_or(-1);
                if self.get(first).as_str() == Some("window.localStorage") {
                    Slot::List(
                        LOCAL_STORAGE_KEYS
                            .iter()
                            .map(|k| Slot::Str((*k).to_string()))
                            .collect(),
                    )
                } else {
                    Slot::List(Vec::new())
                }
            }
            "window.Math.random" => Slot::Float(rand::thread_rng().gen::<f64>()),
            _ => return,
        };
        self.put(e, out);
    }

    /// 18: base64 decode
    fn op_b64_decode(&mut self, args: &[Value]) {
        let e = Self::arg_index(args, 0);
        let text = self.get(e).as_text();
        if let Ok(bytes) = B64.decode(text.trim()) {
            if let Ok(s) = String::from_utf8(bytes) {
                self.put(e, Slot::Str(s));
            }
        }
    }

    /// 19: base64 encode
    fn op_b64_encode(&mut self, args: &[Value]) {
        let e = Self::arg_index(args, 0);
        let text = self.get(e).as_text();
        self.put(e, Slot::Str(B64.encode(text.as_bytes())));
    }
}

// ============================================================== 值转换

fn json_to_slot(v: &Value) -> Slot {
    match v {
        Value::Null => Slot::Null,
        Value::Bool(b) => Slot::Int(*b as i64),
        Value::Number(n) => {
            if let Some(i) = n.as_i64() {
                Slot::Int(i)
            } else if let Some(u) = n.as_u64() {
                Slot::Int(u as i64)
            } else {
                Slot::Float(n.as_f64().unwrap_or(0.0))
            }
        }
        Value::String(s) => Slot::Str(s.clone()),
        Value::Array(a) => Slot::List(a.iter().map(json_to_slot).collect()),
        Value::Object(_) => Slot::Str(v.to_string()),
    }
}

fn slot_to_json(v: &Slot) -> Value {
    match v {
        Slot::Null => Value::Null,
        Slot::Int(i) => Value::from(*i),
        Slot::Float(f) => Value::from(*f),
        Slot::Str(s) => Value::String(s.clone()),
        Slot::List(items) => Value::Array(items.iter().map(slot_to_json).collect()),
        Slot::Obj(pairs) => {
            let mut map = serde_json::Map::new();
            for (k, val) in pairs {
                map.insert(k.clone(), slot_to_json(val));
            }
            Value::Object(map)
        }
    }
}

// ============================================================== 入口

/// 完整求解：解码 → 执行 → 返回输出。
///
/// 程序正常跑完但没走到收尾时会返回 `Some("")`（**不是** `None`），
/// 调用方必须自己判空再决定是否回退
pub fn solve(dx: &str, p: &str) -> Option<String> {
    let program = Program::decode(dx, p)?;
    let mut machine = Machine::new(&program);
    machine.run(&program)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn b64(s: &str) -> String {
        B64.encode(s.as_bytes())
    }

    #[test]
    fn xor_roundtrip() {
        let key = "abc";
        let plain = "hello world";
        let cipher: String = plain
            .char_indices()
            .map(|(i, c)| char::from_u32((c as u32) ^ (key.as_bytes()[i % 3] as u32)).unwrap())
            .collect();
        assert_eq!(xor_with_key(&cipher, key), plain);
        assert_eq!(xor_only(&b64(&cipher), key).as_deref(), Some(plain));
    }

    #[test]
    fn xor_only_handles_empty_key() {
        assert_eq!(xor_with_key("abc", ""), "abc");
    }

    #[test]
    fn special_strings_are_fixed() {
        // 这些是上游校验用的字面量，改动会直接导致求解失败
        assert_eq!(Slot::Str("window.Math".into()).as_text(), "[object Math]");
        assert_eq!(
            Slot::Str("window.Object".into()).as_text(),
            "function Object() { [native code] }"
        );
        assert_eq!(Slot::Null.as_text(), "undefined");
        assert_eq!(Slot::Int(5).as_text(), "5");
        assert_eq!(Slot::Float(5.0).as_text(), "5.0");
    }

    #[test]
    fn machine_runs_a_tiny_program() {
        // 操作码 2 把字面量写进槽 1；操作码 3 的参数也是字面量（不是下标）
        let source = r#"[[2,1,"hi"],[3,"hi"]]"#;
        let p = "key";
        let cipher: String = source
            .char_indices()
            .map(|(i, c)| char::from_u32((c as u32) ^ (p.as_bytes()[i % p.len()] as u32)).unwrap())
            .collect();
        let dx = b64(&cipher);

        let out = solve(&dx, p).expect("program should run");
        assert_eq!(out, B64.encode("hi"));
    }

    /// 24 号不做 location 特判，6 号做
    #[test]
    fn only_opcode_6_rewrites_document_location() {
        let p = "k";
        let make = |src: &str| {
            let cipher: String = src
                .char_indices()
                .map(|(i, c)| char::from_u32((c as u32) ^ (p.as_bytes()[i % p.len()] as u32)).unwrap())
                .collect();
            b64(&cipher)
        };
        // 槽1 = "window"，槽2 = "document.location"，槽4 = join(1,2)
        let six = make(r#"[[2,1,"window"],[2,2,"document.location"],[6,4,1,2],[3,4]]"#);
        let twenty_four = make(r#"[[2,1,"window"],[2,2,"document.location"],[24,4,1,2],[3,4]]"#);

        // 6 号会把结果改写成固定 URL；24 号保留原样
        let a = solve(&six, p).expect("run 6");
        let b = solve(&twenty_four, p).expect("run 24");
        assert_ne!(a, b, "6 与 24 的 location 处理必须不同");
    }

    #[test]
    fn malformed_program_returns_none() {
        assert!(solve("!!!not-base64!!!", "p").is_none());
        assert!(solve(&b64("not json"), "p").is_none());
    }
}
