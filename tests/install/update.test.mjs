// End-to-end test of automatic updates and rollback (macOS, Linux).
// Installs 0.1.0 with the real install.sh into an isolated HOME, then serves newer
// releases from file:// to the installed (debug) engine:
//   0.1.1 → downloaded, verified and switched to by the engine itself;
//   0.1.2 with an engine that cannot start → the host rolls back to 0.1.1 and the
//         version is never offered again;
//   0.1.3 signed with another key → refused.
// Run: cargo build -p easytools-engine -p easytools-host && node --test tests/install/update.test.mjs
import { execFileSync, spawn, spawnSync } from "node:child_process";
import { createPublicKey, generateKeyPairSync } from "node:crypto";
import { copyFileSync, existsSync, mkdirSync, mkdtempSync, readFileSync, readdirSync, realpathSync, rmSync, writeFileSync } from "node:fs";
import { join, resolve } from "node:path";
import { after, before, test } from "node:test";
import assert from "node:assert/strict";

const root = resolve(import.meta.dirname, "../..");
const skip = process.platform === "win32" ? "install.sh is for macOS and Linux" : false;
const platform = `${process.platform === "darwin" ? "macos" : "linux"}-${process.arch === "arm64" ? "arm64" : "x64"}`;
const DEV_ID = readFileSync(join(root, "apps/extension/keys/dev-extension-id.txt"), "utf8").trim();

const work = realpathSync(mkdtempSync("/tmp/etu-"));
const home = join(work, "h");
const data = join(home, process.platform === "darwin" ? "Library/Application Support/EasyTools" : ".local/share/easytools");
const app = join(data, "app");
const read = (f) => readFileSync(join(app, f), "utf8").trim();

function key(name) {
  const { privateKey } = generateKeyPairSync("ec", { namedCurve: "P-256" });
  const priv = join(work, `${name}.pem`);
  writeFileSync(priv, privateKey.export({ type: "pkcs8", format: "pem" }));
  writeFileSync(join(work, `${name}.pub.pem`), createPublicKey(privateKey).export({ type: "spki", format: "pem" }));
  return priv;
}

function release(version, keyPath, bin = join(root, "target/debug")) {
  const dir = join(work, `r-${version}-${Math.random().toString(36).slice(2, 7)}`);
  mkdirSync(dir);
  execFileSync("node", ["scripts/release/package.mjs", "--platform", platform, "--version", version, "--bin", bin, "--out", dir, "--allow-missing-tools"], { cwd: root, stdio: "pipe" });
  execFileSync("node", ["scripts/release/sign.mjs", "--dir", dir, "--version", version, "--key", keyPath, "--test-config"], { cwd: root, stdio: "pipe" });
  return dir;
}

function enginePid() {
  try {
    const pid = Number(readFileSync(join(data, "engine.lock"), "utf8").trim());
    process.kill(pid, 0);
    return pid;
  } catch {
    return undefined;
  }
}

async function until(what, fn, ms = 20_000) {
  const end = Date.now() + ms;
  while (Date.now() < end) {
    if (fn()) return;
    await new Promise((r) => setTimeout(r, 100));
  }
  assert.fail(`timed out waiting for ${what}`);
}

const engineGone = () => until("engine to exit", () => !enginePid());

/** A browser connection: the installed host launched as Chromium launches it. */
function connect(env) {
  const child = spawn(join(app, "bin/easytools-host"), [`chrome-extension://${DEV_ID}/`], {
    env: { PATH: process.env.PATH, HOME: home, EASYTOOLS_IDLE_SECS: "2", ...env },
    stdio: ["pipe", "pipe", "inherit"],
  });
  let buf = Buffer.alloc(0);
  const waiting = new Map();
  child.stdout.on("data", (d) => {
    buf = Buffer.concat([buf, d]);
    while (buf.length >= 4 && buf.length >= 4 + buf.readUInt32LE(0)) {
      const n = buf.readUInt32LE(0);
      const msg = JSON.parse(buf.subarray(4, 4 + n).toString());
      buf = buf.subarray(4 + n);
      waiting.get(msg.id)?.(msg);
    }
  });
  let next = 0;
  return {
    call(op, data = {}) {
      const id = `t${++next}`;
      const body = Buffer.from(JSON.stringify({ v: 1, id, op, data }));
      const len = Buffer.alloc(4);
      len.writeUInt32LE(body.length);
      child.stdin.write(Buffer.concat([len, body]));
      return new Promise((ok, fail) => {
        const t = setTimeout(() => fail(new Error(`${op}: no answer`)), 30_000);
        waiting.set(id, (m) => {
          clearTimeout(t);
          ok(m);
        });
      });
    },
    close: () => child.kill(),
  };
}

const hello = (s) => s.call("hello", { protocol: 1, extensionVersion: "test" });
let good;
const updEnv = (dir, pub = join(work, "good.pub.pem")) => ({
  EASYTOOLS_UPDATE_BASE: `file://${dir}`,
  EASYTOOLS_UPDATE_PUBKEY_FILE: pub,
  EASYTOOLS_UPDATE_INTERVAL_SECS: "0", // check right after start
});

before(async () => {
  if (skip) return;
  mkdirSync(home);
  good = key("good");
  const first = release("0.1.0", good);
  const r = spawnSync("sh", [join(first, "install.sh")], {
    env: { PATH: process.env.PATH, HOME: home, EASYTOOLS_IDLE_SECS: "2", EASYTOOLS_RELEASE_BASE: `file://${first}` },
    encoding: "utf8",
  });
  assert.equal(r.status, 0, r.stdout + r.stderr);
  await engineGone();
});

after(() => {
  if (skip) return;
  const pid = enginePid();
  if (pid) process.kill(pid);
  if (process.env.EASYTOOLS_TEST_KEEP) console.log(`kept ${work}`);
  else rmSync(work, { recursive: true, force: true });
});

test("the engine finds, verifies and switches to a newer release by itself", { skip }, async () => {
  const s = connect(updEnv(release("0.1.1", good)));
  assert.equal((await hello(s)).ok, true);
  // No job is running, so the background check stages and applies it within seconds.
  await until("current to become 0.1.1", () => read("current") === "0.1.1");
  assert.equal(read("previous"), "0.1.0");
  assert.deepEqual(readdirSync(join(app, "versions")).filter((d) => !d.startsWith(".")).sort(), ["0.1.0", "0.1.1"]);
  assert.ok(!existsSync(join(app, "downloads")) || readdirSync(join(app, "downloads")).length === 0, "no leftovers");
  const st = await s.call("updates.check");
  assert.equal(st.ok, true);
  assert.equal(st.data.installed, "0.1.0", "the running engine keeps its version until it exits");
  s.close();
  await engineGone();

  // Next start runs the new version.
  const s2 = connect({ EASYTOOLS_UPDATE_INTERVAL_SECS: "999999" });
  assert.equal((await hello(s2)).ok, true);
  const cmd = execFileSync("ps", ["-p", String(enginePid()), "-o", "command="], { encoding: "utf8" });
  assert.match(cmd, /versions\/0\.1\.1\/easytools-engine/);
  s2.close();
  await engineGone();
});

test("an update that cannot start is rolled back and never offered again", { skip }, async () => {
  // 0.1.2 ships an engine that exits immediately.
  const bin = join(work, "broken-bin");
  mkdirSync(bin);
  copyFileSync(join(root, "target/debug/easytools-host"), join(bin, "easytools-host"));
  writeFileSync(join(bin, "easytools-engine"), "#!/bin/sh\nexit 1\n", { mode: 0o755 });
  const broken = release("0.1.2", good, bin);

  const s = connect(updEnv(broken));
  assert.equal((await hello(s)).ok, true);
  await until("current to become 0.1.2", () => read("current") === "0.1.2");
  s.close();
  await engineGone();

  // The host tries 0.1.2 for 10 s, then goes back to 0.1.1 by itself.
  const s2 = connect(updEnv(broken));
  const h = await hello(s2);
  assert.equal(h.ok, true, JSON.stringify(h));
  assert.equal(read("current"), "0.1.1");
  assert.match(read("bad-versions"), /^0\.1\.2$/m);
  const st = await s2.call("updates.check");
  assert.equal(st.data.state, "upToDate", JSON.stringify(st));
  assert.equal(read("current"), "0.1.1");
  s2.close();
  await engineGone();
});

test("a release signed with another key is refused", { skip }, async () => {
  const s = connect({ ...updEnv(release("0.1.3", key("evil"))), EASYTOOLS_UPDATE_INTERVAL_SECS: "999999" });
  await hello(s);
  const st = await s.call("updates.check");
  assert.equal(st.data.state, "failed");
  assert.match(st.data.message, /signature/);
  assert.equal(read("current"), "0.1.1");
  assert.ok(!existsSync(join(app, "versions/0.1.3")));
  s.close();
  await engineGone();
});
