#!/usr/bin/env node
// Static bundle and manifest security gate for @goat2/chrome-extension.
import * as fs from "node:fs";
import * as path from "node:path";
import { fileURLToPath } from "node:url";

const rootDir = fileURLToPath(new URL("..", import.meta.url));
const distDir = path.join(rootDir, "dist");

const EXPECTED_PERMISSIONS = [
  "alarms",
  "debugger",
  "nativeMessaging",
  "storage",
  "tabGroups",
  "tabs",
];
const EXPECTED_OPTIONAL_PERMISSIONS = ["downloads", "notifications"];
const EXPECTED_CSP = "script-src 'self'; object-src 'self'";
const ICON_SIZES = [16, 32, 48, 128];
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

function validateIconMapping(iconObj, label) {
  if (typeof iconObj !== "object" || iconObj === null) {
    fail(`${label}: missing icon map`);
    return;
  }
  for (const size of ICON_SIZES) {
    const key = String(size);
    const expected = `icons/icon-${size}.png`;
    if (iconObj[key] !== expected) {
      fail(`${label}[${key}]: expected "${expected}", got ${JSON.stringify(iconObj[key])}`);
    }
  }
}

function validateManifest(manifestPath, label) {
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

  if (manifest.manifest_version !== 3) {
    fail(`${label}: manifest_version must be 3`);
  }
  if (manifest.minimum_chrome_version !== "125") {
    fail(`${label}: minimum_chrome_version must be "125"`);
  }
  if (manifest.incognito !== "not_allowed") {
    fail(`${label}: incognito must be "not_allowed"`);
  }

  const perms = Array.isArray(manifest.permissions) ? [...manifest.permissions].sort() : [];
  if (JSON.stringify(perms) !== JSON.stringify(EXPECTED_PERMISSIONS)) {
    fail(
      `${label}: permissions must be exactly ${JSON.stringify(EXPECTED_PERMISSIONS)}, got ${JSON.stringify(perms)}`,
    );
  }

  const optPerms = Array.isArray(manifest.optional_permissions)
    ? [...manifest.optional_permissions].sort()
    : [];
  if (JSON.stringify(optPerms) !== JSON.stringify(EXPECTED_OPTIONAL_PERMISSIONS)) {
    fail(
      `${label}: optional_permissions must be exactly ${JSON.stringify(EXPECTED_OPTIONAL_PERMISSIONS)}, got ${JSON.stringify(optPerms)}`,
    );
  }

  const csp = manifest.content_security_policy?.extension_pages;
  if (csp !== EXPECTED_CSP) {
    fail(`${label}: content_security_policy.extension_pages must be "${EXPECTED_CSP}"`);
  }

  validateIconMapping(manifest.icons, `${label}.icons`);
  validateIconMapping(manifest.action?.default_icon, `${label}.action.default_icon`);

  for (const forbiddenKey of [
    "host_permissions",
    "optional_host_permissions",
    "content_scripts",
    "externally_connectable",
    "web_accessible_resources",
  ]) {
    if (Object.prototype.hasOwnProperty.call(manifest, forbiddenKey)) {
      fail(`${label}: forbidden manifest key "${forbiddenKey}" present`);
    }
  }

  for (const token of ["<all_urls>", "externally_connectable", "content_scripts", '"offscreen"']) {
    if (raw.includes(token)) {
      fail(`${label}: forbidden token ${token} found`);
    }
  }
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

const REQUIRED_FILES = [
  "manifest.json",
  "icons/icon-16.png",
  "icons/icon-32.png",
  "icons/icon-48.png",
  "icons/icon-128.png",
  "dist/manifest.json",
  "dist/background.js",
  "dist/popup.html",
  "dist/popup.js",
  "dist/popup.css",
  "dist/options.html",
  "dist/options.js",
  "dist/options.css",
  "dist/icons/icon-16.png",
  "dist/icons/icon-32.png",
  "dist/icons/icon-48.png",
  "dist/icons/icon-128.png",
];

for (const rel of REQUIRED_FILES) {
  if (!fs.existsSync(path.join(rootDir, rel))) {
    fail(`Missing required build output: ${rel}`);
  }
}

validateManifest(path.join(rootDir, "manifest.json"), "manifest.json");
validateManifest(path.join(distDir, "manifest.json"), "dist/manifest.json");

for (const size of ICON_SIZES) {
  validatePngDimensions(path.join(rootDir, "icons", `icon-${size}.png`), size, `icons/icon-${size}.png`);
  validatePngDimensions(
    path.join(distDir, "icons", `icon-${size}.png`),
    size,
    `dist/icons/icon-${size}.png`,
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
  { name: "offscreen API", regex: /\bchrome\.offscreen\b|["']offscreen["']/u },
];

for (const filePath of listFilesRecursive(distDir)) {
  const rel = path.relative(rootDir, filePath).split(path.sep).join("/");
  const ext = path.extname(filePath).toLowerCase();
  if (ext === ".svg") {
    fail(`${rel}: vector source (.svg) must not be shipped inside dist/`);
    continue;
  }
  if (ext === ".map") {
    fail(`${rel}: source map (.map) must not be shipped inside dist/`);
    continue;
  }
  if (rel.includes("store-assets")) {
    fail(`${rel}: store-assets must not be shipped inside dist/`);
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
  console.error("lint:bundle FAILED:");
  for (const item of findings) {
    console.error(`  - ${item}`);
  }
  process.exit(1);
}

console.log("lint:bundle PASSED: 6-permission MV3 manifest, CSP, zero forbidden patterns, all dist artifacts verified.");
