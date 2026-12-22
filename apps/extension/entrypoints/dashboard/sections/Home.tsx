import { useEffect, useRef } from "react";
import { ErrorText } from "@/components/ErrorText";
import { SourceCard } from "@/components/SourceCard";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import { t } from "@/lib/i18n";
import { useLinkFlow } from "@/lib/useLinkFlow";

export function Home({ initialUrl }: { initialUrl?: string }) {
  const flow = useLinkFlow("flow:home");
  const handled = useRef<string>(undefined);
  // Opened from the context menu: the click already was the user's action.
  useEffect(() => {
    if (flow.loaded && initialUrl && handled.current !== initialUrl) {
      handled.current = initialUrl;
      flow.setUrl(initialUrl);
      void flow.inspect(initialUrl);
    }
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [flow.loaded, initialUrl]);

  return (
    <section className="max-w-2xl space-y-4">
      <h2 className="text-xl font-semibold">{t.dashboard.home.title}</h2>
      <form
        className="flex gap-2"
        onSubmit={(e) => {
          e.preventDefault();
          void flow.inspect();
        }}
      >
        <label htmlFor="home-url" className="sr-only">
          {t.popup.linkLabel}
        </label>
        <Input id="home-url" type="url" value={flow.url} placeholder={t.popup.linkPlaceholder} onChange={(e) => flow.setUrl(e.target.value)} />
        <Button type="submit" variant="secondary" disabled={!flow.url || flow.busy === "inspect"}>
          {flow.busy === "inspect" ? t.popup.checking : t.popup.check}
        </Button>
      </form>
      <ErrorText error={flow.error} />
      {flow.source && (
        <div className="space-y-3">
          <SourceCard source={flow.source} />
          <Button size="lg" disabled={flow.busy === "create"} onClick={() => void flow.download()}>
            {t.popup.download}
          </Button>
          {flow.jobId && (
            <p className="text-sm text-success" role="status">
              {t.dashboard.home.created}. <a className="underline" href="#/downloads">{t.dashboard.nav.downloads}</a>
            </p>
          )}
        </div>
      )}
      <div className="space-y-1 border-t border-border pt-4">
        <Button variant="outline" disabled>
          {t.dashboard.home.localFile}
        </Button>
        <p className="text-xs text-muted-foreground">{t.dashboard.home.localFileLater}</p>
      </div>
    </section>
  );
}
