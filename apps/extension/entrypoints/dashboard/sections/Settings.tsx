import type { Settings as S } from "@easytools/protocol";
import { useEffect, useState } from "react";
import { ErrorText } from "@/components/ErrorText";
import { Button } from "@/components/ui/button";
import { Card } from "@/components/ui/card";
import { Input } from "@/components/ui/input";
import { EngineError, client, useEngine } from "@/lib/client";
import { diagnostics } from "@/lib/diagnostics";
import { t } from "@/lib/i18n";

export function Settings({ theme, setTheme }: { theme: "gold" | "blue"; setTheme: (t: "gold" | "blue") => void }) {
  const engine = useEngine();
  const [s, setS] = useState<S>();
  const [error, setError] = useState<EngineError>();
  const [saved, setSaved] = useState(false);
  const [copied, setCopied] = useState(false);
  const L = t.dashboard.settings;

  useEffect(() => {
    if (engine.status === "ready") void client.call<S>("settings.get").then(setS).catch((e) => setError(e));
  }, [engine.status]);

  const num = (k: keyof S, label: string, min: number, max: number, scale = 1) => (
    <label className="grid grid-cols-[1fr_8rem] items-center gap-3">
      <span>{label}</span>
      <Input
        type="number"
        min={min}
        max={max}
        value={s ? Number(s[k]) / scale : ""}
        onChange={(e) => s && setS({ ...s, [k]: Math.round(Number(e.target.value) * scale) })}
      />
    </label>
  );

  return (
    <section className="max-w-2xl space-y-4">
      <h2 className="text-xl font-semibold">{L.title}</h2>
      <Card className="space-y-2">
        <h3 className="font-medium">{L.theme}</h3>
        <div role="radiogroup" aria-label={L.theme} className="flex gap-2">
          {(["gold", "blue"] as const).map((v) => (
            <Button key={v} role="radio" aria-checked={theme === v} variant={theme === v ? "default" : "outline"} onClick={() => setTheme(v)}>
              {v === "gold" ? L.themeGold : L.themeBlue}
            </Button>
          ))}
        </div>
      </Card>
      {s && (
        <Card className="space-y-3">
          <div>
            <p className="font-medium">{L.folder}</p>
            <p className="break-all font-mono text-xs">{s.downloadDir}</p>
            <p className="text-xs text-muted-foreground">{L.folderLater}</p>
          </div>
          {num("maxDownloads", L.maxDownloads, 1, 10)}
          {num("maxConnectionsPerFile", L.connections, 1, 16)}
          {num("maxRetries", L.retries, 0, 10)}
          {num("speedLimitBps", L.speedLimit, 0, 10_000_000, 1024)}
          <div className="flex items-center gap-3">
            <Button
              onClick={async () => {
                try {
                  setError(undefined);
                  setS(
                    await client.call<S>("settings.update", {
                      maxDownloads: s.maxDownloads,
                      maxConnectionsPerFile: s.maxConnectionsPerFile,
                      maxRetries: s.maxRetries,
                      speedLimitBps: s.speedLimitBps,
                    }),
                  );
                  setSaved(true);
                  setTimeout(() => setSaved(false), 2000);
                } catch (e) {
                  if (e instanceof EngineError) setError(e);
                }
              }}
            >
              {L.save}
            </Button>
            {saved && <span role="status">{L.saved}</span>}
          </div>
        </Card>
      )}
      {error && <ErrorText error={error.body} />}
      <Card className="space-y-2">
        <h3 className="font-medium">{L.diagnostics}</h3>
        {engine.hello && (
          <dl className="grid grid-cols-[auto_1fr] gap-x-3 text-sm">
            <dt className="text-muted-foreground">{L.engine}</dt>
            <dd>
              {engine.hello.engineVersion} · {engine.hello.platform}
            </dd>
            <dt className="text-muted-foreground">{L.components}</dt>
            <dd>
              {engine.hello.components.map((c) => (
                <div key={c.name}>
                  {c.name}: {c.available ? (c.version ?? "✓") : L.notFound}
                </div>
              ))}
            </dd>
          </dl>
        )}
        <Button
          variant="outline"
          onClick={async () => {
            await navigator.clipboard.writeText(await diagnostics(engine));
            setCopied(true);
          }}
        >
          {L.copyDiagnostics}
        </Button>
        {copied && <span role="status" className="ml-2">{L.copied}</span>}
      </Card>
    </section>
  );
}
