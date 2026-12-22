import { cn } from "@/lib/utils";

/** Determinate when `value` is 0..1; otherwise an indeterminate bar with a text label. */
export function Progress({ value, label, className }: { value?: number | null; label: string; className?: string }) {
  const pct = value == null ? undefined : Math.round(Math.min(1, Math.max(0, value)) * 100);
  return (
    <div
      role="progressbar"
      aria-label={label}
      aria-valuemin={0}
      aria-valuemax={100}
      aria-valuenow={pct}
      className={cn("h-2 w-full overflow-hidden rounded-full bg-muted", className)}
    >
      <div className="h-full bg-primary transition-[width]" style={{ width: pct == null ? "100%" : `${pct}%`, opacity: pct == null ? 0.35 : 1 }} />
    </div>
  );
}
