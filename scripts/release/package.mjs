#!/usr/bin/env node
// Build one platform package: engine, host and all bundled tools in one archive.
//   node scripts/release/package.mjs --platform macos-arm64 --version 0.1.0 \
//     --bin target/release --tools build/tools/macos-arm64 --out dist/release
// Layout inside the archive (no top-level folder):
//   easytools-engine[.exe] easytools-host[.exe] tools/<tool>[.exe] VERSION LICENSE THIRD_PARTY_NOTICES.md
import { execFileSync } from "node:child_process";
import { chmodSync, copyFileSync, existsSync, mkdirSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { PLATFORMS, TOOLS, VERSION_RE, args, die, root } from "./common.mjs";

const a = args();
const platform = a.opt("--platform");
const version = a.opt("--version");
const bin = resolve(a.opt("--bin", "target/release"));
const toolsDir = a.opt("--tools") && resolve(a.opt("--tools"));
const out = resolve(a.opt("--out", "dist/release"));
if (!PLATFORMS.includes(platform)) die(`--platform must be one of ${PLATFORMS.join(", ")}`);
if (!VERSION_RE.test(version ?? "")) die("--version X.Y.Z is required");
const win = platform.startsWith("windows");
const exe = win ? ".exe" : "";

const stage = mkdtempSync(join(tmpdir(), "easytools-pkg-"));
try {
  for (const b of ["easytools-engine", "easytools-host"]) {
    const src = join(bin, b + exe);
    if (!existsSync(src)) die(`missing ${src}`);
    copyFileSync(src, join(stage, b + exe));
    chmodSync(join(stage, b + exe), 0o755);
  }
  mkdirSync(join(stage, "tools"));
  const missing = [];
  for (const t of TOOLS) {
    const src = toolsDir && join(toolsDir, t + exe);
    if (!src || !existsSync(src)) {
      missing.push(t);
      continue;
    }
    copyFileSync(src, join(stage, "tools", t + exe));
    chmodSync(join(stage, "tools", t + exe), 0o755);
  }
  // A release must be complete: users never install tools themselves.
  if (missing.length && !a.flag("--allow-missing-tools")) die(`tools missing: ${missing.join(", ")}`);
  if (missing.length) console.warn(`warning: package without ${missing.join(", ")} (test package)`);
  writeFileSync(join(stage, "VERSION"), version + "\n");
  for (const f of ["LICENSE", "THIRD_PARTY_NOTICES.md"]) copyFileSync(join(root, f), join(stage, f));

  mkdirSync(out, { recursive: true });
  const name = `easytools-${version}-${platform}.${win ? "zip" : "tar.gz"}`;
  rmSync(join(out, name), { force: true });
  // bsdtar (macOS, Windows 10+) writes zip; GNU tar only writes tar.gz.
  const tarArgs = win ? ["--format", "zip", "-cf", join(out, name)] : ["-czf", join(out, name)];
  execFileSync("tar", [...tarArgs, "-C", stage, "."], { stdio: "inherit" });
  console.log(join(out, name));
} finally {
  rmSync(stage, { recursive: true, force: true });
}
