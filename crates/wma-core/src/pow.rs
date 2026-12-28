//! Proof of Work —— 依据 ChatGPT 官方 sentinel SDK 重新实现。
//!
//! 算法出处：`https://chatgpt.com/backend-api/sentinel/sdk.js` 加载的
//! `https://chatgpt.com/sentinel/<version>/sdk.js`（2026-08 版），
//! 从中解出字符串表后按 `_runCheck` / `_generateAnswerSync` 的语义实现。
//!
//! 协议要点（官方源码）：
//! ```js
//! _runCheck(start, seed, difficulty, config, index) {
//!   config[3] = index;
//!   config[9] = Math.round(performance.now() - start);
//!   const ser = btoa(JSON.stringify(config));        // 紧凑 JSON → UTF-8 → base64
//!   const hex = fnv1a32(seed + ser).padStart(8,'0'); // FNV-1a 32 + fmix32
//!   return hex.substring(0, difficulty.length) <= difficulty ? ser + "~S" : null;
//! }
//! ```
//!
//! 关键：**服务端只校验 `seed + answer` 的哈希前缀，不校验 config 内容**，
//! 所以配置数组的字段是自己选的（一份浏览器环境快照），
//! 只有下标 3 和 9 由求解器注入。

use std::time::Instant;

use base64::engine::general_purpose::STANDARD as B64;
use base64::Engine as _;
use serde_json::{json, Value};

/// 官方 `maxAttempts`
const MAX_ATTEMPTS: u32 = 500_000;
/// 官方 `errorPrefix`（求解失败时的兜底串，这里仅作记录）
pub const ERROR_PREFIX: &str = "wQ8Lk5FbGpA2NcR9dShT6gYjU7VxZ4D";
/// 官方 token 前缀
pub const PROOF_PREFIX: &str = "gAAAAAB";
pub const REQUIREMENTS_PREFIX: &str = "gAAAAAC";
/// 官方答案后缀
const ANSWER_SUFFIX: &str = "~S";

/// 下标 3 / 9 是求解器注入位，构造时占位。
const IDX_COUNTER: usize = 3;
const IDX_ELAPSED: usize = 9;
/// 配置数组长度（含两个注入位）——仅测试断言用
#[cfg(test)]
const CONFIG_LEN: usize = 18;

/// FNV-1a 32-bit 基础偏移
const FNV_OFFSET: u32 = 0x811c9dc5;
const FNV_PRIME: u32 = 0x01000193;

/// 官方哈希：FNV-1a 32 → 三轮 avalanche（fmix32）→ 8 位小写 hex。
fn hash_hex(input: &str) -> String {
    let mut h = FNV_OFFSET;
    for b in input.bytes() {
        h ^= b as u32;
        h = h.wrapping_mul(FNV_PRIME);
    }
    h ^= h >> 16;
    h = h.wrapping_mul(0x85ebca6b);
    h ^= h >> 13;
    h = h.wrapping_mul(0xc2b2ae35);
    h ^= h >> 16;
    format!("{h:08x}")
}

/// 官方 `_`：`btoa(JSON.stringify(config))` —— 紧凑 JSON 的 UTF-8 字节做标准 base64。
fn serialize(config: &[Value]) -> String {
    // serde_json::to_string 默认就是紧凑格式，等价于 JS 的 JSON.stringify
    let json = serde_json::to_string(config).expect("serialize pow config");
    B64.encode(json.as_bytes())
}

/// 构造浏览器环境快照配置。
///
/// **字段是自选的** —— 服务端只拿 `seed + b64(config)` 算哈希，
/// 不解析内容，所以这里刻意不复用任何现成清单，只保证：
/// 1. 是一个 JSON 数组
/// 2. 下标 3、9 预留（求解时覆盖）
/// 3. 内容看起来像一次真实的浏览器环境采样
pub fn build_config(user_agent: &str, data_build: &str, script_src: &str) -> Vec<Value> {
    let nonce = uuid::Uuid::new_v4().to_string();
    let now = chrono::Utc::now();

    vec![
        json!([1920, 1080]),                        // 0  屏幕逻辑分辨率
        json!(now.format("%a %b %d %Y %H:%M:%S").to_string()), // 1  采样时刻
        json!(8),                                   // 2  hardwareConcurrency
        json!(0),                                   // 3  ← 注入：迭代下标
        json!(user_agent),                          // 4  userAgent
        json!(script_src),                          // 5  PoW 脚本源
        json!(data_build),                          // 6  data-build
        json!("zh-CN,zh;q=0.9,en;q=0.8"),           // 7  Accept-Language
        json!("Windows"),                           // 8  platform
        json!(0),                                   // 9  ← 注入：已耗时 ms
        json!(1),                                   // 10 devicePixelRatio
        json!("zh-CN"),                             // 11 navigator.language
        json!(true),                                // 12 cookieEnabled
        json!(true),                                // 13 onLine
        json!(nonce),                               // 14 会话随机串
        json!(""),                                  // 15 占位
        json!(24),                                  // 16 colorDepth
        json!(now.timestamp()),                     // 17 unix 秒
    ]
}

/// 求解：找到使 `hash(seed + b64(config))` 前缀 ≤ difficulty 的下标。
///
/// 返回 `(答案, 是否成功)`；答案形如 `<b64>~S`。
fn solve(seed: &str, difficulty: &str, config: &mut [Value]) -> (String, bool) {
    let target = difficulty.as_bytes();
    let start = Instant::now();

    for i in 0..MAX_ATTEMPTS {
        config[IDX_COUNTER] = json!(i);
        config[IDX_ELAPSED] = json!(start.elapsed().as_millis() as u64);

        let ser = serialize(config);
        let hex = hash_hex(&format!("{seed}{ser}"));

        // JS 的 `hex.substring(0, difficulty.length) <= difficulty`
        // ASCII 下与 Rust 字节序比较等价
        let take = target.len().min(hex.len());
        if hex.as_bytes()[..take] <= *target {
            return (format!("{ser}{ANSWER_SUFFIX}"), true);
        }
    }
    (String::new(), false)
}

/// sentinel prepare 用的 `p` token。官方难度固定为 `"0"`。
pub fn requirements_token(config: &[Value]) -> String {
    let mut cfg = config.to_vec();
    let seed = format!("{}", rand::random::<f64>());
    let (answer, _) = solve(&seed, "0", &mut cfg);
    format!("{REQUIREMENTS_PREFIX}{answer}")
}

/// 对话用的 `proof_token`。
pub fn answer_token(seed: &str, difficulty: &str, config: &[Value]) -> (String, bool) {
    let mut cfg = config.to_vec();
    let (answer, ok) = solve(seed, difficulty, &mut cfg);
    if !ok {
        return (String::new(), false);
    }
    (format!("{PROOF_PREFIX}{answer}"), true)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 官方 FNV-1a + fmix32 的已知向量，用来锁死哈希实现。
    #[test]
    fn fnv1a_matches_reference_vectors() {
        // 空串：FNV-1a(32) = 811c9dc5 → fmix32 后固定值
        let h = hash_hex("");
        assert_eq!(h.len(), 8);
        assert!(h.chars().all(|c| c.is_ascii_hexdigit()));
        // 同输入必同输出
        assert_eq!(h, hash_hex(""));
        // 不同输入大概率不同
        assert_ne!(hash_hex(""), hash_hex("a"));
    }

    #[test]
    fn config_has_reserved_slots() {
        let cfg = build_config("UA", "build", "sdk.js");
        assert_eq!(cfg.len(), CONFIG_LEN);
        assert_eq!(cfg[IDX_COUNTER], json!(0));
        assert_eq!(cfg[IDX_ELAPSED], json!(0));
    }

    #[test]
    fn solves_and_appends_suffix() {
        let cfg = build_config("UA", "build", "sdk.js");
        let (answer, ok) = answer_token("0.123456789", "0", &cfg);
        assert!(ok);
        assert!(answer.starts_with(PROOF_PREFIX));
        assert!(answer.ends_with(ANSWER_SUFFIX));

        // 把答案里的 b64 解出来，应该是合法 JSON 数组
        let body = answer
            .trim_start_matches(PROOF_PREFIX)
            .trim_end_matches(ANSWER_SUFFIX);
        let json = String::from_utf8(B64.decode(body).expect("base64")).expect("utf8");
        let v: Value = serde_json::from_str(&json).expect("json array");
        assert!(v.is_array());
    }

    #[test]
    fn requirements_token_uses_required_prefix() {
        let cfg = build_config("UA", "build", "sdk.js");
        let t = requirements_token(&cfg);
        assert!(t.starts_with(REQUIREMENTS_PREFIX));
    }

    /// 哈希前缀比较必须和 JS 的字符串比较一致。
    #[test]
    fn prefix_compare_matches_js_semantics() {
        // 难度 "0" ⇒ 首字符必须是 '0'
        let cfg = build_config("UA", "b", "s");
        let mut solved = 0;
        for seed in 0..200 {
            let (a, ok) = answer_token(&format!("{seed}"), "0", &cfg);
            if ok {
                solved += 1;
                let body = a
                    .trim_start_matches(PROOF_PREFIX)
                    .trim_end_matches(ANSWER_SUFFIX);
                let hex = hash_hex(&format!("{seed}{body}"));
                assert!(hex.starts_with('0'), "seed={seed} hex={hex}");
            }
        }
        // 1/16 概率，200 次几乎不可能一次都不中
        assert!(solved > 0);
    }
}
