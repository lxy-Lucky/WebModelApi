import { useEffect, useState } from "react";
import { motion } from "motion/react";
import { Plus, RefreshCw, Trash2, Zap } from "lucide-react";
import { api } from "../lib/api";
import { fmtTime } from "../lib/utils";
import { useAppStore } from "../store/useAppStore";
import { Badge, Button, Card, CardTitle, Input, Table, Td, Textarea, Th } from "../components/ui";

export function Accounts() {
  const { accounts, refresh, setToast, loading } = useAppStore();
  const [text, setText] = useState("");

  useEffect(() => {
    void refresh();
  }, [refresh]);

  async function add() {
    if (!text.trim()) return;
    try {
      const r = await api.addAccounts(text);
      setText("");
      setToast(`已导入 ${r.imported} 个账号`);
      await refresh();
    } catch (e) {
      setToast(`导入失败：${(e as Error).message}`);
    }
  }

  async function remove(id: number) {
    try {
      await api.deleteAccount(id);
      setToast("已删除");
      await refresh();
    } catch (e) {
      setToast(`删除失败：${(e as Error).message}`);
    }
  }

  /** 备注失焦或回车时保存 */
  async function saveLabel(id: number, value: string) {
    const next = value.trim();
    const current = accounts.find((a) => a.id === id)?.label ?? "";
    if (next === current) return;
    try {
      await api.updateAccountLabel(id, next);
      setToast(next ? "备注已保存" : "备注已清空");
      await refresh();
    } catch (e) {
      setToast(`保存失败：${(e as Error).message}`);
    }
  }

  async function clearCooldown(id: number) {
    try {
      await api.clearCooldown(id);
      setToast("已解除冷却");
      await refresh();
    } catch (e) {
      setToast(`操作失败：${(e as Error).message}`);
    }
  }

  async function clearAll() {
    if (!window.confirm("确定清空全部账号？此操作不可撤销。")) return;
    try {
      await api.clearAccounts();
      setToast("已清空");
      await refresh();
    } catch (e) {
      setToast(`清空失败：${(e as Error).message}`);
    }
  }

  return (
    <div className="space-y-4">
      <Card>
        <CardTitle>导入账号</CardTitle>
        <p className="mt-1.5 text-xs text-[var(--ink-soft)]">
          每行一个 AccessToken 或 RefreshToken，<code className="mono">#</code> 开头视为注释。
          RefreshToken（45 位）会在使用时自动换取 AccessToken。
        </p>
        <Textarea
          className="mt-3"
          value={text}
          onChange={(e) => setText(e.target.value)}
          placeholder={"eyJhbGciOi...\n# 或 45 位 RefreshToken"}
          spellCheck={false}
        />
        <div className="mt-3 flex gap-2">
          <Button onClick={add} disabled={!text.trim() || loading}>
            <Plus size={16} /> 导入
          </Button>
          <Button variant="ghost" onClick={() => void refresh()}>
            <RefreshCw size={16} /> 刷新
          </Button>
          <Button variant="danger" className="ml-auto" onClick={clearAll}>
            <Trash2 size={16} /> 清空全部
          </Button>
        </div>
      </Card>

      <Card className="!p-0">
        <div className="flex items-center justify-between px-5 pt-5 pb-3">
          <CardTitle>账号池（{accounts.length}）</CardTitle>
        </div>
        <div className="px-5 pb-5">
          {accounts.length === 0 ? (
            <div className="py-14 text-center text-sm text-[var(--ink-soft)]">
              还没有账号，先在上面导入
            </div>
          ) : (
            <Table>
              <thead>
                <tr>
                  <Th>#</Th>
                  <Th>名称</Th>
                  <Th>状态</Th>
                  <Th>类型</Th>
                  <Th>套餐</Th>
                  <Th>失败</Th>
                  <Th>最近使用</Th>
                  <Th>冷却至</Th>
                  <Th>错误</Th>
                  <Th className="text-right">操作</Th>
                </tr>
              </thead>
              <tbody>
                {accounts.map((a) => (
                  <motion.tr
                    key={a.id}
                    initial={{ opacity: 0 }}
                    animate={{ opacity: 1 }}
                    className="border-t border-[var(--glass-border)]"
                  >
                    <Td className="mono">{a.id}</Td>
                    <Td>
                      <Input
                        key={`${a.id}-${a.label ?? ""}`}
                        defaultValue={a.label ?? ""}
                        placeholder="填个备注，方便分辨"
                        aria-label="账号备注"
                        className="min-w-36 px-2 py-1.5 text-xs"
                        onBlur={(e) => void saveLabel(a.id, e.target.value)}
                        onKeyDown={(e) => {
                          if (e.key === "Enter") {
                            (e.target as HTMLInputElement).blur();
                          }
                        }}
                      />
                    </Td>
                    <Td>
                      <Badge tone={a.status}>{a.status}</Badge>
                    </Td>
                    <Td className="mono text-xs">{a.token_kind}</Td>
                    <Td>{a.plan_type ?? "—"}</Td>
                    <Td className="tabular-nums">{a.fail_count}</Td>
                    <Td className="text-xs">{fmtTime(a.last_used_at)}</Td>
                    <Td className="text-xs">{fmtTime(a.cooldown_until)}</Td>
                    <Td
                      className="max-w-56 truncate text-xs text-[var(--ink-soft)]"
                      title={a.last_error ?? ""}
                    >
                      {a.last_error ?? "—"}
                    </Td>
                    <Td>
                      <div className="flex justify-end gap-1">
                        <Button
                          variant="ghost"
                          className="px-2 py-1.5"
                          title="解除冷却"
                          onClick={() => void clearCooldown(a.id)}
                        >
                          <Zap size={14} />
                        </Button>
                        <Button
                          variant="ghost"
                          className="px-2 py-1.5 text-red-500"
                          title="删除"
                          onClick={() => void remove(a.id)}
                        >
                          <Trash2 size={14} />
                        </Button>
                      </div>
                    </Td>
                  </motion.tr>
                ))}
              </tbody>
            </Table>
          )}
        </div>
      </Card>
    </div>
  );
}
