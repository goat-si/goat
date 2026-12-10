// Hosted Browser Workspace build (M6): compiles @goat2/web with VITE_GOAT2_HOSTED=1 into dist-hosted/,
// injects SHA-384 Subresource Integrity (SRI) attributes onto built JS/CSS tags in dist-hosted/index.html,
// tightens the HTML CSP meta tag to the hosted allowlist (#363), emits version.json, and verifies Cloudflare Pages _headers.
import { spawnSync } from "node:child_process";
import crypto from "node:crypto";
import fs from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";

const scriptDir = path.dirname(fileURLToPath(import.meta.url));
const webDir = path.resolve(scriptDir, "..");
const outDir = path.join(webDir, "dist-hosted");
const headersSrc = path.join(webDir, "public", "_headers");
const headersOut = path.join(outDir, "_headers");
const indexPath = path.join(outDir, "index.html");
const versionPath = path.join(outDir, "version.json");

export const HOSTED_META_CSP =
  "default-src 'self'; script-src 'self' 'wasm-unsafe-eval'; connect-src 'self' blob: https://auth.trygoat.ai https://relay.trygoat.ai wss://relay.trygoat.ai https://158-180-76-7.sslip.io wss://158-180-76-7.sslip.io; img-src 'self' blob: data: https:; media-src 'self' blob: data:; style-src 'self' 'unsafe-inline'; font-src 'self' data:; worker-src 'self' blob:; object-src 'none'; base-uri 'none'; form-action 'self'";

const REQUIRED_HOSTED_CSP_TOKENS = [
  "connect-src 'self' blob:",
  "media-src 'self' blob: data:",
  "https://auth.trygoat.ai",
  "https://relay.trygoat.ai",
  "wss://relay.trygoat.ai",
  "https://158-180-76-7.sslip.io",
  "wss://158-180-76-7.sslip.io",
];

const HEX_COMMIT_RE = /^[0-9a-f]{7,40}$/i;
const RELEASE_TAG_RE = /^[A-Za-z0-9][A-Za-z0-9._-]{0,127}$/;

export function buildHostedVersionPayload(env = process.env, now = new Date()) {
  const rawCommit = typeof env.VITE_GOAT2_COMMIT === "string" ? env.VITE_GOAT2_COMMIT.trim() : "";
  const commit = HEX_COMMIT_RE.test(rawCommit) ? rawCommit.toLowerCase() : "dev";
  const shortCommit = commit === "dev" ? "dev" : commit.slice(0, 7);
  const rawChannel = typeof env.VITE_GOAT2_CHANNEL === "string" ? env.VITE_GOAT2_CHANNEL.trim().toLowerCase() : "";
  const channel = rawChannel === "production" ? "production" : "nightly";
  const rawBuiltAt = typeof env.VITE_GOAT2_BUILT_AT === "string" ? env.VITE_GOAT2_BUILT_AT.trim() : "";
  const builtAt = rawBuiltAt && !Number.isNaN(Date.parse(rawBuiltAt)) ? rawBuiltAt : now.toISOString();
  const rawTag = typeof env.VITE_GOAT2_RELEASE_TAG === "string" ? env.VITE_GOAT2_RELEASE_TAG.trim() : "";
  const releaseTag = rawTag && RELEASE_TAG_RE.test(rawTag) ? rawTag : undefined;
  return {
    commit,
    shortCommit,
    channel,
    builtAt,
    ...(releaseTag ? { releaseTag } : {}),
  };
}

export function verifyHostedVersionJson(rawJson, expectedCommit) {
  let parsed;
  try {
    parsed = JSON.parse(rawJson);
  } catch (err) {
    throw new Error(`dist-hosted/version.json is not valid JSON: ${err instanceof Error ? err.message : String(err)}`);
  }
  if (!parsed || typeof parsed !== "object" || Array.isArray(parsed)) {
    throw new Error("dist-hosted/version.json must be a JSON object");
  }
  if (typeof parsed.commit !== "string" || (parsed.commit !== "dev" && !HEX_COMMIT_RE.test(parsed.commit))) {
    throw new Error(`dist-hosted/version.json has invalid commit: ${String(parsed.commit)}`);
  }
  if (expectedCommit && parsed.commit !== expectedCommit.toLowerCase()) {
    throw new Error(`dist-hosted/version.json commit mismatch: expected ${expectedCommit}, got ${parsed.commit}`);
  }
  if (typeof parsed.shortCommit !== "string" || parsed.shortCommit.length < 3) {
    throw new Error("dist-hosted/version.json missing valid shortCommit");
  }
  if (parsed.channel !== "nightly" && parsed.channel !== "production") {
    throw new Error(`dist-hosted/version.json has invalid channel: ${String(parsed.channel)}`);
  }
  if (typeof parsed.builtAt !== "string" || Number.isNaN(Date.parse(parsed.builtAt))) {
    throw new Error("dist-hosted/version.json missing valid ISO builtAt timestamp");
  }
  if (parsed.releaseTag !== undefined && (typeof parsed.releaseTag !== "string" || !RELEASE_TAG_RE.test(parsed.releaseTag))) {
    throw new Error("dist-hosted/version.json has invalid releaseTag");
  }
  return parsed;
}

const FORBIDDEN_HOSTED_PATTERNS = [
  { label: "wildcard *.sslip.io", re: /\*\.sslip\.io/i },
  { label: "wildcard *.nip.io", re: /\*\.nip\.io/i },
  { label: "permissive dev CSP token ws: wss:", re: /(?:^|[\s;])ws:\s+wss:(?:[\s;]|$)/i },
  { label: "permissive dev CSP token http: https:", re: /(?:^|[\s;])http:\s+https:(?:[\s;]|$)/i },
];

export function verifyHostedHtmlCsp(html) {
  const metaMatches = [...html.matchAll(/<meta\b([^>]*?)>/gi)].filter((m) =>
    /\bhttp-equiv=(["'])Content-Security-Policy\1/i.test(m[1] ?? ""),
  );
  if (metaMatches.length !== 1) {
    throw new Error(`Expected exactly 1 Content-Security-Policy <meta> tag in dist-hosted/index.html, found ${metaMatches.length}`);
  }
  const contentMatch = (metaMatches[0][1] ?? "").match(/\bcontent=(?:"([^"]*)"|'([^']*)')/i);
  const cspValue = contentMatch?.[1] ?? contentMatch?.[2] ?? "";
  if (cspValue !== HOSTED_META_CSP || !html.includes(`content="${HOSTED_META_CSP}"`)) {
    throw new Error("dist-hosted/index.html CSP <meta> tag was not rewritten to HOSTED_META_CSP");
  }
  for (const token of REQUIRED_HOSTED_CSP_TOKENS) {
    if (!cspValue.includes(token)) {
      throw new Error(`dist-hosted/index.html CSP <meta> missing required origin: ${token}`);
    }
  }
  for (const { label, re } of FORBIDDEN_HOSTED_PATTERNS) {
    if (re.test(cspValue)) {
      throw new Error(`dist-hosted/index.html CSP <meta> contains forbidden directive (${label})`);
    }
  }
  if (/(?:^|[\s;])(?:ws|wss|http):(?:[\s;]|$)/i.test(cspValue)) {
    throw new Error("dist-hosted/index.html CSP <meta> contains permissive bare scheme wildcard");
  }
}

export function rewriteHostedMetaCsp(html) {
  let replaced = 0;
  const updated = html.replace(/<meta\b([^>]*?)>/gi, (fullTag, attrs) => {
    if (!/\bhttp-equiv=(?:"Content-Security-Policy"|'Content-Security-Policy')/i.test(attrs)) {
      return fullTag;
    }
    if (!/\bcontent=(?:"[^"]*"|'[^']*')/i.test(attrs)) {
      return fullTag;
    }
    replaced += 1;
    const nextAttrs = attrs.replace(/\bcontent=(?:"[^"]*"|'[^']*')/i, `content="${HOSTED_META_CSP}"`);
    return `<meta${nextAttrs}>`;
  });
  if (replaced !== 1) {
    throw new Error(`Failed to rewrite Content-Security-Policy <meta> tag in dist-hosted/index.html (matched ${replaced})`);
  }
  verifyHostedHtmlCsp(updated);
  return updated;
}

export function verifyHostedHeaders(headersBody) {
  for (const required of [
    ...REQUIRED_HOSTED_CSP_TOKENS,
    "Cross-Origin-Opener-Policy: same-origin",
    "Cross-Origin-Embedder-Policy: credentialless",
    "frame-ancestors 'none'",
    "Cache-Control: no-store",
    "! Cache-Control",
    "Cache-Control: public, max-age=31536000, immutable",
  ]) {
    if (!headersBody.includes(required)) {
      throw new Error(`dist-hosted/_headers missing required policy directive: ${required}`);
    }
  }
  const noStoreMatches = headersBody.match(/^\s*Cache-Control:\s*no-store\s*$/gm) ?? [];
  if (noStoreMatches.length !== 1) {
    throw new Error(
      `dist-hosted/_headers must set Cache-Control: no-store once under /* (found ${noStoreMatches.length}; duplicate lines cause Cloudflare Pages to append duplicate headers)`,
    );
  }
  for (const { label, re } of FORBIDDEN_HOSTED_PATTERNS) {
    if (re.test(headersBody)) {
      throw new Error(`dist-hosted/_headers contains forbidden policy (${label})`);
    }
  }
  if (/(?:^|[\s;])(?:ws|wss|http):(?:[\s;]|$)/i.test(headersBody)) {
    throw new Error("dist-hosted/_headers contains permissive bare scheme wildcard");
  }
}

function sha384Integrity(filePath) {
  const bytes = fs.readFileSync(filePath);
  const digest = crypto.createHash("sha384").update(bytes).digest("base64");
  return `sha384-${digest}`;
}

function resolveLocalAsset(assetRef) {
  if (!assetRef || assetRef.startsWith("http://") || assetRef.startsWith("https://") || assetRef.startsWith("data:")) {
    return null;
  }
  const clean = assetRef.split(/[?#]/)[0] ?? "";
  const rel = clean.replace(/^\/+/, "");
  if (!rel || rel.includes("..")) return null;
  const full = path.join(outDir, rel);
  return fs.existsSync(full) && fs.statSync(full).isFile() ? full : null;
}

function injectIntegrity(html) {
  let count = 0;
  // Match <script ... src="..."> and <link ... href="..."> (stylesheet / modulepreload).
  const updated = html.replace(/<(script|link)\b([^>]*?)>/gi, (fullTag, tagName, attrs) => {
    const lowerTag = tagName.toLowerCase();
    if (lowerTag === "link" && !/\brel="(?:stylesheet|modulepreload)"/i.test(attrs)) {
      return fullTag;
    }
    const attrName = lowerTag === "script" ? "src" : "href";
    const refMatch = attrs.match(new RegExp(`\\b${attrName}="([^"]+)"`, "i"));
    if (!refMatch) return fullTag;
    const assetFile = resolveLocalAsset(refMatch[1]);
    if (!assetFile) return fullTag;
    const integrity = sha384Integrity(assetFile);
    count += 1;
    let nextAttrs = attrs
      .replace(/\s+integrity="[^"]*"/gi, "")
      .replace(/\s+crossorigin(?:="[^"]*")?/gi, "");
    const selfClosing = nextAttrs.trimEnd().endsWith("/");
    if (selfClosing) {
      nextAttrs = nextAttrs.trimEnd().slice(0, -1).trimEnd();
    }
    return `<${tagName}${nextAttrs} integrity="${integrity}" crossorigin="anonymous"${selfClosing ? " /" : ""}>`;
  });
  return { html: updated, count };
}

function main() {
  const versionInfo = buildHostedVersionPayload(process.env);
  const viteBin = path.join(webDir, "node_modules", ".bin", process.platform === "win32" ? "vite.cmd" : "vite");
  const build = spawnSync(viteBin, ["build", "--outDir", "dist-hosted"], {
    windowsHide: true,
    cwd: webDir,
    stdio: "inherit",
    env: {
      ...process.env,
      VITE_GOAT2_HOSTED: "1",
      VITE_GOAT2_COMMIT: versionInfo.commit,
      VITE_GOAT2_CHANNEL: versionInfo.channel,
      VITE_GOAT2_BUILT_AT: versionInfo.builtAt,
      ...(versionInfo.releaseTag ? { VITE_GOAT2_RELEASE_TAG: versionInfo.releaseTag } : {}),
    },
  });
  if (build.status !== 0) {
    process.exit(build.status ?? 1);
  }

  if (!fs.existsSync(indexPath)) {
    throw new Error(`Expected hosted build output at ${indexPath}`);
  }

  let html = fs.readFileSync(indexPath, "utf8");
  html = rewriteHostedMetaCsp(html);
  const { html: withSri, count } = injectIntegrity(html);
  if (count < 2) {
    throw new Error(`Expected at least 2 SRI-signed local assets in dist-hosted/index.html, found ${count}`);
  }
  verifyHostedHtmlCsp(withSri);
  fs.writeFileSync(indexPath, withSri, "utf8");

  const versionJson = `${JSON.stringify(versionInfo, null, 2)}\n`;
  verifyHostedVersionJson(versionJson, versionInfo.commit);
  fs.writeFileSync(versionPath, versionJson, "utf8");

  if (!fs.existsSync(headersOut) && fs.existsSync(headersSrc)) {
    fs.copyFileSync(headersSrc, headersOut);
  }
  if (!fs.existsSync(headersOut)) {
    throw new Error(`Missing Cloudflare Pages _headers in ${headersOut}`);
  }
  const headersBody = fs.readFileSync(headersOut, "utf8");
  verifyHostedHeaders(headersBody);
  console.log(
    `[build:hosted] OK: ${count} assets SRI-signed (sha384), version.json (${versionInfo.channel} ${versionInfo.shortCommit}), CSP & _headers verified in apps/web/dist-hosted`,
  );
}

const isDirectRun =
  typeof process.argv[1] === "string" && path.resolve(process.argv[1]) === fileURLToPath(import.meta.url);
if (isDirectRun) {
  main();
}
