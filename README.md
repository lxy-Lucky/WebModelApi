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
| 配置 | TOML（自定义）+ JSON（IPC/API） |
| 日志 | tracing + 滚动文件，带 trace_id |

## 文档

- **[docs/使用说明.md](docs/使用说明.md)** —— 安装、托盘、四个页面、两种调用方式、常见问题
- **[docs/API.md](docs/API.md)** —— 全部暴露接口的参考（给接入方 / 二次开发者）

## 实现来源

- **上游协议**：依据 ChatGPT 官方 sentinel SDK —— `/backend-api/sentinel/sdk.js`
  会加载 `/sentinel/<version>/sdk.js`，本项目的 Proof-of-Work 与 Turnstile 求解
  是解出该 SDK 的字符串表后按其语义独立实现的；消息结构与 SSE 语义则来自
  本仓库 `docs/` 下的抓包记录。
- **架构与业务代码**：Rust workspace + Axum + Tauri + React，自研。

## 目录结构

```
WebModelApi/
├── config.toml              自定义配置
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
curl http://127.0.0.1:3897/v1/chat/completions \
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
curl http://127.0.0.1:3897/v1/chat/completions \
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

