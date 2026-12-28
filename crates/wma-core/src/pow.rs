//! Proof-of-Work（sentinel `p` 与 `proof_token`）。
//!
//! 算法与官方 `sentinel/sdk.js` 一致：
//! 把一份"浏览器环境配置"数组的第 3、9 位替换成计数器 `i` 与 `i>>1`，
//! 序列化成紧凑 JSON 后 base64，求 `SHA3-512(seed || b64)` 前缀，
//! 直到前缀在数值上 <= difficulty 对应的字节。

use base64::engine::general_purpose::STANDARD as B64;
use base64::Engine as _;
use chrono::{FixedOffset, Utc};
use rand::Rng;
use serde_json::{json, Value};
use sha3::{Digest, Sha3_512};

const MAX_ITER: u64 = 500_000;

/// 构造 PoW 配置数组（18 项，索引 3 与 9 是占位符）。
pub fn build_config(user_agent: &str, data_build: &str, script_src: &str) -> Vec<Value> {
    let mut rng = rand::thread_rng();

    let resolution = [1920 * 1080, 2560 * 1440, 1920 * 1200, 2560 * 1600];
    let cores = [8, 16, 24, 32];

    let navigator_key = pick(&[
        "registerProtocolHandler−function registerProtocolHandler() { [native code] }",
        "storage−[object StorageManager]",
        "locks−[object LockManager]",
        "appCodeName−Mozilla",
        "webdriver−false",
        "vendor−Google Inc.",
        "cookieEnabled−true",
        "product−Gecko",
    ]);
    let document_key = pick(&[
        "webkitConvertPointFromNodeToPage−function webkitConvertPointFromNodeToPage() { [native code] }",
        "hidden−false",
        "visibilityState−visible",
        "fullscreenElement−null",
    ]);
    let window_key = pick(&[
        "chrome−[object Chrome]",
        "oai−[object Object]",
        "dispatchEvent−function dispatchEvent() { [native code] }",
        "addEventListener−function addEventListener() { [native code] }",
        "localStorage−[object Storage]",
        "isSecureContext−true",
        "crossOriginIsolated−false",
    ]);

    let est = FixedOffset::west_opt(5 * 3600).unwrap_or_else(|| FixedOffset::east_opt(0).unwrap());
    let parse_time = format!(
        "{} GMT-0500 (Eastern Standard Time)",
        Utc::now().with_timezone(&est).format("%a %b %d %Y %H:%M:%S")
    );

    let perf_ms: f64 = 1000.0 + rng.gen::<f64>() * 4000.0;
    let time_offset: f64 = 1_700_000_000_000.0_f64 + rng.gen::<f64>() * 1000.0;

    vec![
        json!(resolution[rng.gen_range(0..resolution.len())]), // 0
        json!(parse_time),                                     // 1
        json!(4294705152u64),                                  // 2
        json!(0),                                              // 3  <- i
        json!(user_agent),                                     // 4
        json!(script_src),                                     // 5
        json!(data_build),                                     // 6
        json!("en-US"),                                        // 7
        json!("en-US,es-US,en,es"),                            // 8
        json!(0),                                              // 9  <- i>>1
        json!(navigator_key),                                  // 10
        json!(document_key),                                   // 11
        json!(window_key),                                     // 12
        json!(perf_ms),                                        // 13
        json!(uuid::Uuid::new_v4().to_string()),               // 14
        json!(""),                                             // 15
        json!(cores[rng.gen_range(0..cores.len())]),           // 16
        json!(time_offset),                                    // 17
    ]
}

fn pick<'a>(arr: &[&'a str]) -> &'a str {
    arr[rand::random::<usize>() % arr.len()]
}

fn compact(slice: &[Value]) -> String {
    serde_json::to_string(slice).expect("serialize pow config")
}

/// 把配置数组按官方方式切片拼接，索引 3 / 9 由调用方注入计数器。
fn parts(config: &[Value]) -> (String, String, String) {
    assert!(config.len() >= 11, "pow config needs >= 11 items");
    // [c0,c1,c2] -> "[c0,c1,c2" + ","
    let p1 = {
        let s = compact(&config[0..3]);
        format!("{},", &s[..s.len() - 1])
    };
    // [c4..c8] -> "," + "c4,..,c8" + ","
    let p2 = {
        let s = compact(&config[4..9]);
        format!(",{},", &s[1..s.len() - 1])
    };
    // [c10..] -> "," + "c10,..,cN]"
    let p3 = {
        let s = compact(&config[10..]);
        format!(",{}", &s[1..])
    };
    (p1, p2, p3)
}

fn hex_to_bytes(hex: &str) -> Option<Vec<u8>> {
    let mut out = Vec::with_capacity(hex.len() / 2);
    let b = hex.as_bytes();
    let mut i = 0;
    while i + 1 < b.len() {
        let hi = (b[i] as char).to_digit(16)?;
        let lo = (b[i + 1] as char).to_digit(16)?;
        out.push(((hi << 4) | lo) as u8);
        i += 2;
    }
    Some(out)
}

/// 暴力求解。返回 (base64答案, 是否成功)。
fn solve(seed: &str, difficulty: &str, config: &[Value]) -> (String, bool) {
    let (p1, p2, p3) = parts(config);
    let target = match hex_to_bytes(difficulty) {
        Some(t) if !t.is_empty() => t,
        _ => return (String::new(), false),
    };
    let diff_len = difficulty.len().min(64);
    let seed_b = seed.as_bytes();
    let p1b = p1.as_bytes();
    let p2b = p2.as_bytes();
    let p3b = p3.as_bytes();

    for i in 0..MAX_ITER {
        let mut buf =
            Vec::with_capacity(p1b.len() + p2b.len() + p3b.len() + 24);
        buf.extend_from_slice(p1b);
        buf.extend_from_slice(i.to_string().as_bytes());
        buf.extend_from_slice(p2b);
        buf.extend_from_slice((i >> 1).to_string().as_bytes());
        buf.extend_from_slice(p3b);

        let b64 = B64.encode(&buf);
        let mut hasher = Sha3_512::new();
        hasher.update(seed_b);
        hasher.update(b64.as_bytes());
        let hash = hasher.finalize();

        // 与 Python 的 `hash[:diff_len] <= target` 语义一致（字节序 + 长度兜底）
        if &hash[..diff_len] <= target.as_slice() {
            return (b64, true);
        }
    }
    (String::new(), false)
}

/// sentinel prepare 用的 `p` token。
pub fn requirements_token(config: &[Value]) -> String {
    let seed = format!("{}", rand::random::<f64>());
    let (answer, _) = solve(&seed, "0fffff", config);
    format!("gAAAAAC{answer}")
}

/// 对话用的 `proof_token`。
pub fn answer_token(seed: &str, difficulty: &str, config: &[Value]) -> (String, bool) {
    let (answer, ok) = solve(seed, difficulty, config);
    if !ok {
        return (String::new(), false);
    }
    (format!("gAAAAAB{answer}"), true)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parts_shape() {
        let cfg = build_config("UA", "build", "script.js");
        let (p1, p2, p3) = parts(&cfg);
        assert!(p1.starts_with('[') && p1.ends_with(','));
        assert!(p2.starts_with(',') && p2.ends_with(','));
        assert!(p3.starts_with(',') && p3.ends_with(']'));
    }

    #[test]
    fn solves_easy_difficulty() {
        let cfg = build_config("UA", "build", "script.js");
        let (ans, ok) = answer_token("0.123456789", "0fffff", &cfg);
        assert!(ok);
        assert!(ans.starts_with("gAAAAAB"));
    }
}
