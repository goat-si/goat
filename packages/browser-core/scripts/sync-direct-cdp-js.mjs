#!/usr/bin/env node
/**
 * Synchronizes and verifies SHA-256 byte parity between the single-source isolated-world page
 * scripts in `packages/browser-core/src/page-scripts/*.js` and Rust's embedded copies in
 * `crates/goat2-host-screen/src/direct_cdp/js/*.js`.
 */
import { createHash } from "node:crypto";
import { copyFileSync, existsSync, mkdirSync, readdirSync, readFileSync } from "node:fs";
import { dirname, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";

const here = dirname(fileURLToPath(import.meta.url));
const pkgRoot = resolve(here, "..");
const repoRoot = resolve(pkgRoot, "../..");
const sourceDir = join(pkgRoot, "src", "page-scripts");
const rustDir = join(repoRoot, "crates", "goat2-host-screen", "src", "direct_cdp", "js");

export const PAGE_SCRIPT_FILES = [
  "center_by_id.js",
  "clear_session_storage.js",
  "collect_redaction.js",
  "dom_settle.js",
  "file_input_by_id.js",
  "fill_fields.js",
  "match_value_by_id.js",
  "observe.js",
  "page_wait.js",
  "page_witness.js",
  "print_text.js",
  "query_selector.js",
  "select_option_by_id.js",
  "select_text_by_id.js",
  "sensitive_history.js",
  "sensitive_history_read.js",
  "sensitive_tracker.js",
  "sensitive_values.js",
  "set_value_by_id.js",
  "site_probe.js",
  "tab_fetch.js",
];

function sha256(buf) {
  return createHash("sha256").update(buf).digest("hex");
}

export function checkParity() {
  const mismatches = [];
  const srcJs = readdirSync(sourceDir)
    .filter((f) => f.endsWith(".js"))
    .sort();
  const rustJs = readdirSync(rustDir)
    .filter((f) => f.endsWith(".js"))
    .sort();

  const expected = [...PAGE_SCRIPT_FILES].sort();
  if (JSON.stringify(srcJs) !== JSON.stringify(expected)) {
    mismatches.push(`sourceDir scripts mismatch: expected ${expected.length}, got ${srcJs.join(", ")}`);
  }
  if (JSON.stringify(rustJs) !== JSON.stringify(expected)) {
    mismatches.push(`rustDir scripts mismatch: expected ${expected.length}, got ${rustJs.join(", ")}`);
  }

  for (const name of expected) {
    const srcPath = join(sourceDir, name);
    const dstPath = join(rustDir, name);
    if (!existsSync(srcPath) || !existsSync(dstPath)) {
      mismatches.push(`missing ${name}`);
      continue;
    }
    const srcHash = sha256(readFileSync(srcPath));
    const dstHash = sha256(readFileSync(dstPath));
    if (srcHash !== dstHash) {
      mismatches.push(`${name}: SHA-256 mismatch (source=${srcHash.slice(0, 12)}, rust=${dstHash.slice(0, 12)})`);
    }
  }
  return mismatches;
}

if (process.argv[1] && resolve(process.argv[1]) === fileURLToPath(import.meta.url)) {
  const mode = process.argv.includes("--write") ? "write" : "check";
  if (mode === "write") {
    mkdirSync(rustDir, { recursive: true });
    for (const name of PAGE_SCRIPT_FILES) {
      copyFileSync(join(sourceDir, name), join(rustDir, name));
    }
    console.log(`sync-direct-cdp-js: synced ${PAGE_SCRIPT_FILES.length} scripts to ${rustDir}`);
  } else {
    const mismatches = checkParity();
    if (mismatches.length > 0) {
      for (const m of mismatches) {
        console.error(`sync-direct-cdp-js: ${m}`);
      }
      process.exit(1);
    }
    console.log(`sync-direct-cdp-js: ok (${PAGE_SCRIPT_FILES.length}/${PAGE_SCRIPT_FILES.length} scripts byte-identical)`);
  }
}
