#!/usr/bin/env node
// Writes or checks apps/web/src/feature-slots/featureIndex.gen.ts from apps/web/src/slot-features/*/manifest.ts (P15-10;
// scripts/lib/feature-index-codegen.ts says what a manifest may hold).
//
//   node scripts/generate-feature-index.ts --write   regenerate the index
//   node scripts/generate-feature-index.ts --check   exit 1 when a manifest is invalid or the index is not current
import * as NodeFS from "node:fs";
import * as NodePath from "node:path";
import { fileURLToPath } from "node:url";
import { FEATURE_INDEX_FILE, collectFeatures, renderFeatureIndex } from "./lib/feature-index-codegen.ts";

const repoRoot = NodePath.resolve(NodePath.dirname(fileURLToPath(import.meta.url)), "..");
const mode = process.argv.includes("--write") ? "write" : process.argv.includes("--check") ? "check" : null;
if (mode === null) {
  console.error("usage: node scripts/generate-feature-index.ts --write | --check");
  process.exit(2);
}
const { features, hostedSlots, problems } = collectFeatures(repoRoot);
if (problems.length > 0) {
  console.error("generate-feature-index: " + problems.length + " problem(s)\n" + problems.map((p) => "  - " + p).join("\n"));
  process.exit(1);
}
const next = renderFeatureIndex(features, hostedSlots);
const target = NodePath.join(repoRoot, FEATURE_INDEX_FILE);
const current = NodeFS.existsSync(target) ? NodeFS.readFileSync(target, "utf8") : null;
if (mode === "write") {
  if (current !== next) NodeFS.writeFileSync(target, next);
  console.log("generate-feature-index: " + features.length + " feature(s), " + (current === next ? "unchanged" : "wrote " + FEATURE_INDEX_FILE));
} else if (current !== next) {
  console.error("generate-feature-index: " + FEATURE_INDEX_FILE + " is not current; run node scripts/generate-feature-index.ts --write");
  process.exit(1);
} else {
  console.log("generate-feature-index: ok, " + features.length + " feature(s), hosted slots: " + (hostedSlots.join(", ") || "none"));
}
