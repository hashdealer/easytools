import { useEffect, useState } from "react";
import { EngineStatusLine } from "@/components/EngineStatus";
import { Button } from "@/components/ui/button";
import { client, useEngine, useTheme } from "@/lib/client";
import { t } from "@/lib/i18n";
import { cn } from "@/lib/utils";
import { Converter } from "./sections/Converter";
import { Downloads } from "./sections/Downloads";
import { History } from "./sections/History";
import { Home } from "./sections/Home";
import { Settings } from "./sections/Settings";

const sections = ["home", "downloads", "converter", "history", "settings"] as const;
type Section = (typeof sections)[number];

function parseHash(): { section: Section; params: URLSearchParams } {
  const [path = "", query = ""] = location.hash.replace(/^#\/?/, "").split("?");
  const section = (sections as readonly string[]).includes(path) ? (path as Section) : "home";
  return { section, params: new URLSearchParams(query) };
}

export function App() {
  const [theme, setTheme] = useTheme();
  const engine = useEngine();
  const [route, setRoute] = useState(parseHash);
  const [ackPending, setAckPending] = useState(false);

  useEffect(() => {
    const on = () => setRoute(parseHash());
    window.addEventListener("hashchange", on);
    return () => window.removeEventListener("hashchange", on);
  }, []);
  useEffect(() => {
    document.title = `${t.dashboard.nav[route.section]} — EasyTools`;
  }, [route.section]);
  useEffect(() => {
    setAckPending(engine.status === "ready" && !!engine.hello?.firstRun);
  }, [engine.status, engine.hello]);
  // First action from this page wakes the engine.
  useEffect(() => {
    void client.call("hello").catch(() => {});
  }, []);

  return (
    <div className="flex min-h-screen">
      <nav aria-label={t.common.sections} className="w-52 shrink-0 space-y-1 border-r border-border p-3">
        <h1 className="mb-3 text-lg font-semibold text-primary">{t.dashboard.title}</h1>
        {sections.map((s) => (
          <a
            key={s}
            href={`#/${s}`}
            aria-current={route.section === s ? "page" : undefined}
            className={cn("block rounded-md px-3 py-2 hover:bg-muted", route.section === s && "bg-secondary text-secondary-foreground font-medium")}
          >
            {t.dashboard.nav[s]}
          </a>
        ))}
        <EngineStatusLine status={engine.status} className="pt-4" />
      </nav>
      <main className="min-w-0 flex-1 space-y-4 p-6">
        {ackPending && (
          <div role="note" className="flex flex-wrap items-center justify-between gap-3 rounded-lg border border-primary p-3">
            <p>{t.dashboard.sharedQueue}</p>
            <Button
              size="sm"
              onClick={() => {
                setAckPending(false);
                void client.call("settings.update", { sharedQueueAcknowledged: true });
              }}
            >
              {t.dashboard.sharedQueueOk}
            </Button>
          </div>
        )}
        {route.section === "home" && <Home initialUrl={route.params.get("url") ?? undefined} />}
        {route.section === "downloads" && <Downloads />}
        {route.section === "converter" && <Converter />}
        {route.section === "history" && <History />}
        {route.section === "settings" && <Settings theme={theme} setTheme={setTheme} />}
      </main>
    </div>
  );
}
