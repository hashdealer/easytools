// End-to-end test of installers/install.sh and uninstall.sh (macOS, Linux).
// Builds real packages from the debug binaries, signs them with a throwaway key and
// installs into an isolated HOME, exactly as a user would, but from file:// instead of
// GitHub. Run: cargo build -p easytools-engine -p easytools-host && node --test tests/install
import { execFileSync, spawnSync } from "node:child_process";
import { generateKeyPairSync } from "node:crypto";
import {
  copyFileSync, existsSync, mkdirSync, mkdtempSync, readFileSync, readdirSync, realpathSync, rmSync, writeFileSync,
} from "node:fs";
import { join, resolve } from "node:path";
import { after, before, test } from "node:test";
import assert from "node:assert/strict";

const root = resolve(import.meta.dirname, "../..");
const skip = process.platform === "win32" ? "install.sh is for macOS and Linux" : false;
const platform = `${process.platform === "darwin" ? "macos" : "linux"}-${process.arch === "arm64" ? "arm64" : "x64"}`;
const HOST_NAME = "app.easytools.engine_dev"; // debug binaries register the dev host

// Short path: the engine socket lives under HOME and sun_path is ~100 bytes.
const work = realpathSync(mkdtempSync("/tmp/eti-"));
const home = join(work, "h");
const releases = join(work, "r");
const keys = join(work, "k");
const asApp = (...p) =>
  join(home, process.platform === "darwin" ? "Library/Application Support/EasyTools" : ".local/share/easytools", ...p);
const chromeDir =
  process.platform === "darwin"
    ? join(home, "Library/Application Support/Google/Chrome")
    : join(home, ".config/google-chrome");
const firefoxManifest =
  process.platform === "darwin"
    ? join(home, "Library/Application Support/Mozilla/NativeMessagingHosts", `${HOST_NAME}.json`)
    : join(home, ".mozilla/native-messaging-hosts", `${HOST_NAME}.json`);

function key(name) {
  const { privateKey } = generateKeyPairSync("ec", { namedCurve: "P-256" });
  const p = join(keys, `${name}.pem`);
  writeFileSync(p, privateKey.export({ type: "pkcs8", format: "pem" }));
  return p;
}

/** Build and sign a release directory with the debug binaries labelled as `version`. */
function release(version, keyPath, { platforms = [platform] } = {}) {
  const dir = join(releases, version + "-" + Math.random().toString(36).slice(2, 8));
  mkdirSync(dir, { recursive: true });
  for (const p of platforms)
    execFileSync("node", [
      "scripts/release/package.mjs", "--platform", p, "--version", version, "--bin", "target/debug",
      "--tools", join(work, "tools"), "--out", dir, "--allow-missing-tools",
    ], { cwd: root, stdio: "pipe" });
  execFileSync("node", [
    "scripts/release/sign.mjs", "--dir", dir, "--version", version, "--key", keyPath, "--test-config",
  ], { cwd: root, stdio: "pipe" });
  return dir;
}

function run(script, dir, args = [], extraEnv = {}) {
  // TEST_SH=dash checks the Debian/Ubuntu /bin/sh as well.
  const r = spawnSync(process.env.TEST_SH || "sh", [join(dir, script), ...args], {
    env: {
      PATH: process.env.PATH,
      HOME: home,
      EASYTOOLS_RELEASE_BASE: `file://${dir}`,
      EASYTOOLS_IDLE_SECS: "2", // debug engines only; keeps the test fast
      ...extraEnv,
    },
    encoding: "utf8",
    timeout: 120_000,
  });
  return { code: r.status, out: r.stdout + r.stderr };
}

function enginePid() {
  const pid = Number(readFileSync(asApp("engine.lock"), "utf8").trim());
  try {
    process.kill(pid, 0);
    return pid;
  } catch {
    return undefined;
  }
}

async function waitEngineGone() {
  for (let i = 0; i < 100; i++) {
    if (!existsSync(asApp("engine.lock")) || !enginePid()) return;
    await new Promise((r) => setTimeout(r, 100));
  }
  assert.fail("engine did not exit after idle");
}

let goodKey;
before(() => {
  if (skip) return;
  for (const b of ["easytools-engine", "easytools-host"])
    assert.ok(existsSync(join(root, "target/debug", b)), "build first: cargo build -p easytools-engine -p easytools-host");
  mkdirSync(home);
  mkdirSync(keys);
  mkdirSync(join(work, "tools"));
  // Pretend Chrome and Firefox are installed, Edge is not.
  mkdirSync(chromeDir, { recursive: true });
  mkdirSync(process.platform === "darwin" ? join(home, "Library/Application Support/Firefox") : join(home, ".mozilla"), {
    recursive: true,
  });
  // Ship aria2c when the developer has it, like a real package would.
  const aria = spawnSync("sh", ["-c", "command -v aria2c"], { encoding: "utf8" }).stdout.trim();
  if (aria) copyFileSync(aria, join(work, "tools/aria2c"));
  goodKey = key("good");
});

after(() => {
  if (skip) return;
  try {
    const pid = enginePid();
    if (pid) process.kill(pid);
  } catch {}
  rmSync(work, { recursive: true, force: true });
});

test("fresh install: verified, installed, registered, engine answers", { skip }, async () => {
  const dir = release("0.1.0", goodKey);
  const r = run("install.sh", dir);
  assert.equal(r.code, 0, r.out);
  assert.match(r.out, /Подпись проверена/);
  assert.match(r.out, /Контрольная сумма совпала/);
  assert.match(r.out, /Готово: EasyTools 0\.1\.0 установлен и работает/);
  assert.doesNotMatch(r.out, /No such file|command not found|syntax error/i, "no shell noise for the user");

  assert.equal(readFileSync(asApp("app/current"), "utf8").trim(), "0.1.0");
  assert.ok(existsSync(asApp("app/versions/0.1.0/easytools-engine")));
  if (existsSync(join(work, "tools/aria2c"))) assert.ok(existsSync(asApp("app/versions/0.1.0/tools/aria2c")));

  const m = JSON.parse(readFileSync(join(chromeDir, "NativeMessagingHosts", `${HOST_NAME}.json`), "utf8"));
  assert.equal(m.path, asApp("app/bin/easytools-host"));
  assert.deepEqual(m.allowed_origins, ["chrome-extension://clhbfjjfgmmaalichhjoflkjhddpibdc/"]);
  assert.ok(JSON.parse(readFileSync(firefoxManifest, "utf8")).allowed_extensions.includes("easytools-dev@easytools.app"));
  // Browsers that are not installed get nothing.
  const edge = process.platform === "darwin" ? "Library/Application Support/Microsoft Edge" : ".config/microsoft-edge";
  assert.ok(!existsSync(join(home, edge)));

  // The engine started for the self-test, and stops by itself when idle.
  assert.ok(enginePid(), "engine should be running right after the self-test");
  await waitEngineGone();
});

test("update keeps one previous version; same version again repairs", { skip }, async () => {
  for (const v of ["0.1.1", "0.1.2"]) {
    const r = run("install.sh", release(v, goodKey));
    assert.equal(r.code, 0, r.out);
    await waitEngineGone();
  }
  assert.equal(readFileSync(asApp("app/current"), "utf8").trim(), "0.1.2");
  assert.equal(readFileSync(asApp("app/previous"), "utf8").trim(), "0.1.1");
  assert.deepEqual(readdirSync(asApp("app/versions")).sort(), ["0.1.1", "0.1.2"]);

  // A broken installation is repaired by running the same command again.
  rmSync(asApp("app/versions/0.1.2/easytools-engine"));
  rmSync(join(chromeDir, "NativeMessagingHosts", `${HOST_NAME}.json`));
  const r = run("install.sh", release("0.1.2", goodKey));
  assert.equal(r.code, 0, r.out);
  assert.ok(existsSync(asApp("app/versions/0.1.2/easytools-engine")));
  assert.ok(existsSync(join(chromeDir, "NativeMessagingHosts", `${HOST_NAME}.json`)));
  await waitEngineGone();
});

test("tampered package, tampered manifest and foreign key are refused without changes", { skip }, () => {
  const before = readFileSync(asApp("app/current"), "utf8");

  const pkgDir = release("0.2.0", goodKey);
  const pkg = readdirSync(pkgDir).find((f) => f.endsWith(".tar.gz"));
  const bytes = readFileSync(join(pkgDir, pkg));
  bytes[bytes.length >> 1] ^= 0xff;
  writeFileSync(join(pkgDir, pkg), bytes);
  let r = run("install.sh", pkgDir);
  assert.notEqual(r.code, 0);
  assert.match(r.out, /контрольная сумма пакета не совпала/);

  const manDir = release("0.2.1", goodKey);
  const man = readFileSync(join(manDir, "release.txt"), "utf8");
  writeFileSync(join(manDir, "release.txt"), man.replace("version 0.2.1", "version 0.2.2"));
  r = run("install.sh", manDir);
  assert.notEqual(r.code, 0);
  assert.match(r.out, /подпись сведений о версии не прошла проверку/);

  // Packages signed by someone else, used with the official installer.
  const foreign = release("0.2.3", key("evil"));
  const official = release("0.2.3", goodKey);
  copyFileSync(join(official, "install.sh"), join(foreign, "install.sh"));
  r = run("install.sh", foreign);
  assert.notEqual(r.code, 0);
  assert.match(r.out, /подпись/);

  const other = release("0.2.4", goodKey, { platforms: [platform === "linux-x64" ? "linux-arm64" : "linux-x64"] });
  r = run("install.sh", other);
  assert.notEqual(r.code, 0);
  assert.match(r.out, /не выпускается для/);

  assert.equal(readFileSync(asApp("app/current"), "utf8"), before);
  assert.deepEqual(readdirSync(asApp("app/versions")).sort(), ["0.1.1", "0.1.2"]);
  assert.ok(!readdirSync(join(work, "h")).some((f) => f.startsWith("easytools")), "no stray files in HOME");
});

test("uninstall keeps history unless --purge; never touches downloads", { skip }, () => {
  const dl = join(home, "Downloads/EasyTools");
  mkdirSync(dl, { recursive: true });
  writeFileSync(join(dl, "video.mp4"), "x");
  const dir = release("0.1.2", goodKey);

  let r = run("uninstall.sh", dir);
  assert.equal(r.code, 0, r.out);
  assert.ok(!existsSync(asApp("app")));
  assert.ok(!existsSync(join(chromeDir, "NativeMessagingHosts", `${HOST_NAME}.json`)));
  assert.ok(!existsSync(firefoxManifest));
  assert.ok(existsSync(asApp("easytools.sqlite")), "history is kept");

  r = run("uninstall.sh", dir, ["--purge"]);
  assert.equal(r.code, 0, r.out);
  assert.ok(!existsSync(asApp()));
  assert.ok(existsSync(join(dl, "video.mp4")));
});
