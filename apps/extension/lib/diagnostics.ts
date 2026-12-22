import { browser } from "wxt/browser";
import type { useEngine } from "./client";
import { channel, hostName } from "./platform";

/**
 * Anonymised diagnostics, built only when the user presses the button: no URLs, no
 * paths, no user names — versions, platform and the last connection error only.
 */
export async function diagnostics(engine: ReturnType<typeof useEngine>): Promise<string> {
  const info = await browser.runtime.getPlatformInfo();
  const scrub = (s?: string) => s?.replace(/[A-Za-z]:\\[^\s"]*|\/(Users|home)\/[^\s"]*/g, "<path>").slice(0, 300);
  return JSON.stringify(
    {
      extension: browser.runtime.getManifest().version,
      channel,
      host: hostName,
      browser: navigator.userAgent.replace(/\([^)]*\)/, "(…)"),
      os: info.os,
      arch: info.arch,
      engineStatus: engine.status,
      engineVersion: engine.hello?.engineVersion,
      enginePlatform: engine.hello?.platform,
      components: engine.hello?.components.map((c) => `${c.name}:${c.available ? "ok" : "missing"}`),
      lastError: scrub(engine.detail),
    },
    null,
    2,
  );
}
