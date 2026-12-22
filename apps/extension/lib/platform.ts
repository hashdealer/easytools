// Browser and OS differences live here; the rest of the code stays browser-neutral.
import { HOST_NAME_DEV, HOST_NAME_RELEASE } from "@easytools/protocol";
import { browser } from "wxt/browser";

export const channel = __EASYTOOLS_CHANNEL__;
export const hostName = channel === "dev" ? HOST_NAME_DEV : HOST_NAME_RELEASE;
export const isFirefox = import.meta.env.BROWSER === "firefox";

type NativePort = ReturnType<typeof browser.runtime.connectNative>;

/** Why a native port closed. Chromium reports through lastError, Firefox through port.error. */
export function disconnectReason(port: NativePort): string | undefined {
  const fx = (port as unknown as { error?: { message?: string } }).error?.message;
  return fx ?? browser.runtime.lastError?.message;
}

/** The host is not registered (or not allowed) for this browser/extension. */
export function isHostMissing(message: string | undefined): boolean {
  if (!message) return false;
  const m = message.toLowerCase();
  return (
    m.includes("native messaging host not found") || // Chromium
    m.includes("no such native application") || // Firefox
    m.includes("access to the specified native messaging host is forbidden")
  );
}

export type OsId = "win" | "mac" | "linux";

export const osLabels: Record<OsId, string> = { win: "Windows", mac: "macOS", linux: "Linux" };

export async function detectOs(): Promise<OsId> {
  const { os } = await browser.runtime.getPlatformInfo();
  return os === "win" ? "win" : os === "mac" ? "mac" : "linux";
}

/** Official repository (release.config.json); empty in development builds. */
export const releaseRepo = __EASYTOOLS_REPO__;

export function installScriptUrl(os: OsId, uninstall = false): string | undefined {
  if (!releaseRepo) return undefined;
  const name = `${uninstall ? "uninstall" : "install"}.${os === "win" ? "ps1" : "sh"}`;
  return `https://github.com/${releaseRepo}/releases/latest/download/${name}`;
}

/**
 * The one command a user runs, ever. The script detects the processor itself.
 * PowerShell 5.1 would decode the script as Latin-1, so the bytes are decoded as UTF-8.
 */
export function installCommand(os: OsId): string | undefined {
  const url = installScriptUrl(os);
  if (!url) return __EASYTOOLS_DEV_INSTALL__ || undefined;
  return os === "win"
    ? `iex ([Text.Encoding]::UTF8.GetString((iwr -useb ${url}).RawContentStream.ToArray()))`
    : `curl -fsSL ${url} | sh`;
}

export function extensionPage(path: "dashboard" | "setup"): string {
  return browser.runtime.getURL(`/${path}.html`);
}

const tabKey = (path: string) => `tab:${path}`;

/** Called by a page on load: remember its tab so it can be focused instead of duplicated. */
export async function registerPageTab(path: "dashboard" | "setup"): Promise<void> {
  const tab = await browser.tabs.getCurrent();
  if (tab?.id != null) await browser.storage.session.set({ [tabKey(path)]: tab.id });
}

/**
 * Open an extension page, focusing the existing tab instead of opening a second one.
 * Tab URLs are hidden without the "tabs" permission, so pages register their own tab id.
 */
export async function openPage(path: "dashboard" | "setup", hash = ""): Promise<void> {
  const url = extensionPage(path) + hash;
  const stored = (await browser.storage.session.get(tabKey(path)))[tabKey(path)] as number | undefined;
  if (stored != null) {
    try {
      const tab = await browser.tabs.update(stored, { active: true, url });
      if (tab?.windowId != null) await browser.windows.update(tab.windowId, { focused: true });
      return;
    } catch {
      // tab was closed
    }
  }
  await browser.tabs.create({ url });
}
