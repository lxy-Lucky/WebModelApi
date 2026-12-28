//! Turnstile 挑战求解。
//!
//! 官方下发的 `dx` 是 base64(XOR(p, token_program))，
//! 解出的 token_program 是一段极小的字节码程序，由这里的解释器执行，
//! 最终把结果 base64 编码作为 `turnstile_token`。

use base64::engine::general_purpose::STANDARD as B64;
use base64::Engine as _;
use rand::Rng;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::time::Instant;

#[derive(Debug, Clone)]
pub enum NumVal {
    Int(i64),
    Float(f64),
}

impl NumVal {
    fn to_py_str(&self) -> String {
        match self {
            NumVal::Int(i) => i.to_string(),
            NumVal::Float(f) => format_f64(*f),
        }
    }
}

/// 尽量贴近 Python 的 `str(float)`：最短往返表示。
fn format_f64(v: f64) -> String {
    if v.fract() == 0.0 && v.abs() < 1e16 {
        format!("{v:.1}")
    } else {
        let s = format!("{v}");
        s
    }
}

#[derive(Debug, Clone)]
pub enum Val {
    Null,
    Num(NumVal),
    Str(String),
    List(Vec<Val>),
    Map(OrderedMap),
}

#[derive(Debug, Clone, Default)]
pub struct OrderedMap {
    keys: Vec<String>,
    values: HashMap<String, Val>,
}

impl OrderedMap {
    fn add(&mut self, k: String, v: Val) {
        if !self.values.contains_key(&k) {
            self.keys.push(k.clone());
        }
        self.values.insert(k, v);
    }
}

fn from_json(v: &Value) -> Val {
    match v {
        Value::Null => Val::Null,
        Value::Bool(b) => Val::Num(NumVal::Int(*b as i64)),
        Value::Number(n) => {
            if let Some(i) = n.as_i64() {
                Val::Num(NumVal::Int(i))
            } else if let Some(u) = n.as_u64() {
                Val::Num(NumVal::Int(u as i64))
            } else {
                Val::Num(NumVal::Float(n.as_f64().unwrap_or(0.0)))
            }
        }
        Value::String(s) => Val::Str(s.clone()),
        Value::Array(a) => Val::List(a.iter().map(from_json).collect()),
        Value::Object(_) => Val::Str(v.to_string()),
    }
}

fn to_json(v: &Val) -> Value {
    match v {
        Val::Null => Value::Null,
        Val::Num(NumVal::Int(i)) => json!(i),
        Val::Num(NumVal::Float(f)) => json!(f),
        Val::Str(s) => json!(s),
        Val::List(a) => Value::Array(a.iter().map(to_json).collect()),
        Val::Map(m) => {
            let mut obj = serde_json::Map::new();
            for k in &m.keys {
                if let Some(val) = m.values.get(k) {
                    obj.insert(k.clone(), to_json(val));
                }
            }
            Value::Object(obj)
        }
    }
}

fn is_string(v: &Val) -> bool {
    matches!(v, Val::Str(_))
}
fn to_str(v: &Val) -> String {
    match v {
        Val::Null => "undefined".into(),
        Val::Num(n) => n.to_py_str(),
        Val::Str(s) => match s.as_str() {
            "window.Math" => "[object Math]".into(),
            "window.Reflect" => "[object Reflect]".into(),
            "window.performance" => "[object Performance]".into(),
            "window.localStorage" => "[object Storage]".into(),
            "window.Object" => "function Object() { [native code] }".into(),
            "window.Reflect.set" => "function set() { [native code] }".into(),
            "window.performance.now" => "function () { [native code] }".into(),
            "window.Object.create" => "function create() { [native code] }".into(),
            "window.Object.keys" => "function keys() { [native code] }".into(),
            "window.Math.random" => "function random() { [native code] }".into(),
            other => other.to_string(),
        },
        Val::List(a) => {
            if a.iter().all(is_string) {
                a.iter()
                    .map(|x| match x {
                        Val::Str(s) => s.as_str(),
                        _ => "",
                    })
                    .collect::<Vec<_>>()
                    .join(",")
            } else {
                format!("{a:?}")
            }
        }
        Val::Map(_) => "[object Object]".into(),
    }
}

/// XOR 解码（`process_turnstile_token`）。
fn xor_decode(data: &str, key: &str) -> String {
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

fn b64_encode(s: &str) -> String {
    B64.encode(s.as_bytes())
}
fn b64_decode(s: &str) -> Option<String> {
    let bytes = B64.decode(s).ok()?;
    String::from_utf8(bytes).ok()
}

/// 只做 XOR（与 chat2api 的 `get_turnstile_token` 一致）。
pub fn xor_only(dx_b64: &str, p: &str) -> Option<String> {
    let raw = B64.decode(dx_b64).ok()?;
    let dx = String::from_utf8(raw).ok()?;
    Some(xor_decode(&dx, p))
}

/// 完整求解：解出字节码程序并执行，返回最终 turnstile_token。
pub fn solve(dx_b64: &str, p: &str) -> Option<String> {
    let program_str = xor_only(dx_b64, p)?;
    let tokens: Vec<Vec<Value>> = serde_json::from_str(&program_str).ok()?;

    let mut m: HashMap<i64, Val> = HashMap::new();
    let mut res = String::new();
    let start = Instant::now();

    // 程序里 9 / 16 是内置数据槽
    let token_vals: Vec<Val> = tokens
        .iter()
        .map(|t| Val::List(t.iter().map(from_json).collect()))
        .collect();
    m.insert(9, Val::List(token_vals));
    m.insert(16, Val::Str(p.to_string()));
    m.insert(10, Val::Str("window".into()));

    for token in &tokens {
        if token.is_empty() {
            continue;
        }
        let key = match token[0].as_i64() {
            Some(k) => k,
            None => continue,
        };
        let args: Vec<&Value> = token[1..].iter().collect();
        let idx = |v: &Value| v.as_i64().unwrap_or(-1);

        match key {
            // func_3: 结果 base64 写入 res（token[1] 是字面量）
            3 => {
                if let Some(s) = args.first().and_then(|v| v.as_str()) {
                    res = b64_encode(s);
                }
            }
            // func_2: m[e] = 字面量
            2 => {
                if let (Some(e), Some(t)) = (args.first().copied().map(idx), args.get(1)) {
                    m.insert(e, from_json(t));
                }
            }
            // func_1: m[e] = xor(m[e], m[t])
            1 => {
                if let (Some(e), Some(t)) = (args.first().copied().map(idx), args.get(1).copied().map(idx)) {
                    let a = m.get(&e).cloned().unwrap_or(Val::Null);
                    let b = m.get(&t).cloned().unwrap_or(Val::Null);
                    let out = xor_decode(&to_str(&a), &to_str(&b));
                    m.insert(e, Val::Str(out));
                }
            }
            // func_5: 拼接 / 相加 / 追加
            5 => {
                if let (Some(e), Some(t)) = (args.first().copied().map(idx), args.get(1).copied().map(idx)) {
                    let n = m.get(&e).cloned().unwrap_or(Val::Null);
                    let tr = m.get(&t).cloned().unwrap_or(Val::Null);
                    let out = if let Val::List(mut l) = n {
                        l.push(tr);
                        Val::List(l)
                    } else if is_string(&n) || is_string(&tr) {
                        Val::Str(format!("{}{}", to_str(&n), to_str(&tr)))
                    } else if let (Val::Num(a), Val::Num(b)) = (&n, &tr) {
                        match (a, b) {
                            (NumVal::Int(x), NumVal::Int(y)) => Val::Num(NumVal::Int(x + y)),
                            _ => {
                                let x = a.to_py_str().parse::<f64>().unwrap_or(0.0);
                                let y = b.to_py_str().parse::<f64>().unwrap_or(0.0);
                                Val::Num(NumVal::Float(x + y))
                            }
                        }
                    } else {
                        Val::Str("NaN".into())
                    };
                    m.insert(e, out);
                }
            }
            // func_6 / func_24: 拼属性路径
            6 | 24 => {
                if args.len() >= 3 {
                    let (e, t, n) = (idx(args[0]), idx(args[1]), idx(args[2]));
                    let tv = m.get(&t).cloned().unwrap_or(Val::Null);
                    let nv = m.get(&n).cloned().unwrap_or(Val::Null);
                    if is_string(&tv) && is_string(&nv) {
                        let joined = format!("{}.{}", to_str(&tv), to_str(&nv));
                        let out = if key == 6 && joined == "window.document.location" {
                            "https://chatgpt.com/".to_string()
                        } else {
                            joined
                        };
                        m.insert(e, Val::Str(out));
                    }
                }
            }
            // func_7: Reflect.set 或调用
            7 => {
                if let Some(e) = args.first().copied().map(idx) {
                    let ev = m.get(&e).cloned().unwrap_or(Val::Null);
                    if let Val::Str(name) = &ev {
                        if name == "window.Reflect.set" && args.len() >= 4 {
                            let (o, k, v) = (idx(args[1]), idx(args[2]), idx(args[3]));
                            let key = to_str(&m.get(&k).cloned().unwrap_or(Val::Null));
                            let val = m.get(&v).cloned().unwrap_or(Val::Null);
                            if let Some(Val::Map(map)) = m.get_mut(&o) {
                                map.add(key, val);
                            }
                        }
                    }
                }
            }
            // func_8: 复制
            8 => {
                if let (Some(e), Some(t)) = (args.first().copied().map(idx), args.get(1).copied().map(idx)) {
                    let v = m.get(&t).cloned().unwrap_or(Val::Null);
                    m.insert(e, v);
                }
            }
            // func_14: JSON.parse
            14 => {
                if let (Some(e), Some(t)) = (args.first().copied().map(idx), args.get(1).copied().map(idx)) {
                    if let Val::Str(s) = m.get(&t).cloned().unwrap_or(Val::Null) {
                        if let Ok(parsed) = serde_json::from_str::<Value>(&s) {
                            m.insert(e, from_json(&parsed));
                        }
                    }
                }
            }
            // func_15: JSON.stringify
            15 => {
                if let (Some(e), Some(t)) = (args.first().copied().map(idx), args.get(1).copied().map(idx)) {
                    let v = m.get(&t).cloned().unwrap_or(Val::Null);
                    m.insert(e, Val::Str(to_json(&v).to_string()));
                }
            }
            // func_18: base64 decode
            18 => {
                if let Some(e) = args.first().copied().map(idx) {
                    let v = m.get(&e).cloned().unwrap_or(Val::Null);
                    if let Some(decoded) = b64_decode(&to_str(&v)) {
                        m.insert(e, Val::Str(decoded));
                    }
                }
            }
            // func_19: base64 encode
            19 => {
                if let Some(e) = args.first().copied().map(idx) {
                    let v = m.get(&e).cloned().unwrap_or(Val::Null);
                    m.insert(e, Val::Str(b64_encode(&to_str(&v))));
                }
            }
            // func_17: 内建函数
            17 => {
                if args.len() >= 2 {
                    let (e, t) = (idx(args[0]), idx(args[1]));
                    let rest: Vec<i64> = args[2..].iter().copied().map(idx).collect();
                    let tv = m.get(&t).cloned().unwrap_or(Val::Null);
                    if let Val::Str(name) = &tv {
                        let out = match name.as_str() {
                            "window.performance.now" => {
                                let elapsed_ns = start.elapsed().as_nanos() as f64;
                                Val::Num(NumVal::Float(
                                    (elapsed_ns + rand::random::<f64>()) / 1e6,
                                ))
                            }
                            "window.Object.create" => Val::Map(OrderedMap::default()),
                            "window.Object.keys" => {
                                let first = rest.first().and_then(|i| m.get(i)).cloned();
                                if matches!(&first, Some(Val::Str(s)) if s == "window.localStorage") {
                                    Val::List(
                                        [
                                            "STATSIG_LOCAL_STORAGE_INTERNAL_STORE_V4",
                                            "STATSIG_LOCAL_STORAGE_STABLE_ID",
                                            "client-correlated-secret",
                                            "oai/apps/capExpiresAt",
                                            "oai-did",
                                            "STATSIG_LOCAL_STORAGE_LOGGING_REQUEST",
                                            "UiState.isNavigationCollapsed.1",
                                        ]
                                        .iter()
                                        .map(|s| Val::Str((*s).to_string()))
                                        .collect(),
                                    )
                                } else {
                                    Val::List(vec![])
                                }
                            }
                            "window.Math.random" => {
                                Val::Num(NumVal::Float(rand::thread_rng().gen::<f64>()))
                            }
                            _ => continue,
                        };
                        m.insert(e, out);
                    }
                }
            }
            // func_20 / 23: 条件调用 —— 我们不存可调用对象，按 Python 的保护分支跳过
            20 | 23 => {}
            // func_21: 空操作
            21 => {}
            // 10 是常量槽 "window"，不是函数
            _ => {}
        }
    }

    Some(res)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn xor_roundtrip() {
        let p = "abc";
        let plain = "hello world";
        let xored: String = plain
            .char_indices()
            .map(|(i, c)| char::from_u32((c as u32) ^ (p.as_bytes()[i % 3] as u32)).unwrap())
            .collect();
        assert_eq!(xor_decode(&xored, p), plain);
    }

    #[test]
    fn format_float_matches_python() {
        assert_eq!(format_f64(5.0), "5.0");
        assert_eq!(format_f64(0.5), "0.5");
    }
}
