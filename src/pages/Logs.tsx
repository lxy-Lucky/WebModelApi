import { useEffect } from "react";
import { motion } from "motion/react";
import { RefreshCw, Trash2 } from "lucide-react";
import { api } from "../lib/api";
import { fmtDuration, fmtTime } from "../lib/utils";
import { useAppStore } from "../store/useAppStore";
import { Badge, Button, Card, CardTitle, Table, Td, Th } from "../components/ui";

export function Logs() {
  const { logs, loadLogs, setToast } = useAppStore();

  useEffect(() => {
    void loadLogs(200);
    const t = window.setInterval(() => void loadLogs(200), 5000);
    return () => window.clearInterval(t);
  }, [loadLogs]);

  async function clear() {
    if (!window.confirm("清空全部请求日志？")) return;
    try {
      await api.clearLogs();
      setToast("日志已清空");
      await loadLogs(200);
    } catch (e) {
      setToast(`失败：${(e as Error).message}`);
    }
  }

  return (
    <Card className="!p-0 flex h-[calc(100vh-2rem)] flex-col">
      <div className="flex shrink-0 items-center justify-between px-5 pt-5 pb-3">
        <CardTitle>请求日志（{logs.length}）</CardTitle>
        <div className="flex gap-2">
          <Button variant="outline" onClick={() => void loadLogs(200)}>
            <RefreshCw size={15} /> 刷新
          </Button>
          <Button variant="ghost" onClick={clear}>
            <Trash2 size={15} /> 清空
          </Button>
        </div>
      </div>
      <div className="min-h-0 flex-1 px-5 pb-5">
        {logs.length === 0 ? (
          <div className="py-14 text-center text-sm text-[var(--ink-soft)]">
            暂无请求记录
          </div>
        ) : (
          <Table className="h-full">
            <thead>
              <tr>
                <Th>时间</Th>
                <Th>trace</Th>
                <Th>请求模型</Th>
                <Th>上游模型</Th>
                <Th>流式</Th>
                <Th>状态</Th>
                <Th>耗时</Th>
                <Th>tokens</Th>
                <Th>错误</Th>
              </tr>
            </thead>
            <tbody>
              {logs.map((l) => (
                <motion.tr
                  key={l.id}
                  initial={{ opacity: 0, x: -6 }}
                  animate={{ opacity: 1, x: 0 }}
                  className="border-t border-[var(--glass-border)]"
                >
                  <Td className="whitespace-nowrap text-xs">{fmtTime(l.ts)}</Td>
                  <Td className="mono max-w-40 truncate text-xs" title={l.trace_id}>
                    {l.trace_id.slice(0, 8)}
                  </Td>
                  <Td className="mono text-xs">{l.model_request}</Td>
                  <Td className="mono text-xs">{l.model_upstream}</Td>
                  <Td>
                    <Badge tone={l.stream ? "active" : "neutral"}>
                      {l.stream ? "stream" : "json"}
                    </Badge>
                  </Td>
                  <Td>
                    <Badge
                      tone={
                        l.http_status && l.http_status < 400
                          ? "active"
                          : "error"
                      }
                    >
                      {l.http_status ?? "—"}
                    </Badge>
                  </Td>
                  <Td className="tabular-nums text-xs">
                    {fmtDuration(l.duration_ms)}
                  </Td>
                  <Td className="tabular-nums text-xs">
                    {l.prompt_tokens ?? "—"} / {l.completion_tokens ?? "—"}
                  </Td>
                  <Td
                    className="max-w-56 truncate text-xs text-[var(--ink-soft)]"
                    title={l.error ?? ""}
                  >
                    {l.error ?? "—"}
                  </Td>
                </motion.tr>
              ))}
            </tbody>
          </Table>
        )}
      </div>
    </Card>
  );
}
