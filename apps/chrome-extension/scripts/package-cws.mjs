#!/usr/bin/env node
// Deterministic Chrome Web Store ZIP packager for @goat2/chrome-extension.
// Zero external dependencies: builds dist/, runs lint:bundle, writes a reproducible
// ZIP archive via shared zip-utils.mjs, self-verifies CRC-32 integrity, and prints SHA-256.
import { execFileSync } from "node:child_process";
import * as crypto from "node:crypto";
import * as fs from "node:fs";
import * as path from "node:path";
import { fileURLToPath } from "node:url";
import { build as viteBuild } from "vite";
import {
  collectBundleFiles,
  createDeterministicZip,
  validateBundleEntries,
  verifyZipArchive,
} from "./zip-utils.mjs";

const rootDir = fileURLToPath(new URL("..", import.meta.url));
const distDir = path.join(rootDir, "dist");
const outDir = path.join(rootDir, "dist-cws");
const outZipPath = path.join(outDir, "goat-browser-bridge.zip");

await viteBuild({ configFile: path.join(rootDir, "vite.config.ts") });
execFileSync(process.execPath, [path.join(rootDir, "scripts", "lint-bundle.mjs")], {
  cwd: rootDir,
  stdio: "inherit",
  windowsHide: true,
});

const entries = collectBundleFiles(distDir, distDir);
validateBundleEntries(entries, "dist/");
const zipBuffer = createDeterministicZip(entries);
verifyZipArchive(
  zipBuffer,
  entries.map((e) => e.relPosix),
);

fs.mkdirSync(outDir, { recursive: true });
fs.writeFileSync(outZipPath, zipBuffer);

const sha256 = crypto.createHash("sha256").update(zipBuffer).digest("hex");
console.log(
  `package:cws PASSED: ${path.relative(rootDir, outZipPath)} (${entries.length} files, ${zipBuffer.length} bytes, sha256=${sha256})`,
);
