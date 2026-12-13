#!/usr/bin/env node
// Multi-browser deterministic extension packager (Chromium MV3 .zip, Firefox 128+ MV3 .xpi,
// Safari Web Extension .zip) built from one shared Vite bundle with zero duplicate logic.
// Never overwrites dist/manifest.json (dist/ stays strictly Chromium MV3).
import { execFileSync } from "node:child_process";
import * as crypto from "node:crypto";
import * as fs from "node:fs";
import * as path from "node:path";
import { fileURLToPath } from "node:url";
import { build as viteBuild } from "vite";
import {
  BROWSER_TARGETS,
  generateTargetManifest,
  isBrowserTarget,
  TARGET_MANIFEST_SPECS,
} from "../src/browserTargets.ts";
import {
  collectBundleFiles,
  createDeterministicZip,
  validateBundleEntries,
  verifyZipArchive,
} from "./zip-utils.mjs";

const rootDir = fileURLToPath(new URL("..", import.meta.url));
const distDir = path.join(rootDir, "dist");
const outDir = path.join(rootDir, "dist-packages");
const stageRoot = path.join(outDir, "stage");

function parseTargets(argv) {
  const selected = [];
  for (let i = 0; i < argv.length; i++) {
    const arg = argv[i];
    if (arg === "--all") {
      return [...BROWSER_TARGETS];
    }
    if (arg === "--target") {
      const next = argv[++i];
      if (!next || !isBrowserTarget(next)) {
        throw new Error(`Invalid --target "${String(next)}" (expected chromium|firefox|safari)`);
      }
      if (!selected.includes(next)) selected.push(next);
    } else {
      throw new Error(`Unknown option: ${arg}`);
    }
  }
  return selected.length > 0 ? selected : [...BROWSER_TARGETS];
}

function copyDirRecursive(src, dst) {
  fs.mkdirSync(dst, { recursive: true });
  for (const entry of fs.readdirSync(src, { withFileTypes: true })) {
    const srcPath = path.join(src, entry.name);
    const dstPath = path.join(dst, entry.name);
    if (entry.isDirectory()) {
      copyDirRecursive(srcPath, dstPath);
    } else if (entry.isFile()) {
      fs.copyFileSync(srcPath, dstPath);
    }
  }
}

const targets = parseTargets(process.argv.slice(2));
const rootManifest = JSON.parse(fs.readFileSync(path.join(rootDir, "manifest.json"), "utf8"));

// Build the shared JS/HTML/CSS/icon bundle ONCE (dist/ remains strictly Chromium MV3).
await viteBuild({ configFile: path.join(rootDir, "vite.config.ts") });
execFileSync(process.execPath, [path.join(rootDir, "scripts", "lint-bundle.mjs")], {
  cwd: rootDir,
  stdio: "inherit",
  windowsHide: true,
});

fs.mkdirSync(outDir, { recursive: true });

for (const target of targets) {
  const stageDir = path.join(stageRoot, target);
  fs.rmSync(stageDir, { recursive: true, force: true });
  copyDirRecursive(distDir, stageDir);

  const manifest = generateTargetManifest(rootManifest, target, { distRelative: true });
  fs.writeFileSync(path.join(stageDir, "manifest.json"), `${JSON.stringify(manifest, null, 2)}\n`);

  execFileSync(
    process.execPath,
    [
      path.join(rootDir, "scripts", "lint-bundle.mjs"),
      "--target",
      target,
      "--dir",
      stageDir,
    ],
    {
      cwd: rootDir,
      stdio: "inherit",
      windowsHide: true,
    },
  );

  const entries = collectBundleFiles(stageDir, stageDir);
  validateBundleEntries(entries, `stage/${target}/`);
  const archive = createDeterministicZip(entries);
  verifyZipArchive(
    archive,
    entries.map((e) => e.relPosix),
  );

  const ext = TARGET_MANIFEST_SPECS[target].archiveExtension;
  const archivePath = path.join(outDir, `goat-browser-bridge-${target}.${ext}`);
  fs.writeFileSync(archivePath, archive);

  const sha256 = crypto.createHash("sha256").update(archive).digest("hex");
  console.log(
    `package:${target} PASSED: ${path.relative(rootDir, archivePath)} (${entries.length} files, ${archive.length} bytes, sha256=${sha256})`,
  );
}
