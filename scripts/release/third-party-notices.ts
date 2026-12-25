#!/usr/bin/env node
// Writes THIRD-PARTY-NOTICES.txt, which the release archives, the desktop apps and the release page carry
// (scripts/lib/third-party-notices.ts). Default: build/THIRD-PARTY-NOTICES.txt, where the packagers look for it.
//   usage: node scripts/release/third-party-notices.ts [--out <file>]
import { mkdir, writeFile } from "node:fs/promises";
import { dirname, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import { buildThirdPartyNotices } from "../lib/third-party-notices.ts";
import { THIRD_PARTY_NOTICES_FILE } from "./server-archive-layout.ts";

const repoRoot = fileURLToPath(new URL("../..", import.meta.url));
try {
  const [flag, value, ...rest] = process.argv.slice(2);
  if (rest.length > 0 || (flag !== undefined && (flag !== "--out" || value === undefined))) throw new Error("usage: third-party-notices.ts [--out <file>]");
  const out = value === undefined ? join(repoRoot, "build", THIRD_PARTY_NOTICES_FILE) : resolve(value);
  const { text, entries } = await buildThirdPartyNotices(repoRoot);
  await mkdir(dirname(out), { recursive: true });
  await writeFile(out, text, "utf8");
  process.stdout.write(`third-party-notices: ${String(entries)} packages, ${String(Buffer.byteLength(text))} bytes: ${out}\n`);
} catch (error) {
  process.stderr.write(`third-party-notices: ${error instanceof Error ? error.message : String(error)}\n`);
  process.exitCode = 1;
}
