#!/usr/bin/env node
// Create the release signing key (ECDSA P-256). Run once by the maintainer.
// The private key never enters the repository: keep it offline or in a CI secret.
//   node scripts/release/keygen.mjs --out ~/easytools-release-key.pem
import { generateKeyPairSync } from "node:crypto";
import { existsSync, writeFileSync } from "node:fs";
import { resolve } from "node:path";
import { PUBKEY_PATH, args, die, root } from "./common.mjs";

const a = args();
const out = a.opt("--out");
if (!out) die("--out <private key path> is required (outside the repository)");
const priv = resolve(out);
if (priv.startsWith(root + "/")) die("the private key must live outside the repository");
if (existsSync(priv)) die(`${priv} exists; refusing to overwrite`);
if (existsSync(PUBKEY_PATH) && !a.flag("--replace"))
  die(`${PUBKEY_PATH} exists. Replacing it breaks updates of installed copies; pass --replace if intended.`);

const { privateKey, publicKey } = generateKeyPairSync("ec", { namedCurve: "P-256" });
writeFileSync(priv, privateKey.export({ type: "pkcs8", format: "pem" }), { mode: 0o600 });
writeFileSync(PUBKEY_PATH, publicKey.export({ type: "spki", format: "pem" }));
console.log(`private key: ${priv} (keep it secret)\npublic key:  ${PUBKEY_PATH}\nnext: node scripts/release/configure.mjs`);
