#!/usr/bin/env node
// Stamp the release configuration (repository, signing public key) into the installer
// scripts, which are downloaded on their own and cannot read other files.
//   node scripts/release/configure.mjs           # rewrite installers/*.sh|*.ps1
//   node scripts/release/configure.mjs --check   # CI: fail when out of date
import { readFileSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { args, die, releaseConfig, root } from "./common.mjs";

const BEGIN = ">>> release-config";
const END = "<<< release-config";

export function stamp(text, file, { repo, publicKey }) {
  const ps = file.endsWith(".ps1");
  const body = ps
    ? [`$EasyToolsRepo = '${repo}'`, `$EasyToolsPublicKey = @'`, publicKey, `'@`]
    : [`EASYTOOLS_REPO='${repo}'`, `EASYTOOLS_PUBLIC_KEY='${publicKey}'`];
  const re = new RegExp(`(# ${BEGIN}[^\\n]*\\n)[\\s\\S]*?(# ${END})`);
  if (!re.test(text)) die(`${file}: release-config block not found`);
  return text.replace(re, (_, a, b) => a + body.join("\n") + "\n" + b);
}

if (import.meta.url === `file://${process.argv[1]}`) {
  const a = args();
  const cfg = releaseConfig();
  let stale = false;
  for (const f of ["install.sh", "install.ps1", "uninstall.sh", "uninstall.ps1"]) {
    const p = join(root, "installers", f);
    const before = readFileSync(p, "utf8");
    if (!before.includes(BEGIN)) continue;
    const after = stamp(before, f, cfg);
    if (after === before) continue;
    if (a.flag("--check")) {
      console.error(`${f} is out of date: run node scripts/release/configure.mjs`);
      stale = true;
    } else {
      writeFileSync(p, after);
      console.log(`updated installers/${f}`);
    }
  }
  if (stale) process.exit(1);
}
