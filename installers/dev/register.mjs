#!/usr/bin/env node
// Register (or remove) the EasyTools Native Messaging host for development builds.
// The real installers (stage 3) do the same natively. No dependencies.
//
//   node installers/dev/register.mjs                 # debug build, dev IDs, installed browsers
//   node installers/dev/register.mjs --unregister
//   node installers/dev/register.mjs --chromium-user-data-dir <dir>   # isolated test profile
import { execFileSync } from "node:child_process";
import { existsSync, mkdirSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { homedir, platform } from "node:os";
import { dirname, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";

const root = resolve(dirname(fileURLToPath(import.meta.url)), "../..");
const args = process.argv.slice(2);
const flag = (n) => args.includes(n);
const opt = (n) => (args.includes(n) ? args[args.indexOf(n) + 1] : undefined);

const NAME = "app.easytools.engine_dev";
const CHROMIUM_ID = readFileSync(join(root, "apps/extension/keys/dev-extension-id.txt"), "utf8").trim();
const GECKO_ID = "easytools-dev@easytools.app";
const exe = platform() === "win32" ? ".exe" : "";
const hostPath = join(root, "target", flag("--release") ? "release" : "debug", `easytools-host${exe}`);

if (!flag("--unregister") && !existsSync(hostPath)) {
  console.error(`Host binary not found: ${hostPath}\nBuild it first: cargo build -p easytools-engine -p easytools-host`);
  process.exit(1);
}

const manifest = (kind) =>
  JSON.stringify(
    {
      name: NAME,
      description: "EasyTools Engine (development)",
      path: hostPath,
      type: "stdio",
      ...(kind === "chromium" ? { allowed_origins: [`chrome-extension://${CHROMIUM_ID}/`] } : { allowed_extensions: [GECKO_ID] }),
    },
    null,
    2,
  );

const home = homedir();
const targets = []; // { label, kind, dir? , regKey? }
const isolated = opt("--chromium-user-data-dir");
if (isolated) {
  // Chromium looks for user-level hosts inside its user data directory (macOS/Linux).
  targets.push({ label: "Chromium (isolated profile)", kind: "chromium", dir: join(resolve(isolated), "NativeMessagingHosts"), force: true });
} else if (platform() === "darwin") {
  const as = join(home, "Library/Application Support");
  for (const [label, sub] of [
    ["Chrome", "Google/Chrome"],
    ["Chrome for Testing", "Google/Chrome for Testing"],
    ["Chromium", "Chromium"],
    ["Edge", "Microsoft Edge"],
    ["Brave", "BraveSoftware/Brave-Browser"],
    ["Vivaldi", "Vivaldi"],
  ])
    targets.push({ label, kind: "chromium", dir: join(as, sub, "NativeMessagingHosts"), parent: join(as, sub) });
  targets.push({ label: "Firefox", kind: "firefox", dir: join(as, "Mozilla/NativeMessagingHosts"), parent: join(as, "Mozilla") });
} else if (platform() === "linux") {
  const cfg = process.env.XDG_CONFIG_HOME || join(home, ".config");
  for (const [label, sub] of [
    ["Chrome", "google-chrome"],
    ["Chromium", "chromium"],
    ["Edge", "microsoft-edge"],
    ["Brave", "BraveSoftware/Brave-Browser"],
    ["Vivaldi", "vivaldi"],
  ])
    targets.push({ label, kind: "chromium", dir: join(cfg, sub, "NativeMessagingHosts"), parent: join(cfg, sub) });
  targets.push({ label: "Firefox", kind: "firefox", dir: join(home, ".mozilla/native-messaging-hosts"), parent: join(home, ".mozilla") });
} else if (platform() === "win32") {
  const local = process.env.LOCALAPPDATA;
  for (const [label, key] of [
    ["Chrome / Chromium / Brave / Vivaldi / Opera", "Software\\Google\\Chrome\\NativeMessagingHosts"],
    ["Edge", "Software\\Microsoft\\Edge\\NativeMessagingHosts"],
  ])
    targets.push({ label, kind: "chromium", regKey: `HKCU\\${key}\\${NAME}`, file: join(local, "EasyTools", "dev-hosts", `${NAME}.chromium.json`) });
  targets.push({ label: "Firefox", kind: "firefox", regKey: `HKCU\\Software\\Mozilla\\NativeMessagingHosts\\${NAME}`, file: join(local, "EasyTools", "dev-hosts", `${NAME}.firefox.json`) });
}

for (const t of targets) {
  if (t.regKey) {
    if (flag("--unregister")) {
      try {
        execFileSync("reg.exe", ["delete", t.regKey, "/f"], { stdio: "ignore" });
      } catch {}
      rmSync(t.file, { force: true });
      console.log(`removed  ${t.label}`);
    } else {
      mkdirSync(dirname(t.file), { recursive: true });
      writeFileSync(t.file, manifest(t.kind));
      execFileSync("reg.exe", ["add", t.regKey, "/ve", "/t", "REG_SZ", "/d", t.file, "/f"], { stdio: "ignore" });
      console.log(`registered ${t.label}: ${t.regKey}`);
    }
    continue;
  }
  const file = join(t.dir, `${NAME}.json`);
  if (flag("--unregister")) {
    if (existsSync(file)) {
      rmSync(file);
      console.log(`removed  ${t.label}: ${file}`);
    }
    continue;
  }
  // Only for browsers that are installed (their profile folder exists).
  if (!t.force && !existsSync(t.parent)) continue;
  mkdirSync(t.dir, { recursive: true });
  writeFileSync(file, manifest(t.kind));
  console.log(`registered ${t.label}: ${file}`);
}
