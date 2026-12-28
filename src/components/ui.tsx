import type { ButtonHTMLAttributes, InputHTMLAttributes, ReactNode, TextareaHTMLAttributes } from "react";
import { cn } from "../lib/utils";

/* ---------------- Button ---------------- */

type Variant = "primary" | "ghost" | "danger" | "outline";

export function Button({
  variant = "primary",
  className,
  ...props
}: ButtonHTMLAttributes<HTMLButtonElement> & { variant?: Variant }) {
  const base =
    "inline-flex items-center justify-center gap-1.5 rounded-xl px-3.5 py-2 text-sm font-medium " +
    "transition-all duration-150 active:scale-[0.98] disabled:opacity-50 disabled:pointer-events-none " +
    "focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-[var(--accent)]";
  const styles: Record<Variant, string> = {
    primary:
      "bg-[var(--accent)] text-white shadow-[0_6px_18px_rgba(79,70,229,0.32)] hover:brightness-110",
    ghost:
      "bg-transparent text-[var(--ink-soft)] hover:bg-[var(--accent-soft)] hover:text-[var(--ink)]",
    outline:
      "border border-[var(--glass-border)] bg-[var(--glass-bg)] text-[var(--ink)] hover:bg-[var(--glass-bg-strong)]",
    danger:
      "bg-[var(--bad)] text-white shadow-[0_6px_18px_rgba(220,38,38,0.28)] hover:brightness-110",
  };
  return <button className={cn(base, styles[variant], className)} {...props} />;
}

/* ---------------- Card ---------------- */

export function Card({
  className,
  children,
}: {
  className?: string;
  children: ReactNode;
}) {
  return (
    <div className={cn("glass p-5", className)}>{children}</div>
  );
}

export function CardTitle({
  children,
  className,
}: {
  children: ReactNode;
  className?: string;
}) {
  return (
    <h3
      className={cn(
        "text-sm font-semibold uppercase tracking-wider text-[var(--ink-soft)]",
        className,
      )}
    >
      {children}
    </h3>
  );
}

/* ---------------- Input / Textarea ---------------- */

const fieldClass =
  "w-full rounded-xl border border-[var(--glass-border)] bg-[var(--glass-bg)] " +
  "px-3.5 py-2.5 text-sm text-[var(--ink)] placeholder:text-[var(--ink-soft)] " +
  "focus:outline-2 focus:outline-[var(--accent)] focus:outline-offset-1 " +
  "backdrop-blur-md transition";

export function Input({ className, ...props }: InputHTMLAttributes<HTMLInputElement>) {
  return <input className={cn(fieldClass, className)} {...props} />;
}

export function Textarea({
  className,
  ...props
}: TextareaHTMLAttributes<HTMLTextAreaElement>) {
  return (
    <textarea
      className={cn(fieldClass, "min-h-40 resize-y mono text-xs leading-relaxed", className)}
      {...props}
    />
  );
}

/* ---------------- Badge ---------------- */

const toneMap: Record<string, string> = {
  active: "bg-emerald-500/15 text-emerald-600 dark:text-emerald-400",
  cooldown: "bg-amber-500/15 text-amber-600 dark:text-amber-400",
  error: "bg-red-500/15 text-red-600 dark:text-red-400",
  neutral: "bg-slate-500/15 text-[var(--ink-soft)]",
};

export function Badge({
  tone = "neutral",
  children,
}: {
  tone?: keyof typeof toneMap | string;
  children: ReactNode;
}) {
  return (
    <span
      className={cn(
        "inline-flex items-center rounded-full px-2.5 py-0.5 text-xs font-medium",
        toneMap[tone] ?? toneMap.neutral,
      )}
    >
      {children}
    </span>
  );
}

/* ---------------- Table ---------------- */

export function Table({
  children,
  className,
}: {
  children: ReactNode;
  className?: string;
}) {
  return (
    <div className={cn("soft-scroll overflow-auto rounded-xl", className)}>
      <table className="w-full border-collapse text-sm">{children}</table>
    </div>
  );
}

export function Th({
  children,
  className,
}: {
  children: ReactNode;
  className?: string;
}) {
  return (
    <th
      className={cn(
        "sticky top-0 z-10 whitespace-nowrap bg-[var(--glass-head)] px-3 py-2.5 " +
          "text-left text-xs font-semibold uppercase tracking-wide text-[var(--ink-soft)] " +
          "backdrop-blur-md shadow-[0_1px_0_0_var(--glass-border)]",
        className,
      )}
    >
      {children}
    </th>
  );
}

export function Td({
  children,
  className,
  title,
}: {
  children: ReactNode;
  className?: string;
  title?: string;
}) {
  return (
    <td title={title} className={cn("px-3 py-2.5 align-middle text-[var(--ink)]", className)}>
      {children}
    </td>
  );
}
