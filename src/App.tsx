import { useEffect } from "react";
import { AnimatePresence, motion } from "motion/react";
import {
  Activity,
  Boxes,
  LayoutDashboard,
  ScrollText,
  Settings2,
  Terminal,
} from "lucide-react";
import { useAppStore, type Page } from "./store/useAppStore";
import { Overview } from "./pages/Overview";
import { Accounts } from "./pages/Accounts";
import { Logs } from "./pages/Logs";
import { Settings } from "./pages/Settings";
import { Badge, Card } from "./components/ui";
import { cn } from "./lib/utils";

const NAV: { key: Page; label: string; icon: typeof LayoutDashboard }[] = [
  { key: "overview", label: "总览", icon: LayoutDashboard },
  { key: "accounts", label: "账号池", icon: Boxes },
  { key: "logs", label: "请求日志", icon: ScrollText },
  { key: "settings", label: "设置", icon: Settings2 },
];

export default function App() {
  const { page, setPage, refresh, error, clearError, toast, overview } =
    useAppStore();

  useEffect(() => {
    void refresh();
    const t = window.setInterval(() => void refresh(), 8000);
    return () => window.clearInterval(t);
  }, [refresh]);

  return (
    <div className="flex h-full gap-4 p-4">
      {/* 侧栏 */}
      <aside className="glass-strong flex w-56 shrink-0 flex-col p-3">
        <div className="flex items-center gap-2.5 px-2 py-2">
          <span className="grid h-9 w-9 place-items-center rounded-xl bg-[var(--accent)] text-white shadow-[0_6px_18px_rgba(79,70,229,0.35)]">
            <Terminal size={18} />
          </span>
          <div className="leading-tight">
            <div className="text-sm font-semibold">WebModelApi</div>
            <div className="text-[11px] text-[var(--ink-soft)]">
              v{overview?.version ?? "…"}
            </div>
          </div>
        </div>

        <nav className="mt-4 flex flex-col gap-1">
          {NAV.map(({ key, label, icon: Icon }) => (
            <button
              key={key}
              onClick={() => setPage(key)}
              className={cn(
                "flex items-center gap-2.5 rounded-xl px-3 py-2.5 text-sm transition",
                page === key
                  ? "bg-[var(--accent)] text-white shadow-[0_6px_16px_rgba(79,70,229,0.3)]"
                  : "text-[var(--ink-soft)] hover:bg-[var(--accent-soft)] hover:text-[var(--ink)]",
              )}
            >
              <Icon size={16} />
              {label}
            </button>
          ))}
        </nav>

        <div className="mt-auto space-y-2 px-2 pb-1">
          <div className="flex items-center gap-2 text-xs text-[var(--ink-soft)]">
            <Activity size={13} className="text-emerald-500" />
            {overview ? overview.bind : "连接中…"}
          </div>
          <div className="flex flex-wrap gap-1.5">
            <Badge tone="active">
              {overview?.accounts_active ?? 0} 可用
            </Badge>
            <Badge tone="neutral">{overview?.logs_total ?? 0} 日志</Badge>
          </div>
        </div>
      </aside>

      {/* 主区 */}
      <main className="soft-scroll min-w-0 flex-1 overflow-y-auto pr-1">
        <AnimatePresence mode="wait">
          <motion.div
            key={page}
            initial={{ opacity: 0, y: 10 }}
            animate={{ opacity: 1, y: 0 }}
            exit={{ opacity: 0, y: -8 }}
            transition={{ duration: 0.2 }}
          >
            {page === "overview" && <Overview />}
            {page === "accounts" && <Accounts />}
            {page === "logs" && <Logs />}
            {page === "settings" && <Settings />}
          </motion.div>
        </AnimatePresence>
      </main>

      {/* 错误 / 提示 */}
      <AnimatePresence>
        {error && (
          <motion.div
            initial={{ opacity: 0, y: 20 }}
            animate={{ opacity: 1, y: 0 }}
            exit={{ opacity: 0, y: 20 }}
            className="fixed right-5 bottom-5 z-50"
            onClick={clearError}
          >
            <Card className="max-w-md cursor-pointer !border-red-500/40">
              <div className="text-sm font-medium text-red-500">请求失败</div>
              <div className="mt-1 text-xs text-[var(--ink-soft)]">{error}</div>
            </Card>
          </motion.div>
        )}
        {toast && (
          <motion.div
            initial={{ opacity: 0, y: 20 }}
            animate={{ opacity: 1, y: 0 }}
            exit={{ opacity: 0, y: 20 }}
            className="fixed right-5 bottom-5 z-50"
          >
            <Card className="max-w-sm">
              <div className="text-sm">{toast}</div>
            </Card>
          </motion.div>
        )}
      </AnimatePresence>
    </div>
  );
}
