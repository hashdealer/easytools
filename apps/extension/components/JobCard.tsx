import type { JobAction, JobSnapshot } from "@easytools/protocol";
import { useState } from "react";
import { ErrorText } from "@/components/ErrorText";
import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
import { Card } from "@/components/ui/card";
import { Progress } from "@/components/ui/progress";
import { EngineError, JOBS_RELOAD, client } from "@/lib/client";
import * as f from "@/lib/format";
import { t } from "@/lib/i18n";

const opFor: Record<JobAction, string> = {
  pause: "job.pause",
  resume: "job.resume",
  cancel: "job.cancel",
  retry: "job.retry",
  reveal: "result.reveal",
  remove: "history.clear",
};

export function JobCard({ job, compact = false, showPriority = false }: { job: JobSnapshot; compact?: boolean; showPriority?: boolean }) {
  const [actionError, setActionError] = useState<EngineError>();
  const run = async (op: string, data: unknown) => {
    try {
      setActionError(undefined);
      await client.call(op, data);
      // Hidden records produce no event: ask lists to refresh.
      if (op === "history.clear") window.dispatchEvent(new Event(JOBS_RELOAD));
    } catch (e) {
      if (e instanceof EngineError) setActionError(e);
    }
  };
  const running = ["downloading", "inspecting", "merging", "converting", "verifying"].includes(job.state);
  const tone = job.state === "completed" ? "success" : job.state === "failed" ? "danger" : running ? "default" : "muted";
  const stage = job.stage ? t.stages[job.stage] ?? job.stage : undefined;
  return (
    <Card className="space-y-2">
      <div className="flex items-start justify-between gap-2">
        <div className="min-w-0">
          <p className="truncate font-medium" title={job.fileName}>
            {job.fileName}
          </p>
          <p className="truncate text-xs text-muted-foreground">{job.host}</p>
        </div>
        <Badge tone={tone}>
          {t.states[job.state]}
          {stage && running ? ` · ${stage}` : ""}
        </Badge>
      </div>
      {!job.state.match(/completed|cancelled/) && (
        <Progress value={job.progress} label={`${job.fileName}: ${t.states[job.state]} ${f.percent(job.progress)}`} />
      )}
      <p className="text-xs text-muted-foreground">
        {f.bytes(job.bytesDone)} / {f.size(job.bytesTotal)}
        {job.progress != null && !compact ? ` · ${f.percent(job.progress)}` : ""}
        {running && job.speedBps != null ? ` · ${f.speed(job.speedBps)}` : ""}
        {running && job.etaSec != null ? ` · ${t.dashboard.downloads.eta} ${f.duration(job.etaSec)}` : ""}
        {running && !compact && job.connections ? ` · ${job.connections} ${t.dashboard.downloads.connections}` : ""}
      </p>
      {job.state === "completed" && job.sha256 && !compact && (
        <p className="break-all font-mono text-[11px] text-muted-foreground">
          {t.dashboard.history.sha}: {job.sha256}
        </p>
      )}
      <ErrorText error={job.state === "completed" ? undefined : job.error} />
      {job.pauseUnavailable && !compact && <p className="text-xs text-muted-foreground">{t.pauseUnavailable[job.pauseUnavailable]}</p>}
      <div className="flex flex-wrap gap-2">
        {job.actions
          .filter((a) => !(compact && a === "remove"))
          .map((a) => (
            <Button
              key={a}
              size="sm"
              variant={a === "cancel" ? "destructive" : a === "remove" ? "ghost" : "outline"}
              onClick={() => void run(opFor[a], { jobId: job.jobId })}
            >
              {t.actions[a]}
            </Button>
          ))}
        {showPriority && job.state === "queued" && (
          <>
            <Button size="icon" variant="ghost" aria-label={t.actions.priorityUp} onClick={() => void run("job.priority", { jobId: job.jobId, priority: job.priority + 1 })}>
              <span aria-hidden>↑</span>
            </Button>
            <Button size="icon" variant="ghost" aria-label={t.actions.priorityDown} onClick={() => void run("job.priority", { jobId: job.jobId, priority: job.priority - 1 })}>
              <span aria-hidden>↓</span>
            </Button>
          </>
        )}
      </div>
      {actionError && <ErrorText error={actionError.body} />}
    </Card>
  );
}
