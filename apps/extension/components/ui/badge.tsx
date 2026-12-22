import type * as React from "react";
import { cn } from "@/lib/utils";

export function Badge({ className, tone = "default", ...props }: React.ComponentProps<"span"> & { tone?: "default" | "success" | "danger" | "muted" }) {
  return (
    <span
      className={cn(
        "inline-flex items-center gap-1 rounded-full border px-2 py-0.5 text-xs font-medium",
        tone === "default" && "border-primary text-primary",
        tone === "success" && "border-success text-success",
        tone === "danger" && "border-destructive text-destructive",
        tone === "muted" && "border-border text-muted-foreground",
        className,
      )}
      {...props}
    />
  );
}
