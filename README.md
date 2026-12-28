# WebModelApi

把 ChatGPT 网页版账号变成标准 OpenAI 兼容 API 的桌面服务。

- **数据面**：`POST /v1/chat/completions`（流式 / 非流式）、`GET /v1/models`
- **控制面**：Tauri 2 桌面壳 + React 控制台（账号池、请求日志、设置）
- **上游**：ChatGPT 网页版协议（sentinel 两步 → prepare/conduit → `f/conversation` → JSON-Patch SSE）

## 技术栈

| 层 | 选型 |
| --- | --- |
| 语言 / 异步 | Rust + Tokio |
| 数据面 | Axum |
| 桌面 | Tauri 2 + React/TS（Tailwind CSS + shadcn 风格组件 + Glass UI + Lucide React + Motion + Zustand） |
| 存储 | SQLite（rusqlite，WAL） |
| 配置 | TOML（人写）+ JSON（IPC/API） |
| 日志 | tracing + 滚动文件，带 trace_id |

## 文档

- **[docs/使用说明.md](docs/使用说明.md)** —— 安装、托盘、四个页面、两种调用方式、常见问题
- **[docs/API.md](docs/API.md)** —— 全部暴露接口的参考（给接入方 / 二次开发者）

## 目录结构

```
WebModelApi/
├── config.toml              人写配置
├── crates/
│   ├── wma-core/            上游协议：PoW、Turnstile、sentinel、prepare/conduit、SSE 解析、消息转换
│   ├── wma-store/           rusqlite：账号池、请求日志、设置
│   └── wma-server/          Axum 数据面 + 控制面 + tracing 初始化
├── src-tauri/               Tauri 2 壳（启动窗口 + 同 runtime 内嵌 Axum）
└── src/                     React 控制台
    ├── components/ui.tsx    shadcn 风格基础组件
    ├── pages/               总览 / 账号池 / 请求日志 / 设置
    ├── store/               Zustand
    └── lib/                 HTTP 客户端、工具
```

## 运行

### 只跑数据面（无窗口）

```powershell
cargo run -p wma-server
```

### 完整桌面应用

```powershell
npm install
npm run dev          # 另开一个终端跑前端（vite:5173）
cargo tauri dev      # 启动桌面壳，内嵌 Axum 数据面
```

> `src-tauri` 与 `wma-server` 都监听 `config.toml` 里的 `bind`，**不要同时启动两者**。

### 构建检查

```powershell
cargo build          # Rust 全量
cargo test           # 9 个单测
npm run build        # 前端 tsc + vite
```

## 接入

```bash
curl http://127.0.0.1:5005/v1/chat/completions \
  -H "Authorization: Bearer <AccessToken>" \
  -H "Content-Type: application/json" \
  -d '{"model":"auto","stream":true,
       "messages":[{"role":"user","content":"hello"}]}'
```

鉴权两种模式（见 `config.toml` 的 `[server]`）：

- `api_keys` **为空**：`Bearer` 直接当作 ChatGPT 的 AccessToken（可写 `<token>,<account_id>` 用 Team 工作区）
- `api_keys` **非空**：`Bearer` 必须是其中之一，服务端从账号池轮询选号

## 多轮会话续聊

首轮响应会带两个字段：

```json
{
  "choices": [...],
  "conversation_id": "6b316ff1-…",
  "parent_message_id": "bf7a704c-…"
}
```

下一轮把它们原样传回来即可（流式则在 chunk 上）：

```bash
curl http://127.0.0.1:5005/v1/chat/completions \
  -H "Authorization: Bearer <token>" -H "Content-Type: application/json" \
  -d '{"model":"auto",
       "conversation_id":"6b316ff1-…",
       "parent_message_id":"bf7a704c-…",
       "messages":[{"role":"user","content":"我叫什么？"}]}'
```

行为细节：

- 带 `conversation_id` 时**只发送 `messages` 的最后一条** —— 历史在上游，重复灌会串味
- `parent_message_id` 可以不传：服务端有 `conversation_id → 最后一条 assistant 消息 id` 的
  内存缓存（24h TTL，512 条上限），会自动补
- `history_disabled` 默认 `true`（临时聊天）。**画图必须传 `false`**，
  上游规定临时聊天不能生成图片

## 图片输出

画图轮次的响应 `content` 里会是 markdown 图片：

```json
{"choices":[{"message":{"content":"\n\n![image](/v1/images/0fc0c418…)\n\n"}}]}
```

URL 指向本服务的 `GET /v1/images/{token}`，首次访问时服务端才用存好的凭据去上游
换字节并缓存（6h TTL，256 条上限），随后直接返回 `image/png`。

**为什么不直接透传上游 `download_url`**：那个地址带签名会过期，而且取它必须带账号
`Bearer` —— 写进 markdown 等于把凭据泄漏给所有下游客户端。所以换成自己的随机令牌。

判定「这是输出图而不是用户上传的参考图」必须三个条件同时成立
（见 `wma-core/src/sse.rs::image_result_file_id`）：

1. `author.name` 是 `image_gen` 或以 `t2uay3k` 开头
2. part 的 `content_type` 是 `image_asset_pointer`
3. part 的 `metadata.generation` 非空 —— 输入附件没有这个字段

## 请求体字段

| 字段 | 类型 | 说明 |
| --- | --- | --- |
| `model` | string | 对外模型名，经 `models.map` 映射到上游 slug |
| `messages` | array | 标准 OpenAI 消息；带图片时支持 `image_url`（URL / base64） |
| `stream` | bool | 流式 / 非流式 |
| `conversation_id` | string | 续聊：上一轮返回的会话 id |
| `parent_message_id` | string | 续聊：上一轮返回的消息 id，可省略 |
| `history_disabled` | bool | 默认 `true`；画图需 `false` |



`config.toml` 分六段：`server` / `upstream` / `models` / `logging` / `storage` / `limits`。
改动需重启。运行时可改的设置走 `PUT /admin/settings`（JSON，存 SQLite）。

关键项：

| 键 | 说明 |
| --- | --- |
| `upstream.proxy` | 出站代理。**本机直连 chatgpt.com 不通时必填** |
| `models.map` | 对外模型名 → 上游 slug，官网换代时改这里即可 |
| `limits.min_interval_secs` | 账号两次请求最小间隔 |
| `limits.cooldown_*` | 连续失败后冷却 |
| `server.admin_key` | 控制面密钥，留空则依赖只监听本机 |

## 上游协议要点（实测于 2026-12-27）

1. **sentinel token 一次性**：每轮对话前都要重新跑
   `sentinel/chat-requirements/prepare` → PoW/Turnstile → `finalize`。
   复用会得到 `403 Unusual activity`，必须识别成「重取 sentinel」而不是风控冷却。
2. **两段式**：`f/conversation/prepare` 换 `conduit_token`（**60 秒有效**），
   紧接着 `f/conversation` 发正式请求。
3. **SSE 是 JSON Patch 流**：`event: delta_encoding` / `event: delta`，
   文本既可能整段出现在 `message.content.parts[0]`，也可能走
   `/message/content/parts/0` 的 `append`，两条路径都要支持。
4. **必须过滤隐藏 system 消息**（`is_visually_hidden_from_conversation: true`）。
5. 模型 slug 已整代换到 `gpt-6` / `gpt-5.6-*` / `auto` / `research` 系。

## 已知边界

- 上游协议会持续变化，`models.map` 与 `wma-core` 需要跟着更新
- `usage` 的 token 数是估算值（CJK 按 1 token、其余按 4 字符），非官方词表
- 有账号风控风险，`limits` 只是最小保护
- 画图要求 `history_disabled: false`，会把该轮写进账号的上游历史
- 图片令牌 6 小时过期，markdown 里的图片 URL 不能长期缓存

## 自测

```powershell
cargo test                     # 13 个单测
python scripts/e2e.py --token-file <你的 token 文件>
```

`e2e.py` 覆盖：首轮建会话 → 续聊（带 parent）→ 续聊（只带 conversation_id）
→ 画图并回取图片，四项逐项打 PASS/FAIL。

排查上游协议时设 `WMA_SSE_DUMP=<path>`，会把原始 SSE 帧逐行落盘。

