/**
 * 数据面 / 控制面 HTTP 客户端。
 *
 * base URL 分两种情况：
 *  - dev：vite 把 `/admin`、`/v1` 代理到 127.0.0.1:5005，用相对路径即可
 *  - release：内嵌前端跑在 `http://tauri.localhost`，相对路径会打到 Tauri 自己的
 *    资源服务器而不是数据面，必须换成绝对地址（由 `server_info` 命令给出）
 */

let cachedBase: string | null = null;

async function resolveBase(): Promise<string> {
  if (cachedBase !== null) return cachedBase;
  if (import.meta.env.DEV) {
    cachedBase = "";
    return cachedBase;
  }
  const w = window as unknown as {
    __TAURI__?: { core?: { invoke?: (cmd: string) => Promise<unknown> } };
  };
  const invoke = w.__TAURI__?.core?.invoke;
  if (invoke) {
    try {
      const r = (await invoke("server_info")) as { base_url?: string };
      if (r?.base_url) {
        cachedBase = r.base_url.replace(/\/+$/, "");
        return cachedBase;
      }
    } catch {
      /* 落到默认值 */
    }
  }
  cachedBase = "http://127.0.0.1:5005";
  return cachedBase;
}

export interface Overview {
  version: string;
  bind: string;
  upstream: string;
  proxy: string | null;
  accounts_active: number;
  accounts_total: number;
  logs_total: number;
  models: string[];
  device_id: string;
}

export interface Account {
  id: number;
  label: string | null;
  token_kind: string;
  chatgpt_account_id: string | null;
  status: "active" | "error" | "cooldown";
  plan_type: string | null;
  fail_count: number;
  last_used_at: number | null;
  cooldown_until: number | null;
  last_error: string | null;
  created_at: number;
  updated_at: number;
}

export interface RequestLog {
  id: number;
  trace_id: string;
  ts: number;
  model_request: string | null;
  model_upstream: string | null;
  account_id: string | null;
  stream: boolean;
  http_status: number | null;
  duration_ms: number | null;
  prompt_tokens: number | null;
  completion_tokens: number | null;
  error: string | null;
}

async function request<T>(path: string, init?: RequestInit): Promise<T> {
  const base = await resolveBase();
  const res = await fetch(base + path, {
    headers: { "content-type": "application/json" },
    ...init,
  });
  if (!res.ok) {
    let msg = `${res.status} ${res.statusText}`;
    try {
      const body = await res.json();
      msg = body?.error?.message ?? body?.detail ?? msg;
    } catch {
      /* ignore */
    }
    throw new Error(msg);
  }
  return (await res.json()) as T;
}

export const api = {
  overview: () => request<Overview>("/admin/overview"),

  accounts: () => request<{ accounts: Account[] }>("/admin/accounts"),

  addAccounts: (text: string) =>
    request<{ imported: number }>("/admin/accounts", {
      method: "POST",
      body: JSON.stringify({ text }),
    }),

  deleteAccount: (id: number) =>
    request(`/admin/accounts/${id}`, { method: "DELETE" }),

  /** 改账号备注名（表格里直接编辑） */
  updateAccountLabel: (id: number, label: string) =>
    request<{ status: string }>(`/admin/accounts/${id}`, {
      method: "PUT",
      body: JSON.stringify({ label }),
    }),

  clearCooldown: (id: number) =>
    request(`/admin/accounts/${id}/clear-cooldown`, { method: "POST" }),

  clearAccounts: () =>
    request("/admin/accounts", { method: "DELETE" }),

  logs: (limit = 100) =>
    request<{ logs: RequestLog[] }>(`/admin/logs?limit=${limit}`),

  clearLogs: () => request("/admin/logs", { method: "DELETE" }),

  settings: () =>
    request<{ settings: Record<string, unknown> }>("/admin/settings"),

  putSettings: (values: Record<string, unknown>) =>
    request("/admin/settings", {
      method: "PUT",
      body: JSON.stringify({ values }),
    }),

  /** 下载运行时设置的 JSON 模板（模板内容由后端给出，不会和实现漂移） */
  downloadSettingsTemplate: async () => {
    const base = await resolveBase();
    const res = await fetch(base + "/admin/settings/template");
    if (!res.ok) {
      throw new Error(`模板下载失败：${res.status} ${res.statusText}`);
    }
    const blob = await res.blob();
    const url = URL.createObjectURL(blob);
    const a = document.createElement("a");
    a.href = url;
    a.download = "webmodelapi-settings.json";
    document.body.appendChild(a);
    a.click();
    a.remove();
    URL.revokeObjectURL(url);
  },
};
