import { useEffect } from "react";
import { motion } from "motion/react";
import { Activity, Boxes, Cpu, Server, Waves } from "lucide-react";
import { useAppStore } from "../store/useAppStore";
import { Badge, Card, CardTitle } from "../components/ui";

function Stat({
  icon,
  label,
  value,
  hint,
}: {
  icon: React.ReactNode;
  label: string;
  value: string;
  hint?: string;
}) {
  return (
    <motion.div
      initial={{ opacity: 0, y: 12 }}
      animate={{ opacity: 1, y: 0 }}
      transition={{ duration: 0.28 }}
    >
      <Card className="h-full">
        <div className="flex items-start justify-between">
          <CardTitle>{label}</CardTitle>
          <span className="rounded-lg bg-[var(--accent-soft)] p-2 text-[var(--accent)]">
            {icon}
          </span>
        </div>
        <div className="mt-3 text-3xl font-semibold tabular-nums">{value}</div>
        {hint && (
          <div className="mt-1 truncate text-xs text-[var(--ink-soft)]">{hint}</div>
        )}
      </Card>
    </motion.div>
  );
}

export function Overview() {
  const overview = useAppStore((s) => s.overview);
  const refresh = useAppStore((s) => s.refresh);

  useEffect(() => {
    if (!overview) void refresh();
  }, [overview, refresh]);

  if (!overview) {
    return (
      <Card>
        <div className="py-16 text-center text-sm text-[var(--ink-soft)]">
          正在读取服务状态…
        </div>
      </Card>
    );
  }

  const endpoint = `http://${overview.bind}/v1/chat/completions`;

  return (
    <div className="space-y-4">
      <div className="grid gap-4 sm:grid-cols-2 xl:grid-cols-4">
        <Stat
          icon={<Boxes size={18} />}
          label="可用账号"
          value={`${overview.accounts_active} / ${overview.accounts_total}`}
          hint="参与轮询的账号数"
        />
        <Stat
          icon={<Activity size={18} />}
          label="请求日志"
          value={String(overview.logs_total)}
          hint="累计记录条数"
        />
        <Stat
          icon={<Cpu size={18} />}
          label="暴露模型"
          value={String(overview.models.length)}
          hint={overview.models.join(", ")}
        />
        <Stat
          icon={<Server size={18} />}
          label="版本"
          value={overview.version}
          hint={overview.upstream}
        />
      </div>

      <Card>
        <CardTitle>接入地址</CardTitle>
        <div className="mt-3 space-y-2">
          <div className="flex items-center gap-2">
            <Badge tone="neutral">base_url</Badge>
            <code className="mono text-sm">{`http://${overview.bind}`}</code>
          </div>
          <div className="flex items-center gap-2">
            <Badge tone="neutral">endpoint</Badge>
            <code className="mono break-all text-sm">{endpoint}</code>
          </div>
          <div className="flex items-center gap-2">
            <Badge tone="neutral">models</Badge>
            <div className="flex flex-wrap gap-1.5">
              {overview.models.map((m) => (
                <Badge key={m} tone="active">
                  {m}
                </Badge>
              ))}
            </div>
          </div>
          {overview.proxy && (
            <div className="flex items-center gap-2">
              <Badge tone="neutral">proxy</Badge>
              <code className="mono text-sm">{overview.proxy}</code>
            </div>
          )}
          <div className="flex items-center gap-2">
            <Badge tone="neutral">device</Badge>
            <code className="mono text-xs text-[var(--ink-soft)]">
              {overview.device_id}
            </code>
          </div>
        </div>

        <div className="mt-4 rounded-xl border border-[var(--glass-border)] bg-black/5 p-3 dark:bg-black/30">
          <div className="mb-1.5 text-xs font-medium text-[var(--ink-soft)]">
            示例请求
          </div>
          <pre className="mono soft-scroll overflow-x-auto text-xs leading-relaxed">
{`curl ${endpoint} \\
  -H "Authorization: Bearer <token>" \\
  -H "Content-Type: application/json" \\
  -d '{"model":"auto","stream":true,
       "messages":[{"role":"user","content":"hello"}]}'`}
          </pre>
        </div>
      </Card>

      <Card>
        <div className="flex items-center gap-2 text-sm text-[var(--ink-soft)]">
          <Waves size={16} />
          数据面与控制面同进程运行；关掉窗口即停止服务。
        </div>
      </Card>
    </div>
  );
}
