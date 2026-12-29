import { type ButtonHTMLAttributes, type ReactNode, useEffect, useRef, useState } from "react";
import { Loader2 } from "lucide-react";

const styles = {
  primary: "bg-primary text-white hover:brightness-110",
  plain: "bg-raised hover:bg-hover",
  ghost: "text-muted hover:bg-raised hover:text-text",
};

export function Button({ look = "plain", busy, big, className = "", children, ...props }: ButtonHTMLAttributes<HTMLButtonElement> & { look?: keyof typeof styles; busy?: boolean; big?: boolean }) {
  return (
    <button
      type="button"
      {...props}
      disabled={props.disabled || busy}
      className={`inline-flex shrink-0 items-center justify-center gap-2 rounded-lg font-medium transition disabled:opacity-50 ${big ? "h-12 px-6 text-base" : "h-9 px-4 text-sm"} ${styles[look]} ${className}`}
    >
      {busy && <Loader2 className="size-4 animate-spin" />}
      {children}
    </button>
  );
}

export function IconButton({ label, children, ...props }: ButtonHTMLAttributes<HTMLButtonElement> & { label: string }) {
  return (
    <button type="button" {...props} aria-label={label} title={label} className="grid size-9 shrink-0 place-items-center rounded-lg text-muted transition hover:bg-raised hover:text-text">
      {children}
    </button>
  );
}

export function Notice({ tone = "warn", children, action }: { tone?: "warn" | "bad" | "info"; children: ReactNode; action?: ReactNode }) {
  const color = { warn: "border-warn/40 bg-warn/10", bad: "border-bad/40 bg-bad/10", info: "border-primary/40 bg-primary/10" }[tone];
  return (
    <div role="status" className={`flex items-center gap-4 rounded-xl border px-4 py-3 ${color}`}>
      <div className="min-w-0 flex-1">{children}</div>
      {action}
    </div>
  );
}

export function Bar({ value, tone = "bg-primary", label }: { value: number | null; tone?: string; label: string }) {
  return (
    <div role="progressbar" aria-label={label} aria-valuenow={value === null ? undefined : Math.round(value * 100)} aria-valuemin={0} aria-valuemax={100} className="h-1.5 overflow-hidden rounded-full bg-raised">
      <div className={`h-full rounded-full transition-[width] duration-300 ${tone} ${value === null ? "w-full animate-pulse opacity-40" : ""}`} style={value === null ? undefined : { width: `${Math.min(1, value) * 100}%` }} />
    </div>
  );
}

export function Thumbnail({ id, duration, dim }: { id: string; duration: string | null; dim?: boolean }) {
  const [missing, setMissing] = useState(false);
  return (
    <div className={`relative h-[54px] w-24 shrink-0 overflow-hidden rounded-md bg-raised ${dim ? "opacity-40" : ""}`}>
      {!missing && <img src={`https://i.ytimg.com/vi/${id}/mqdefault.jpg`} alt="" loading="lazy" draggable={false} onError={() => setMissing(true)} className="size-full object-cover" />}
      {duration && <span className="absolute right-1 bottom-1 rounded bg-black/80 px-1 text-[11px] leading-4 tabular-nums">{duration}</span>}
    </div>
  );
}

export function Dialog({ title, children, onClose }: { title: string; children: ReactNode; onClose: () => void }) {
  const ref = useRef<HTMLDialogElement>(null);
  useEffect(() => {
    ref.current?.showModal();
  }, []);
  return (
    <dialog ref={ref} aria-label={title} onCancel={(e) => { e.preventDefault(); onClose(); }} className="m-auto w-[min(28rem,calc(100vw-2rem))] rounded-2xl border border-line bg-card p-6 text-text backdrop:bg-black/60">
      <h2 className="text-lg font-semibold">{title}</h2>
      {children}
    </dialog>
  );
}
