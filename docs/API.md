# API 参考

服务启动后暴露的全部接口。给接入方 / 二次开发者看。

> 默认监听 `127.0.0.1:3897`（见 `config.toml` 的 `[server] bind`）。
> 若设置了 `api_prefix`，所有路径都要加前缀，例如 `/mykey/v1/chat/completions`。

---

## 一、鉴权规则

| 分组 | 鉴权方式 | 说明 |
| --- | --- | --- |
| `/v1/*` | `Authorization: Bearer <key>` | 见下方两种模式 |
| `/v1/images/{token}` | **无鉴权** | URL 里是随机令牌，本身不可猜 |
| `/admin/*` | `X-Admin-Key: <admin_key>` | `admin_key` 为空则不校验 |

### `/v1/*` 的两种模式（由 `config.toml` 的 `[server] api_keys` 决定）

**模式 A —— `api_keys` 为空（默认）**

`Bearer` 直接当作 ChatGPT 的凭据用：

```http
Authorization: Bearer <ChatGPT 的 AccessToken>
```

也支持 `<AccessToken>,<ChatGPT-Account-ID>` 用 Team 工作区。

**模式 B —— `api_keys` 非空**

```toml
[server]
api_keys = ["sk-my-secret"]
```

此时 `Bearer` 必须是 `api_keys` 里的值，服务端**从账号池挑号**去打上游。
调用方不需要持有任何 ChatGPT 凭据 —— 这就是账号池的意义。

```http
Authorization: Bearer sk-my-secret
```

---

## 二、数据面 `/v1`

### `POST /v1/chat/completions`

标准 OpenAI Chat Completions。

**请求体**

| 字段 | 类型 | 必填 | 说明 |
| --- | --- | --- | --- |
| `model` | string | 否 | 不传时用运行时设置 `default_model`，再没有则 `auto` |
| `messages` | array | **是** | 标准 OpenAI 消息；支持 `image_url`（URL 或 base64） |
| `stream` | bool | 否 | 默认 `false` |
| `conversation_id` | string | 否 | 续聊：上一轮返回的会话 id |
| `parent_message_id` | string | 否 | 续聊：上一轮返回的消息 id，可省略（服务端有缓存） |
| `history_disabled` | bool | 否 | 单次覆盖是否写入上游历史，见下 |
| `max_tokens` / `temperature` / `top_p` / `user` | — | 否 | 接受但不影响上游 |

**`history_disabled` 三级优先级**：请求体 > 运行时设置 `history_disabled` > 默认 `true`。

- `true` = 临时聊天，**ChatGPT 官网看不到这轮对话**
- `false` = 写入上游历史，官网能翻到
- **画图必须为 `false`**（上游规定临时聊天不能生成图片）

**非流式响应**（`stream: false`）

```json
{
  "id": "chatcmpl-...",
  "object": "chat.completion",
  "created": 1798455736,
  "model": "gpt-6",
  "choices": [{
    "index": 0,
    "message": { "role": "assistant", "content": "收到" },
    "logprobs": null,
    "finish_reason": "stop"
  }],
  "usage": { "prompt_tokens": 14, "completion_tokens": 2, "total_tokens": 16 },
  "conversation_id": "6b3241b8-...",
  "parent_message_id": "e63bf1c6-..."
}
```

`conversation_id` / `parent_message_id` 是**续聊用的扩展字段**，原样带回请求即可接着聊。

**流式响应**（`stream: true`）

`text/event-stream`，每帧：

```text
data: {"id":"chatcmpl-...","object":"chat.completion.chunk","created":...,"model":"auto",
       "choices":[{"index":0,"delta":{"role":"assistant","content":""},
                   "logprobs":null,"finish_reason":null}]}

data: {"...","choices":[{"delta":{"content":"收"},"..."}],
       "conversation_id":"6b324096-...","parent_message_id":"0ad120c8-..."}

data: {"...","choices":[{"delta":{},"finish_reason":"stop"}]}
data: [DONE]
```

- 首帧 `delta.role = "assistant"`
- 中间帧只带 `delta.content`
- 末帧 `finish_reason`，随后 `data: [DONE]`
- **`conversation_id` / `parent_message_id` 从已知起附加在每一帧上**，方便客户端随时取用
- 模型生成图片时，`delta.content` 里是 markdown 图片，形如
  `\n\n![image](/v1/images/<token>)\n\n`

**错误**

```json
{ "error": { "message": "...", "type": "server_error", "param": null, "code": null } }
```

常见状态码：`400` 参数错、`401` 凭据无效、`403` 上游拒绝、`429` 上游限流、
`502` 上游返回空、`503` 账号池无可用账号。

**重试**：`sentinel 失效 / 上游 4xx-5xx / 网络错误` 会自动重试 `RETRY_TIMES` 次并换号，
调用方一般不需要自己重试。

---

### `GET /v1/models`

```json
{ "object": "list", "data": [
  { "id": "auto", "object": "model", "created": 1735689600, "owned_by": "webmodelapi" }
]}
```

返回的是 `config.toml` 里 `[models.map]` 的 key 列表。

---

### `GET /v1/images/{token}`

取回上游生成的图片，`200` + `image/png`（或原 mime），带 `Cache-Control: public, max-age=86400`。

- token 由服务端签发，**6 小时过期**，不要长期缓存该 URL
- 无需任何鉴权头
- `404` = token 不存在或已过期

---

## 三、控制面 `/admin`

全部需要 `X-Admin-Key`（当 `admin_key` 非空时）。这些接口只该暴露给本机 UI，
**不要转发到公网**。

| 方法 | 路径 | 说明 |
| --- | --- | --- |
| `GET` | `/admin/overview` | 版本、监听地址、上游、代理、账号数、日志数、模型列表、device_id |
| `GET` | `/admin/accounts` | 账号列表（**不含 token 本体**，只有 kind / 状态 / 备注 / 错误） |
| `POST` | `/admin/accounts` | 批量导入，body `{"text":"每行一个token\n# 注释"}` |
| `PUT` | `/admin/accounts/{id}` | 改备注名，body `{"label":"我的小号"}` |
| `DELETE` | `/admin/accounts/{id}` | 删除一个 |
| `POST` | `/admin/accounts/{id}/clear-cooldown` | 解除冷却 |
| `DELETE` | `/admin/accounts` | 清空全部账号 |
| `GET` | `/admin/logs?limit=100` | 请求日志，含 trace_id / 模型映射 / 耗时 / tokens / 错误 |
| `DELETE` | `/admin/logs` | 清空日志 |
| `GET` | `/admin/settings` | 运行时设置（JSON） |
| `PUT` | `/admin/settings` | 写运行时设置，body `{"values":{"history_disabled":false}}`，**立即生效** |
| `GET` | `/admin/settings/template` | 可下载的 JSON 模板，带 `Content-Disposition` |

### 运行时设置有哪些

由 `crates/wma-server/src/settings.rs` 定义（**唯一事实来源**）：

| 键 | 类型 | 默认 | 作用 |
| --- | --- | --- | --- |
| `history_disabled` | bool | `true` | 是否不写入上游历史，即网页端能不能看到这轮对话 |
| `default_model` | string | `"auto"` | 请求不带 `model` 时用哪个 |

模板接口返回的内容和后端实际读取的键永远一致 —— 新增设置必须同步加到
`settings.rs::template()`，否则前端拿到的模板会缺项。

---

## 四、日志与排查

- 日志文件：`config.toml` 的 `[logging] dir`（默认 `logs/`，按天滚动 `wma.YYYY-MM-DD.log`）
- 每条请求有 `trace_id`，响应头 `x-request-id` 同值，可用它在日志和 `/admin/logs` 里对齐
- 排查上游协议时设环境变量 `WMA_SSE_DUMP=<path>`，会把原始 SSE 帧逐行落盘

---

## 五、已知行为

- **sentinel token 一次性**：每轮对话服务端都会重新向上游取，调用方无感知
- **上游协议会变**：模型 slug 在 `config.toml` 的 `[models.map]` 里改，不用改代码
- **`usage` 是估算值**：CJK 按 1 token、其余按 4 字符，不是官方词表
- **风控**：账号连续失败会自动冷却，`[limits]` 段可调
