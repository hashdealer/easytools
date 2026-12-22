#!/usr/bin/env node
// Write and sign the release manifest for a directory of packages.
//   node scripts/release/sign.mjs --dir dist/release --version 0.1.0 --key ~/easytools-release-key.pem
// Produces release.txt and release.txt.sig (DER ECDSA P-256 over SHA-256), and copies the
// installer scripts next to them. Everything users download is listed with size + SHA-256.
//
// release.txt:
//   easytools-release 1
//   version 0.1.0
//   file <platform|script> <file name> <size> <sha256>
import { createPrivateKey, createPublicKey, sign, verify } from "node:crypto";
import { copyFileSync, readFileSync, readdirSync, statSync, writeFileSync } from "node:fs";
import { join, resolve } from "node:path";
import { stamp } from "./configure.mjs";
import { PLATFORMS, SCRIPTS, VERSION_RE, args, die, releaseConfig, root, sha256File } from "./common.mjs";

const a = args();
const dir = resolve(a.opt("--dir", "dist/release"));
const version = a.opt("--version");
const keyPath = a.opt("--key");
if (!VERSION_RE.test(version ?? "")) die("--version X.Y.Z is required");
if (!keyPath) die("--key <private key> is required");
const key = createPrivateKey(readFileSync(resolve(keyPath)));
const pub = createPublicKey(key).export({ type: "spki", format: "pem" }).trim();

// Tests sign with a throwaway key and repository; a real release uses release.config.json.
const cfg = a.flag("--test-config")
  ? { repo: a.opt("--repo", "example/easytools"), publicKey: pub }
  : releaseConfig();
if (cfg.publicKey !== pub) die("the key does not match installers/keys/release.pub.pem");
if (!cfg.repo && !a.flag("--test-config")) die("release.config.json: repo is empty");

for (const s of SCRIPTS) {
  const text = readFileSync(join(root, "installers", s), "utf8");
  writeFileSync(join(dir, s), text.includes(">>> release-config") ? stamp(text, s, cfg) : text);
}
const lines = ["easytools-release 1", `version ${version}`];
const files = readdirSync(dir).sort();
let packages = 0;
for (const p of PLATFORMS) {
  const f = files.find((n) => n === `easytools-${version}-${p}.${p.startsWith("windows") ? "zip" : "tar.gz"}`);
  if (!f) continue;
  lines.push(`file ${p} ${f} ${statSync(join(dir, f)).size} ${await sha256File(join(dir, f))}`);
  packages++;
}
if (!packages) die(`no packages for ${version} in ${dir}`);
for (const s of SCRIPTS) lines.push(`file ${s} ${s} ${statSync(join(dir, s)).size} ${await sha256File(join(dir, s))}`);
const manifest = Buffer.from(lines.join("\n") + "\n");
const sig = sign("sha256", manifest, key);
if (!verify("sha256", manifest, createPublicKey(pub), sig)) die("self-check of the signature failed");
writeFileSync(join(dir, "release.txt"), manifest);
writeFileSync(join(dir, "release.txt.sig"), sig);
console.log(manifest.toString());
