// Shared by the release scripts. Node built-ins only.
import { createHash } from "node:crypto";
import { createReadStream, existsSync, readFileSync } from "node:fs";
import { dirname, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";

export const root = resolve(dirname(fileURLToPath(import.meta.url)), "../..");
export const PUBKEY_PATH = join(root, "installers/keys/release.pub.pem");
export const SCRIPTS = ["install.sh", "install.ps1", "uninstall.sh", "uninstall.ps1"];
export const PLATFORMS = ["windows-x64", "windows-arm64", "macos-arm64", "macos-x64", "linux-x64", "linux-arm64"];
export const TOOLS = ["aria2c", "yt-dlp", "ffmpeg", "ffprobe", "deno"];
export const VERSION_RE = /^[0-9]+\.[0-9]+\.[0-9]+([-+][0-9A-Za-z.-]+)?$/;

export function args() {
  const a = process.argv.slice(2);
  return {
    flag: (n) => a.includes(n),
    opt: (n, d) => (a.includes(n) ? a[a.indexOf(n) + 1] : d),
    all: (n) => a.flatMap((x, i) => (x === n ? [a[i + 1]] : [])),
  };
}

export function die(msg) {
  console.error(`error: ${msg}`);
  process.exit(1);
}

export function releaseConfig() {
  const cfg = JSON.parse(readFileSync(join(root, "release.config.json"), "utf8"));
  if (cfg.repo && !/^[A-Za-z0-9-]+\/[A-Za-z0-9._-]+$/.test(cfg.repo)) die(`release.config.json: bad repo "${cfg.repo}"`);
  const publicKey = existsSync(PUBKEY_PATH) ? readFileSync(PUBKEY_PATH, "utf8").trim() : "";
  return { repo: cfg.repo || "", publicKey };
}

export function sha256File(path) {
  return new Promise((ok, fail) => {
    const h = createHash("sha256");
    createReadStream(path)
      .on("data", (d) => h.update(d))
      .on("end", () => ok(h.digest("hex")))
      .on("error", fail);
  });
}
