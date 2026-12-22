import { useEffect, useState } from "react";
import { browser } from "wxt/browser";
import { EngineStatusLine } from "@/components/EngineStatus";
import { ErrorText } from "@/components/ErrorText";
import { JobCard } from "@/components/JobCard";
import { SourceCard } from "@/components/SourceCard";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import { client, useEngine, useJobs, useTheme } from "@/lib/client";
import { t } from "@/lib/i18n";
import { openPage } from "@/lib/platform";
import { useLinkFlow } from "@/lib/useLinkFlow";

export function App() {
  useTheme();
  const engine = useEngine();
  const flow = useLinkFlow("flow:popup");
  const { jobs } = useJobs("active");
  const [tabUrl, setTabUrl] = useState<string>();

  // activeTab: the current tab URL is readable because the user opened the popup.
  useEffect(() => {
    void browser.tabs.query({ active: true, currentWindow: true }).then(([tab]) => {
      if (tab?.url && /^https?:/i.test(tab.url)) setTabUrl(tab.url);
    });
  }, []);
  useEffect(() => {
    if (flow.loaded && !flow.url && tabUrl) flow.setUrl(tabUrl);
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [flow.loaded, tabUrl]);

  const current = jobs.find((j) => j.jobId === flow.jobId) ?? jobs[0];

  return (
    <main className="w-[390px] space-y-3 p-3">
      <header className="flex items-center justify-between">
        <h1 className="text-base font-semibold text-primary">{t.app.name}</h1>
        <EngineStatusLine status={engine.status} />
      </header>
      {engine.status === "missing" && (
        <Button className="w-full" onClick={() => void openPage("setup")}>
          {t.setup.install}
        </Button>
      )}
      <form
        className="space-y-2"
        onSubmit={(e) => {
          e.preventDefault();
          void flow.inspect();
        }}
      >
        <label htmlFor="url" className="text-xs text-muted-foreground">
          {t.popup.linkLabel}
        </label>
        <div className="flex gap-2">
          <Input id="url" type="url" value={flow.url} placeholder={t.popup.linkPlaceholder} onChange={(e) => flow.setUrl(e.target.value)} />
          <Button type="submit" variant="secondary" disabled={!flow.url || flow.busy === "inspect"}>
            {flow.busy === "inspect" ? t.popup.checking : t.popup.check}
          </Button>
        </div>
      </form>
      <ErrorText error={flow.error} />
      {flow.source && (
        <>
          <SourceCard source={flow.source} />
          {flow.source.kind === "direct" ? (
            <p className="text-xs text-muted-foreground">{t.popup.directFile}</p>
          ) : (
            <p className="text-xs text-muted-foreground">{t.popup.pageLater}</p>
          )}
          <Button className="w-full" size="lg" disabled={flow.busy === "create"} onClick={() => void flow.download()}>
            {t.popup.download}
          </Button>
        </>
      )}
      <section aria-label={t.popup.activeJob} className="space-y-2 border-t border-border pt-3">
        {current ? <JobCard job={current} compact /> : <p className="text-xs text-muted-foreground">{t.popup.noActiveJob}</p>}
        <Button variant="link" className="px-0" onClick={() => client.openDashboard("#/downloads")}>
          {t.popup.allDownloads}
        </Button>
      </section>
    </main>
  );
}
