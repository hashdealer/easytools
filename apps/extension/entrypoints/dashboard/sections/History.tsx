import type { JobState } from "@easytools/protocol";
import { useState } from "react";
import { ErrorText } from "@/components/ErrorText";
import { JobCard } from "@/components/JobCard";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import { client, useJobs } from "@/lib/client";
import { t } from "@/lib/i18n";

const filters: (JobState | "all")[] = ["all", "completed", "failed", "cancelled"];

export function History() {
  const [query, setQuery] = useState("");
  const [filter, setFilter] = useState<(typeof filters)[number]>("all");
  const { jobs, error, reload, more, hasMore } = useJobs("history", query);
  const shown = jobs.filter((j) => j.state !== "queued" && (filter === "all" || j.state === filter));
  return (
    <section className="max-w-3xl space-y-3">
      <h2 className="text-xl font-semibold">{t.dashboard.history.title}</h2>
      <div className="flex flex-wrap items-center gap-2">
        <label htmlFor="hq" className="sr-only">
          {t.dashboard.history.search}
        </label>
        <Input id="hq" className="max-w-sm" placeholder={t.dashboard.history.search} value={query} onChange={(e) => setQuery(e.target.value)} />
        <div role="group" aria-label={t.common.filter} className="flex gap-1">
          {filters.map((f) => (
            <Button key={f} size="sm" variant={filter === f ? "secondary" : "ghost"} aria-pressed={filter === f} onClick={() => setFilter(f)}>
              {f === "all" ? t.dashboard.history.filterAll : t.states[f]}
            </Button>
          ))}
        </div>
        <Button
          size="sm"
          variant="destructive"
          className="ml-auto"
          title={t.dashboard.history.clearNote}
          onClick={async () => {
            await client.call("history.clear", {});
            await reload();
          }}
        >
          {t.dashboard.history.clearAll}
        </Button>
      </div>
      <p className="text-xs text-muted-foreground">{t.dashboard.history.clearNote}</p>
      <ErrorText error={error} />
      {shown.length === 0 && !error && <p className="text-muted-foreground">{t.dashboard.history.empty}</p>}
      <ul className="space-y-2">
        {shown.map((j) => (
          <li key={j.jobId}>
            <JobCard job={j} />
          </li>
        ))}
      </ul>
      {hasMore && (
        <Button variant="outline" onClick={() => void more()}>
          {t.common.more}
        </Button>
      )}
    </section>
  );
}
