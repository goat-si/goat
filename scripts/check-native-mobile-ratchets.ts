#!/usr/bin/env node
// Standalone native mobile ratchet checker for native-ios.yml and native-android.yml.
// Zero third-party dependencies: runs directly under Node 26 without pnpm install.
//
//   node scripts/check-native-mobile-ratchets.ts            check all 4 native mobile ratchets
//   node scripts/check-native-mobile-ratchets.ts --ios      check iOS native ratchets only
//   node scripts/check-native-mobile-ratchets.ts --android  check Android native ratchets only
import * as NodeFS from "node:fs";
import * as NodePath from "node:path";
import { fileURLToPath } from "node:url";
import {
  NATIVE_MOBILE_RATCHET_IDS,
  listNativeMobileFiles,
  measureNativeMobileRatchets,
  type NativeMobileRatchetId,
} from "./lib/ratchet-native-mobile.ts";

const scriptsDir = fileURLToPath(new URL(".", import.meta.url));
const repoRoot = NodePath.resolve(scriptsDir, "..");
const configPath = NodePath.join(scriptsDir, "ratchets.json");

const args = new Set(process.argv.slice(2));
const onlyIos = args.has("--ios");
const onlyAndroid = args.has("--android");

const selectedIds: readonly NativeMobileRatchetId[] =
  onlyIos && !onlyAndroid
    ? ["ios-swift-file-lines-over-800"]
    : onlyAndroid && !onlyIos
      ? ["android-kotlin-file-lines-over-800", "android-prod-java-util-base64", "android-prod-reflection"]
      : NATIVE_MOBILE_RATCHET_IDS;

interface RatchetConfigSubset {
  readonly ratchets: Readonly<Record<string, { readonly max: number; readonly description: string }>>;
}

const config = JSON.parse(NodeFS.readFileSync(configPath, "utf8")) as RatchetConfigSubset;
const files = listNativeMobileFiles(repoRoot);
const measured = measureNativeMobileRatchets(repoRoot, files);

const nameWidth = Math.max(...selectedIds.map((id) => id.length), 10);
console.log(`GOAT 2 Native Mobile Ratchets (${files.length} native source files scanned)`);
console.log("");

let failed = false;
for (const id of selectedIds) {
  const ceiling = config.ratchets[id];
  if (!ceiling || typeof ceiling.max !== "number") {
    console.error(`  [FAIL     ] ${id.padEnd(nameWidth)}  missing ceiling entry in scripts/ratchets.json`);
    failed = true;
    continue;
  }
  const findings = measured[id];
  const current = findings.reduce((sum, f) => sum + (f.weight ?? 1), 0);
  const status = current > ceiling.max ? "FAIL     " : current < ceiling.max ? "LOWERABLE" : "PASS     ";
  const ratio = `${String(current).padStart(4)} / ${String(ceiling.max).padEnd(4)}`;
  console.log(`  [${status}] ${id.padEnd(nameWidth)}  ${ratio}  ${ceiling.description}`);
  if (current > ceiling.max) {
    failed = true;
    for (const finding of findings.slice(0, 20)) {
      console.error(`    - ${finding.file}:${finding.line} (${finding.detail})`);
    }
    if (findings.length > 20) {
      console.error(`    ... and ${findings.length - 20} more`);
    }
  }
}

if (failed) {
  process.exit(1);
}
