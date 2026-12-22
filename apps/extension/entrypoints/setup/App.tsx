import { useCallback, useEffect, useRef, useState } from "react";
import { Button } from "@/components/ui/button";
import { Card } from "@/components/ui/card";
import { client, useEngine, useTheme } from "@/lib/client";
import { diagnostics } from "@/lib/diagnostics";
import { t } from "@/lib/i18n";
import { type OsId, detectOs, extensionPage, installCommand, installScriptUrl, osLabels, registerPageTab, releaseRepo } from "@/lib/platform";
import { cn } from "@/lib/utils";

const POLL_MS = 2000;
// Long enough for a slow download; a missing host fails instantly and starts nothing.
const POLL_LIMIT_MS = 15 * 60_000;

export function App() {
  useTheme();
  const engine = useEngine();
  const [os, setOs] = useState<OsId | undefined>();
  const [otherOs, setOtherOs] = useState(false);
  const [polling, setPolling] = useState(false);
  const [copied, setCopied] = useState<"command" | "diagnostics" | undefined>();
  const started = useRef(0);
  const S = t.setup;

  useEffect(() => {
    void registerPageTab("setup");
    void detectOs().then(setOs);
  }, []);

  const check = useCallback(() => client.call("hello").catch(() => {}), []);
  const startPolling = useCallback(() => {
    started.current = Date.now();
    setPolling(true);
    void check();
  }, [check]);
  useEffect(() => {
    if (!polling) return;
    const id = setInterval(() => {
      if (Date.now() - started.current > POLL_LIMIT_MS) setPolling(false);
      else void check();
    }, POLL_MS);
    return () => clearInterval(id);
  }, [polling, check]);
  useEffect(() => startPolling(), [startPolling]);

  const ready = engine.status === "ready";
  useEffect(() => {
    if (!ready) return;
    setPolling(false);
    // Connected: continue to EasyTools in this same tab.
    const id = setTimeout(() => location.replace(extensionPage("dashboard") + "#/home"), 1500);
    return () => clearTimeout(id);
  }, [ready]);
  // Coming back from the terminal re-checks at once.
  useEffect(() => {
    const on = () => {
      if (!ready && document.visibilityState === "visible") startPolling();
    };
    window.addEventListener("focus", on);
    document.addEventListener("visibilitychange", on);
    return () => {
      window.removeEventListener("focus", on);
      document.removeEventListener("visibilitychange", on);
    };
  }, [ready, startPolling]);

  const command = os && installCommand(os);
  const copy = async (what: "command" | "diagnostics", text: string) => {
    await navigator.clipboard.writeText(text);
    setCopied(what);
    if (what === "command") startPolling();
  };

  if (ready) {
    return (
      <main className="mx-auto max-w-xl space-y-4 p-8">
        <h1 className="text-2xl font-semibold text-primary">{S.title}</h1>
        <Card className="space-y-3">
          <p className="flex items-center gap-2 font-medium text-success" role="status">
            <span aria-hidden className="size-2.5 rounded-full bg-success" />
            {S.connected}
          </p>
          <p className="text-sm text-muted-foreground">{S.opening}</p>
          <Button onClick={() => location.replace(extensionPage("dashboard") + "#/home")}>{S.openDashboard}</Button>
        </Card>
      </main>
    );
  }

  const problem =
    engine.status === "incompatible" ? S.incompatible : engine.status === "error" ? S.broken : undefined;

  return (
    <main className="mx-auto max-w-xl space-y-5 p-8">
      <header className="space-y-2">
        <h1 className="text-2xl font-semibold text-primary">{S.title}</h1>
        <p>{S.lead}</p>
      </header>
      {problem && (
        <p role="alert" className="rounded-md border border-destructive/50 p-3 text-sm">
          {problem}
        </p>
      )}

      <Card className="space-y-5">
        <Step n={1} title={S.step1}>
          {command ? (
            <>
              <code
                className="block select-all break-all rounded-md border border-border bg-background p-3 font-mono text-xs"
                aria-label={S.step1}
              >
                {command}
              </code>
              <Button size="lg" className="w-full" onClick={() => void copy("command", command)}>
                {copied === "command" ? `✓ ${S.copied}` : S.copy}
              </Button>
            </>
          ) : null}
          {command && !releaseRepo && <p className="text-xs text-muted-foreground">{S.devBuild}</p>}
        </Step>

        <Step n={2} title={os ? S.step2[os] : ""} />

        <Step n={3} title={S.step3}>
          <p className="flex items-center gap-2 text-sm" role="status" aria-live="polite">
            <span aria-hidden className={cn("size-2.5 rounded-full bg-primary", polling && "animate-pulse")} />
            {polling ? S.waiting : S.paused}
          </p>
        </Step>
      </Card>

      {releaseRepo && <p className="text-xs text-muted-foreground">{S.safety}</p>}
      <div className="flex flex-wrap items-center gap-x-4 gap-y-2 text-sm">
        {os && installScriptUrl(os) && (
          <a className="text-primary underline-offset-4 hover:underline" href={installScriptUrl(os)} target="_blank" rel="noreferrer">
            {S.viewScript}
          </a>
        )}
        <Button variant="link" className="h-auto px-0" aria-expanded={otherOs} onClick={() => setOtherOs((v) => !v)}>
          {S.otherOs}
        </Button>
        {!polling && (
          <Button variant="link" className="h-auto px-0" onClick={startPolling}>
            {S.checkNow}
          </Button>
        )}
        {problem && (
          <Button variant="link" className="h-auto px-0" onClick={async () => void copy("diagnostics", await diagnostics(engine))}>
            {copied === "diagnostics" ? S.diagnosticsCopied : S.copyDiagnostics}
          </Button>
        )}
      </div>
      {otherOs && (
        <div role="group" aria-label={S.otherOs} className="flex gap-2">
          {(Object.keys(osLabels) as OsId[]).map((k) => (
            <Button key={k} size="sm" variant={k === os ? "default" : "outline"} aria-pressed={k === os} onClick={() => setOs(k)}>
              {osLabels[k]}
            </Button>
          ))}
        </div>
      )}
    </main>
  );
}

function Step({ n, title, children }: { n: number; title: string; children?: React.ReactNode }) {
  return (
    <section className="flex gap-3">
      <span
        aria-hidden
        className="flex size-7 shrink-0 items-center justify-center rounded-full border border-primary text-sm font-semibold text-primary"
      >
        {n}
      </span>
      <div className="min-w-0 flex-1 space-y-2 pt-0.5">
        <h2 className="font-medium">
          <span className="sr-only">{t.setup.stepLabel(n)}</span>
          {title}
        </h2>
        {children}
      </div>
    </section>
  );
}
