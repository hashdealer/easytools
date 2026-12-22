import type { SourceInfo } from "@easytools/protocol";
import { Card } from "@/components/ui/card";
import * as f from "@/lib/format";
import { t } from "@/lib/i18n";

export function SourceCard({ source }: { source: SourceInfo }) {
  const rows: [string, string][] = [
    [t.source.host, source.host],
    [t.source.size, f.size(source.sizeBytes, source.sizeEstimated)],
    [t.source.format, `${t.source.original}${source.fileName.includes(".") ? ` (.${source.fileName.split(".").pop()})` : ""}`],
    [t.source.downloader, source.downloader === "aria2c" ? t.source.aria2c : t.source.native],
  ];
  if (source.durationSec != null) rows.push([t.source.duration, f.duration(source.durationSec)]);
  return (
    <Card className="space-y-2">
      <p className="break-words font-medium" title={source.title}>
        {source.title}
      </p>
      <dl className="grid grid-cols-[auto_1fr] gap-x-3 gap-y-1 text-xs">
        {rows.map(([k, v]) => (
          <div key={k} className="contents">
            <dt className="text-muted-foreground">{k}</dt>
            <dd className="break-words">{v}</dd>
          </div>
        ))}
      </dl>
    </Card>
  );
}
