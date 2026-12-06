// Hosted Browser Workspace build (M6): compiles @goat2/web with VITE_GOAT2_HOSTED=1 into dist-hosted/,
// injects SHA-384 Subresource Integrity (SRI) attributes onto built JS/CSS tags in dist-hosted/index.html,
// tightens the HTML CSP meta tag to the hosted allowlist (#363), and verifies Cloudflare Pages _headers.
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

const HOSTED_META_CSP =
  "default-src 'self'; script-src 'self' 'wasm-unsafe-eval'; connect-src 'self' https://auth.trygoat.ai https://relay.trygoat.ai wss://relay.trygoat.ai wss://*.sslip.io; img-src 'self' blob: data: https:; style-src 'self' 'unsafe-inline'; font-src 'self' data:; worker-src 'self' blob:; object-src 'none'; base-uri 'none'; form-action 'self'";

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
  const viteBin = path.join(webDir, "node_modules", ".bin", process.platform === "win32" ? "vite.cmd" : "vite");
  const build = spawnSync(viteBin, ["build", "--outDir", "dist-hosted"], {
    cwd: webDir,
    stdio: "inherit",
    env: {
      ...process.env,
      VITE_GOAT2_HOSTED: "1",
    },
  });
  if (build.status !== 0) {
    process.exit(build.status ?? 1);
  }

  if (!fs.existsSync(indexPath)) {
    throw new Error(`Expected hosted build output at ${indexPath}`);
  }

  let html = fs.readFileSync(indexPath, "utf8");
  html = html.replace(
    /(<meta\s+http-equiv="Content-Security-Policy"\s+content=")[^"]*(")/i,
    `$1${HOSTED_META_CSP}$2`,
  );
  const { html: withSri, count } = injectIntegrity(html);
  if (count < 2) {
    throw new Error(`Expected at least 2 SRI-signed local assets in dist-hosted/index.html, found ${count}`);
  }
  fs.writeFileSync(indexPath, withSri, "utf8");

  if (!fs.existsSync(headersOut) && fs.existsSync(headersSrc)) {
    fs.copyFileSync(headersSrc, headersOut);
  }
  if (!fs.existsSync(headersOut)) {
    throw new Error(`Missing Cloudflare Pages _headers in ${headersOut}`);
  }
  const headersBody = fs.readFileSync(headersOut, "utf8");
  for (const required of [
    "https://auth.trygoat.ai",
    "wss://relay.trygoat.ai",
    "Cross-Origin-Opener-Policy: same-origin",
    "Cross-Origin-Embedder-Policy: credentialless",
    "frame-ancestors 'none'",
  ]) {
    if (!headersBody.includes(required)) {
      throw new Error(`dist-hosted/_headers missing required policy directive: ${required}`);
    }
  }
  console.log(`[build:hosted] OK: ${count} assets SRI-signed (sha384), CSP & _headers verified in apps/web/dist-hosted`);
}

main();
