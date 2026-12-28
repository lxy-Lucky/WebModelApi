import { useEffect, useState } from "react";
import { Download, FileCode2, Save } from "lucide-react";
import { api } from "../lib/api";
import { cn } from "../lib/utils";
import { useAppStore } from "../store/useAppStore";
import { Button, Card, CardTitle, Textarea } from "../components/ui";

function Toggle({
  on,
  onToggle,
  label,
}: {
  on: boolean;
  onToggle: () => void;
  label: string;
}) {
  return (
    <button
      type="button"
      role="switch"
      aria-checked={on}
      aria-label={label}
      onClick={onToggle}
      className={cn(
        "relative h-7 w-14 shrink-0 rounded-full transition-colors duration-200 focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-[var(--accent)]",
        on ? "bg-[var(--accent)]" : "bg-slate-400/60",
      )}
    >
      <span
        className={cn(
          "absolute top-1 h-5 w-5 rounded-full bg-white shadow transition-all duration-200",
          on ? "left-8" : "left-1",
        )}
      />
    </button>
  );
}

/**
 * 配置分两层，和技术栈约定一致：
 *  - config.toml      自定义，服务启动时读，改动需重启
 *  - /admin/settings  运行时可改，存 SQLite，JSON 格式，立即生效
 */
export function Settings() {
  const { settings, setToast, refresh } = useAppStore();
  const [draft, setDraft] = useState("");
  const [dirty, setDirty] = useState(false);
  const [busy, setBusy] = useState(false);

  useEffect(() => {
    if (!dirty) setDraft(JSON.stringify(settings, null, 2));
  }, [settings, dirty]);

  // true = 临时聊天，网页端看不到；false = 写入上游历史，官网能翻到
  const historyDisabled = (settings.history_disabled as boolean | undefined) ?? true;

  async function save() {
    let parsed: Record<string, unknown>;
    try {
      parsed = JSON.parse(draft) as Record<string, unknown>;
    } catch (e) {
      setToast(`JSON 解析失败：${(e as Error).message}`);
      return;
    }
    try {
      await api.putSettings(parsed);
      setDirty(false);
      setToast("设置已保存");
      await refresh();
    } catch (e) {
      setToast(`保存失败：${(e as Error).message}`);
    }
  }

  async function toggleHistory() {
    const next = !historyDisabled;
    setBusy(true);
    try {
      await api.putSettings({ history_disabled: next });
      setToast(
        next
          ? "已关闭保存：这轮对话网页端看不到"
          : "已开启保存：对话会写进上游历史，官网能翻到",
      );
      await refresh();
    } catch (e) {
      setToast(`切换失败：${(e as Error).message}`);
    } finally {
      setBusy(false);
    }
  }

  async function downloadTemplate() {
    setBusy(true);
    try {
      await api.downloadSettingsTemplate();
      setToast("模板已下载");
    } catch (e) {
      setToast(`下载失败：${(e as Error).message}`);
    } finally {
      setBusy(false);
    }
  }

  return (
    <div className="space-y-4">
      <Card>
        <div className="flex items-start justify-between gap-4">
          <div className="min-w-0">
            <CardTitle>保存对话到网页端</CardTitle>
            <p className="mt-1.5 text-sm text-[var(--ink-soft)]">
              关闭后走「临时聊天」，ChatGPT 官网看不到这轮对话；开启则写入上游历史，
              可以在官网继续聊。
              <br />
              <span className="text-xs">
                注意：<b>画图必须开启</b>，上游规定临时聊天不能生成图片。
              </span>
            </p>
          </div>
          <div className="flex shrink-0 items-center gap-3">
            <span className="text-sm text-[var(--ink-soft)]">
              {historyDisabled ? "不保存" : "保存"}
            </span>
            <Toggle
              on={!historyDisabled}
              onToggle={() => void toggleHistory()}
              label="保存对话到网页端"
            />
          </div>
        </div>
      </Card>

      <Card>
        <CardTitle>配置分层</CardTitle>
        <div className="mt-3 space-y-2 text-sm text-[var(--ink-soft)]">
          <div className="flex items-start gap-2">
            <FileCode2 size={16} className="mt-0.5 shrink-0" />
            <div>
              <code className="mono text-[var(--ink)]">config.toml</code>
              —— 自定义静态配置（监听地址、上游、代理、模型映射、日志、存储、限流），
              服务启动时读取，改完需重启。
            </div>
          </div>
          <div className="flex items-start gap-2">
            <FileCode2 size={16} className="mt-0.5 shrink-0" />
            <div>
              <code className="mono text-[var(--ink)]">/admin/settings</code>
              —— 运行时可改的设置，JSON 格式，落在 SQLite 的
              <code className="mono"> settings</code> 表里，改完立即生效。
            </div>
          </div>
        </div>
      </Card>

      <Card>
        <div className="flex flex-wrap items-center justify-between gap-2">
          <CardTitle>运行时设置（JSON）</CardTitle>
          <div className="flex gap-2">
            <Button variant="outline" onClick={() => void downloadTemplate()} disabled={busy}>
              <Download size={15} /> 下载模板
            </Button>
            <Button onClick={() => void save()} disabled={!dirty}>
              <Save size={15} /> 保存
            </Button>
          </div>
        </div>
        <Textarea
          className="mt-3 min-h-64"
          value={draft}
          spellCheck={false}
          onChange={(e) => {
            setDraft(e.target.value);
            setDirty(true);
          }}
        />
        <p className="mt-2 text-xs text-[var(--ink-soft)]">
          {dirty ? "有未保存的修改" : "与服务端一致"}
          {"　·　"}
          「下载模板」拿到的是后端当前实现的真实键，不是手写清单，不会和代码漂移。
        </p>
      </Card>
    </div>
  );
}
