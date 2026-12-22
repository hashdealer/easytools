#!/usr/bin/env node
// Download the third-party tools pinned in tools.json for one platform, verify every
// download against its pinned SHA-256 and lay them out for package.mjs.
//   node scripts/release/fetch-tools.mjs --platform macos-arm64 --out build/tools/macos-arm64
// Downloads are cached in build/tool-cache (by hash), so repeated runs are offline.
import { execFileSync } from "node:child_process";
import { createHash } from "node:crypto";
import {
  chmodSync, copyFileSync, existsSync, mkdirSync, mkdtempSync, readFileSync, readdirSync, renameSync, rmSync, statSync,
  writeFileSync,
} from "node:fs";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { gunzipSync } from "node:zlib";
import { PLATFORMS, TOOLS, args, die, root } from "./common.mjs";

const a = args();
const platform = a.opt("--platform");
if (!PLATFORMS.includes(platform)) die(`--platform must be one of ${PLATFORMS.join(", ")}`);
const out = resolve(a.opt("--out", `build/tools/${platform}`));
const cache = resolve(a.opt("--cache", join(root, "build/tool-cache")));
const exe = platform.startsWith("windows") ? ".exe" : "";
const spec = JSON.parse(readFileSync(join(root, "scripts/release/tools.json"), "utf8"));

const sha256 = (buf) => createHash("sha256").update(buf).digest("hex");

async function download(url, expected) {
  if (!/^https:\/\/github\.com\//.test(url)) die(`only GitHub release assets are allowed: ${url}`);
  const cached = join(cache, expected);
  if (existsSync(cached) && sha256(readFileSync(cached)) === expected) return cached;
  console.log(`download ${url}`);
  const res = await fetch(url, { redirect: "follow" });
  if (!res.ok) die(`${url}: HTTP ${res.status}`);
  const buf = Buffer.from(await res.arrayBuffer());
  const got = sha256(buf);
  if (got !== expected) die(`${url}: SHA-256 mismatch\n  expected ${expected}\n  got      ${got}`);
  mkdirSync(cache, { recursive: true });
  writeFileSync(cached + ".part", buf);
  renameSync(cached + ".part", cached);
  return cached;
}

function findFile(dir, name) {
  for (const e of readdirSync(dir, { withFileTypes: true })) {
    const p = join(dir, e.name);
    if (e.isDirectory()) {
      const f = findFile(p, name);
      if (f) return f;
    } else if (e.name === name) return p;
  }
}

function extract(file, kind, dir) {
  if (kind === "zip") {
    // bsdtar (macOS, Windows) reads zip; GNU tar (Linux) does not.
    if (process.platform === "linux") execFileSync("unzip", ["-q", file, "-d", dir]);
    else execFileSync("tar", ["-xf", file, "-C", dir]);
  } else if (kind === "tar.xz") execFileSync("tar", ["-xJf", file, "-C", dir]);
  else die(`unknown archive kind ${kind}`);
}

rmSync(out, { recursive: true, force: true });
mkdirSync(out, { recursive: true });
const work = mkdtempSync(join(tmpdir(), "easytools-tools-"));
try {
  for (const item of spec.platforms[platform]) {
    const file = await download(item.url, item.sha256);
    const [tool] = item.provides;
    if (item.kind === "raw") {
      copyFileSync(file, join(out, tool + exe));
    } else if (item.kind === "gz") {
      writeFileSync(join(out, tool + exe), gunzipSync(readFileSync(file)));
    } else if (item.kind === "aria2-source-macos") {
      if (process.platform !== "darwin") die("aria2c for macOS must be built on macOS");
      const arch = platform === "macos-arm64" ? "arm64" : "x86_64";
      execFileSync(join(root, "scripts/release/build-aria2-macos.sh"), [file, arch, join(out, "aria2c")], { stdio: "inherit" });
    } else {
      const dir = mkdtempSync(join(work, "x-"));
      extract(file, item.kind, dir);
      for (const t of item.provides) {
        const f = findFile(dir, t + exe);
        if (!f) die(`${item.url}: ${t + exe} not found in the archive`);
        copyFileSync(f, join(out, t + exe));
      }
    }
    for (const t of item.provides) chmodSync(join(out, t + exe), 0o755);
  }
  const missing = TOOLS.filter((t) => !existsSync(join(out, t + exe)));
  if (missing.length) die(`tools.json has no ${missing.join(", ")} for ${platform}`);
  for (const t of TOOLS) console.log(`${t + exe}\t${(statSync(join(out, t + exe)).size / 1048576).toFixed(1)} MiB`);
} finally {
  rmSync(work, { recursive: true, force: true });
}
