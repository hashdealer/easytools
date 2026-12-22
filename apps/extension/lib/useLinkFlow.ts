import type { ErrorBody, JobCreateResponse, SourceInfo } from "@easytools/protocol";
import { useCallback, useEffect, useState } from "react";
import { browser } from "wxt/browser";
import { EngineError, client } from "./client";

type Saved = { url: string; source?: SourceInfo; requestKey?: string; jobId?: string };

/**
 * Link → inspect → download. State is persisted so closing the popup keeps the choice
 * and the job. The request key is fixed per inspected source: pressing "Download" again
 * (even after the port broke) returns the same job.
 */
export function useLinkFlow(storageKey: string) {
  const [s, setS] = useState<Saved>({ url: "" });
  const [loaded, setLoaded] = useState(false);
  const [busy, setBusy] = useState<"inspect" | "create" | undefined>();
  const [error, setError] = useState<ErrorBody>();

  useEffect(() => {
    void browser.storage.local.get(storageKey).then((r) => {
      if (r[storageKey]) setS(r[storageKey] as Saved);
      setLoaded(true);
    });
  }, [storageKey]);

  const save = useCallback(
    (next: Saved) => {
      setS(next);
      void browser.storage.local.set({ [storageKey]: next });
    },
    [storageKey],
  );

  const setUrl = (url: string) => save({ ...s, url, source: s.url === url ? s.source : undefined, requestKey: s.url === url ? s.requestKey : undefined });

  const inspect = async (url = s.url) => {
    if (!url.trim()) return;
    setBusy("inspect");
    setError(undefined);
    try {
      const source = await client.call<SourceInfo>("source.inspect", { url: url.trim() });
      save({ url, source, requestKey: crypto.randomUUID(), jobId: s.jobId });
    } catch (e) {
      save({ url, jobId: s.jobId });
      if (e instanceof EngineError) setError(e.body);
    } finally {
      setBusy(undefined);
    }
  };

  const download = async () => {
    if (!s.source || !s.requestKey) return;
    setBusy("create");
    setError(undefined);
    try {
      const r = await client.call<JobCreateResponse>("job.create", { requestKey: s.requestKey, sourceId: s.source.sourceId, preset: "original" });
      save({ ...s, jobId: r.jobId });
    } catch (e) {
      if (e instanceof EngineError) setError(e.body);
    } finally {
      setBusy(undefined);
    }
  };

  return { ...s, loaded, busy, error, setUrl, inspect, download, save };
}
