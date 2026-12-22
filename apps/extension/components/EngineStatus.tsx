import { t } from "@/lib/i18n";
import type { EngineStatus as S } from "@/lib/messages";
import { cn } from "@/lib/utils";

const tone: Record<S, string> = {
  idle: "bg-muted-foreground",
  connecting: "bg-primary",
  ready: "bg-success",
  sleeping: "bg-muted-foreground",
  missing: "bg-destructive",
  incompatible: "bg-destructive",
  error: "bg-destructive",
};

/** Status is always spelled out; the dot is decoration only. */
export function EngineStatusLine({ status, className }: { status: S; className?: string }) {
  return (
    <p className={cn("flex items-center gap-2 text-xs text-muted-foreground", className)} role="status" aria-live="polite">
      <span aria-hidden className={cn("size-2 rounded-full", tone[status])} />
      {t.engine[status]}
    </p>
  );
}
