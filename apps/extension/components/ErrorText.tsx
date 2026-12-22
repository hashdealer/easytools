import type { ErrorBody } from "@easytools/protocol";
import { t } from "@/lib/i18n";

export function ErrorText({ error }: { error?: ErrorBody }) {
  if (!error) return null;
  const wait = error.retryAfterMs ? ` (${Math.ceil(error.retryAfterMs / 1000)} с)` : "";
  return (
    <p role="alert" className="text-sm text-destructive">
      {t.errors[error.code] ?? error.message}
      {wait}
    </p>
  );
}
