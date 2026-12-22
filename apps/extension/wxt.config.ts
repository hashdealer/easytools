import { readFileSync } from "node:fs";
import { fileURLToPath } from "node:url";
import tailwindcss from "@tailwindcss/vite";
import { defineConfig } from "wxt";

// dev: unpacked builds talking to app.easytools.engine_dev; release: store builds.
const channel = process.env.EASYTOOLS_CHANNEL === "release" ? "release" : "dev";
// Official repository: the setup page builds the one-line install command from it.
const { repo = "" } = JSON.parse(readFileSync(new URL("../../release.config.json", import.meta.url), "utf8"));
if (channel === "release" && !repo) throw new Error("release.config.json: repo is required for release builds");
// Development builds without a repository install from this working tree instead.
const devInstall = channel === "dev" ? `node "${fileURLToPath(new URL("../../scripts/release/local-install.mjs", import.meta.url))}"` : "";
// Public key only: pins the unpacked Chromium extension ID (see keys/dev-extension-id.txt).
const devKey = readFileSync(new URL("./keys/dev-public.b64", import.meta.url), "utf8").trim();

export default defineConfig({
  modules: ["@wxt-dev/module-react"],
  outDir: "dist",
  vite: () => ({
    plugins: [tailwindcss()],
    define: { __EASYTOOLS_CHANNEL__: JSON.stringify(channel), // Dev builds install from the working tree, even when a repository is configured.
      __EASYTOOLS_REPO__: JSON.stringify(channel === "release" ? repo : ""), __EASYTOOLS_DEV_INSTALL__: JSON.stringify(devInstall) },
  }),
  manifest: ({ browser }) => ({
    name: channel === "dev" ? "EasyTools (dev)" : "EasyTools",
    description: "Скачивание и конвертация видео на вашем компьютере через EasyTools Engine.",
    // Minimal set (ТЗ §9). Site access for the player button is requested per site later.
    permissions: ["nativeMessaging", "storage", "contextMenus", "activeTab"],
    // Private windows are disabled in 1.0.
    incognito: "not_allowed",
    action: { default_title: "EasyTools" },
    ...(browser !== "firefox" && channel === "dev" ? { key: devKey } : {}),
    ...(browser === "firefox"
      ? {
          browser_specific_settings: {
            gecko: {
              id: channel === "dev" ? "easytools-dev@easytools.app" : "easytools@easytools.app",
              strict_min_version: "128.0",
            },
          },
        }
      : {}),
  }),
});
