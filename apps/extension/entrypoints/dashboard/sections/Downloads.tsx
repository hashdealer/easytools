import { ErrorText } from "@/components/ErrorText";
import { JobCard } from "@/components/JobCard";
import { useJobs } from "@/lib/client";
import { t } from "@/lib/i18n";

export function Downloads() {
  const { jobs, error } = useJobs("active");
  return (
    <section className="max-w-3xl space-y-3">
      <h2 className="text-xl font-semibold">{t.dashboard.downloads.title}</h2>
      <ErrorText error={error} />
      {jobs.length === 0 && !error && <p className="text-muted-foreground">{t.dashboard.downloads.empty}</p>}
      <ul className="space-y-2">
        {jobs.map((j) => (
          <li key={j.jobId}>
            <JobCard job={j} showPriority />
          </li>
        ))}
      </ul>
    </section>
  );
}
