#!/usr/bin/env node
// Development stand-in for the one-line install command, until releases are published:
// packages the binaries built in this working tree, signs them with a throwaway key and
// runs the real installer (installers/install.sh or install.ps1) against them.
//   cargo build -p easytools-engine -p easytools-host && node scripts/release/local-install.mjs
import { execFileSync, spawnSync } from "node:child_process";
import { generateKeyPairSync } from "node:crypto";
import { copyFileSync, existsSync, mkdirSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { delimiter, join } from "node:path";
import { pathToFileURL } from "node:url";
import { TOOLS, args, die, root } from "./common.mjs";

const a = args();
const profile = a.flag("--release") ? "release" : "debug";
const win = process.platform === "win32";
const exe = win ? ".exe" : "";
const bin = join(root, "target", profile);
for (const b of ["easytools-engine", "easytools-host"])
  if (!existsSync(join(bin, b + exe))) die(`build first: cargo build ${profile === "release" ? "--release " : ""}-p easytools-engine -p easytools-host`);

const os = win ? "windows" : process.platform === "darwin" ? "macos" : "linux";
const platform = `${os}-${process.arch === "arm64" ? "arm64" : "x64"}`;
const work = mkdtempSync(join(tmpdir(), "easytools-local-"));
try {
  // Bundle whatever tools this machine has, as a real package bundles all of them.
  const tools = join(work, "tools");
  mkdirSync(tools);
  for (const t of TOOLS)
    for (const dir of (process.env.PATH ?? "").split(delimiter)) {
      if (dir && existsSync(join(dir, t + exe))) {
        copyFileSync(join(dir, t + exe), join(tools, t + exe));
        break;
      }
    }
  const { privateKey } = generateKeyPairSync("ec", { namedCurve: "P-256" });
  writeFileSync(join(work, "key.pem"), privateKey.export({ type: "pkcs8", format: "pem" }));
  const out = join(work, "release");
  const version = "0.1.0";
  const node = (script, ...rest) => execFileSync(process.execPath, [join(root, "scripts/release", script), ...rest], { stdio: "pipe" });
  node("package.mjs", "--platform", platform, "--version", version, "--bin", bin, "--tools", tools, "--out", out, "--allow-missing-tools");
  node("sign.mjs", "--dir", out, "--version", version, "--key", join(work, "key.pem"), "--test-config");
  const env = { ...process.env, EASYTOOLS_RELEASE_BASE: pathToFileURL(out).href };
  const r = win
    ? spawnSync("powershell.exe", ["-NoProfile", "-ExecutionPolicy", "Bypass", "-File", join(out, "install.ps1")], { stdio: "inherit", env })
    : spawnSync("sh", [join(out, "install.sh")], { stdio: "inherit", env });
  process.exitCode = r.status ?? 1;
} finally {
  rmSync(work, { recursive: true, force: true });
}
