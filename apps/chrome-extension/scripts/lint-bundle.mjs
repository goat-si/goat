#!/usr/bin/env node
// Static bundle and manifest security gate for @goat2/chrome-extension.
// Zero args: validates root manifest.json + dist/ as Chromium MV3 (100% backwards-compatible).
// Parameterized: --target <chromium|firefox|safari> --dir <bundleDir> validates a staged target.
import * as fs from "node:fs";
import * as path from "node:path";
import { fileURLToPath } from "node:url";
import {
  isBrowserTarget,
  REQUIRED_ICON_SIZES,
  validateTargetManifest,
} from "../src/browserTargets.ts";

const rootDir = fileURLToPath(new URL("..", import.meta.url));

function parseCliArgs(argv) {
  let target = "chromium";
  let bundleDir = path.join(rootDir, "dist");
  let checkRootManifest = true;

  for (let i = 0; i < argv.length; i++) {
    const arg = argv[i];
    if (arg === "--target") {
      const next = argv[++i];
      if (!next || !isBrowserTarget(next)) {
        throw new Error(`Invalid --target "${String(next)}" (expected chromium|firefox|safari)`);
      }
      target = next;
      checkRootManifest = false;
    } else if (arg === "--dir") {
      const next = argv[++i];
      if (!next) throw new Error("Missing path after --dir");
      bundleDir = path.resolve(rootDir, next);
      checkRootManifest = false;
    } else {
      throw new Error(`Unknown option: ${arg}`);
    }
  }
  return { target, bundleDir, checkRootManifest };
}

const PNG_SIGNATURE = Buffer.from([0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a]);
const findings = [];

function fail(message) {
  findings.push(message);
}

function validatePngDimensions(filePath, expectedSize, label) {
  if (!fs.existsSync(filePath)) {
    fail(`${label}: missing PNG file at ${filePath}`);
    return;
  }
  const buf = fs.readFileSync(filePath);
  if (buf.length < 24 || !buf.subarray(0, 8).equals(PNG_SIGNATURE)) {
    fail(`${label}: invalid PNG signature`);
    return;
  }
  const ihdrType = buf.subarray(12, 16).toString("ascii");
  if (ihdrType !== "IHDR") {
    fail(`${label}: first PNG chunk must be IHDR, got "${ihdrType}"`);
    return;
  }
  const width = buf.readUInt32BE(16);
  const height = buf.readUInt32BE(20);
  if (width !== expectedSize || height !== expectedSize) {
    fail(`${label}: expected ${expectedSize}x${expectedSize} PNG IHDR, got ${width}x${height}`);
  }
}

function validateManifestFile(manifestPath, target, label, distRelative) {
  if (!fs.existsSync(manifestPath)) {
    fail(`${label}: missing file at ${manifestPath}`);
    return;
  }
  const raw = fs.readFileSync(manifestPath, "utf8");
  let manifest;
  try {
    manifest = JSON.parse(raw);
  } catch (err) {
    fail(`${label}: invalid JSON (${String(err)})`);
    return;
  }
  if (typeof manifest !== "object" || manifest === null || Array.isArray(manifest)) {
    fail(`${label}: manifest root must be a JSON object`);
    return;
  }
  findings.push(...validateTargetManifest(manifest, raw, target, label, { distRelative }));
}

function listFilesRecursive(dir) {
  const out = [];
  if (!fs.existsSync(dir)) return out;
  for (const entry of fs.readdirSync(dir, { withFileTypes: true })) {
    const full = path.join(dir, entry.name);
    if (entry.isDirectory()) {
      out.push(...listFilesRecursive(full));
    } else {
      out.push(full);
    }
  }
  return out;
}

const { target, bundleDir, checkRootManifest } = parseCliArgs(process.argv.slice(2));

const REQUIRED_BUNDLE_FILES = [
  "manifest.json",
  "background.js",
  "popup.html",
  "popup.js",
  "popup.css",
  "options.html",
  "options.js",
  "options.css",
  "icons/icon-16.png",
  "icons/icon-32.png",
  "icons/icon-48.png",
  "icons/icon-128.png",
];

if (checkRootManifest) {
  for (const rel of [
    "manifest.json",
    "icons/icon-16.png",
    "icons/icon-32.png",
    "icons/icon-48.png",
    "icons/icon-128.png",
  ]) {
    if (!fs.existsSync(path.join(rootDir, rel))) {
      fail(`Missing required root asset: ${rel}`);
    }
  }
  validateManifestFile(path.join(rootDir, "manifest.json"), "chromium", "manifest.json", false);
  for (const size of REQUIRED_ICON_SIZES) {
    validatePngDimensions(
      path.join(rootDir, "icons", `icon-${size}.png`),
      size,
      `icons/icon-${size}.png`,
    );
  }
}

for (const rel of REQUIRED_BUNDLE_FILES) {
  if (!fs.existsSync(path.join(bundleDir, rel))) {
    fail(`Missing required build output in ${path.relative(rootDir, bundleDir)}: ${rel}`);
  }
}

const dirLabel = path.relative(rootDir, bundleDir) || ".";
validateManifestFile(
  path.join(bundleDir, "manifest.json"),
  target,
  `${dirLabel}/manifest.json`,
  true,
);

for (const size of REQUIRED_ICON_SIZES) {
  validatePngDimensions(
    path.join(bundleDir, "icons", `icon-${size}.png`),
    size,
    `${dirLabel}/icons/icon-${size}.png`,
  );
}

const FORBIDDEN_BUNDLE_PATTERNS = [
  { name: "eval(", regex: /\beval\s*\(/u },
  { name: "new Function", regex: /\bnew\s+Function\b/u },
  { name: "remote script tag", regex: /<script[^>]+src\s*=\s*["']https?:\/\//iu },
  { name: "inline script block", regex: /<script(?![^>]*\bsrc=)[^>]*>/iu },
  { name: "<all_urls>", regex: /<all_urls>/u },
  { name: "externally_connectable", regex: /\bexternally_connectable\b/u },
  { name: "content_scripts", regex: /\bcontent_scripts\b/u },
  { name: "offscreen API", regex: /\b(?:chrome|browser)\.offscreen\b|["']offscreen["']/u },
];

for (const filePath of listFilesRecursive(bundleDir)) {
  const rel = path.relative(rootDir, filePath).split(path.sep).join("/");
  const ext = path.extname(filePath).toLowerCase();
  if (ext === ".svg") {
    fail(`${rel}: vector source (.svg) must not be shipped inside bundle`);
    continue;
  }
  if (ext === ".map") {
    fail(`${rel}: source map (.map) must not be shipped inside bundle`);
    continue;
  }
  if (rel.includes("store-assets")) {
    fail(`${rel}: store-assets must not be shipped inside bundle`);
    continue;
  }
  if (![".js", ".mjs", ".html", ".css", ".json"].includes(ext)) continue;
  const content = fs.readFileSync(filePath, "utf8");
  for (const rule of FORBIDDEN_BUNDLE_PATTERNS) {
    if (rule.regex.test(content)) {
      fail(`${rel}: forbidden pattern matched (${rule.name})`);
    }
  }
}

if (findings.length > 0) {
  console.error(`lint:bundle (${target}) FAILED:`);
  for (const item of findings) {
    console.error(`  - ${item}`);
  }
  process.exit(1);
}

console.log(
  `lint:bundle PASSED (${target}): MV3 manifest contract, CSP, zero forbidden patterns, all bundle artifacts verified.`,
);
