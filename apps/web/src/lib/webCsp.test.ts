import { createHash } from "node:crypto";
import { existsSync, readFileSync } from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { describe, expect, it } from "vitest";
import { injectDevCspScriptHashes } from "../../vite.config.ts";

const webRoot = path.resolve(fileURLToPath(new URL("../..", import.meta.url)));
const indexHtmlPath = path.join(webRoot, "index.html");
const themeBootPath = path.join(webRoot, "public", "theme-boot.js");

function parseCspDirectives(policy: string): Map<string, string> {
  const map = new Map<string, string>();
  for (const part of policy.split(";")) {
    const trimmed = part.trim();
    if (!trimmed) continue;
    const space = trimmed.indexOf(" ");
    if (space === -1) {
      map.set(trimmed.toLowerCase(), "");
    } else {
      map.set(trimmed.slice(0, space).toLowerCase(), trimmed.slice(space + 1).trim());
    }
  }
  return map;
}

function splitTokens(value: string | undefined): string[] {
  return (value ?? "").split(/\s+/).filter(Boolean);
}

describe("apps/web/index.html standalone CSP and externalized theme boot (P1-6)", () => {
  it("declares a strict baseline CSP meta tag without unsafe-inline in script-src or bare remote http: in media/img/frame-src", () => {
    const html = readFileSync(indexHtmlPath, "utf8");
    const metaMatch = html.match(
      /<meta\b[^>]*http-equiv="Content-Security-Policy"[^>]*content="([^"]+)"[^>]*>/i,
    );
    expect(metaMatch, "index.html must include a Content-Security-Policy meta tag").not.toBeNull();
    const policy = metaMatch?.[1] ?? "";
    const directives = parseCspDirectives(policy);

    expect(directives.get("default-src")).toBe("'self'");
    expect(directives.get("object-src")).toBe("'none'");
    expect(directives.get("base-uri")).toBe("'none'");
    expect(directives.get("form-action")).toBe("'self'");
    expect(directives.get("script-src-attr")).toBe("'none'");
    expect(directives.get("manifest-src")).toBe("'self'");
    expect(directives.get("worker-src")).toBe("'self' blob:");
    expect(directives.get("font-src")).toBe("'self' data:");
    // Live Voice opens its peer connection in this page: only the offline sandbox shells say webrtc 'block'.
    expect(directives.has("webrtc")).toBe(false);

    // Meta CSP must never declare frame-ancestors (ignored with a browser console error) or invalid IPv6 literals.
    expect(directives.has("frame-ancestors")).toBe(false);
    expect(policy).not.toContain("[::1]");

    const scriptTokens = splitTokens(directives.get("script-src"));
    expect(scriptTokens).toContain("'self'");
    expect(scriptTokens).toContain("'wasm-unsafe-eval'");
    expect(scriptTokens).not.toContain("'unsafe-inline'");
    expect(scriptTokens).not.toContain("'unsafe-eval'");

    // Frame, media, and image sources forbid bare remote cleartext http: while keeping local host loopback + https: + blob:.
    for (const directive of ["frame-src", "media-src", "img-src"] as const) {
      const tokens = splitTokens(directives.get(directive));
      expect(tokens, `${directive} must not allow bare http:`).not.toContain("http:");
      expect(tokens, `${directive} must allow 'self'`).toContain("'self'");
      expect(tokens, `${directive} must allow blob:`).toContain("blob:");
      expect(tokens, `${directive} must allow https:`).toContain("https:");
      expect(tokens, `${directive} must allow loopback 127.0.0.1`).toContain("http://127.0.0.1:*");
      expect(tokens, `${directive} must allow loopback localhost`).toContain("http://localhost:*");
    }

    // frame-src and connect-src must never allow data: URLs.
    expect(splitTokens(directives.get("frame-src"))).not.toContain("data:");
    expect(splitTokens(directives.get("connect-src"))).not.toContain("data:");
  });

  it("injects Vite dev inline-script hashes strictly into script-src without touching script-src-attr", () => {
    const html = readFileSync(indexHtmlPath, "utf8");
    const devPreamble = 'import RefreshRuntime from "/@react-refresh"; RefreshRuntime.injectIntoGlobalHook(window);';
    const withDevScript = html.replace("</head>", `<script type="module">${devPreamble}</script></head>`);
    const transformed = injectDevCspScriptHashes(withDevScript);

    const metaMatch = transformed.match(
      /<meta\b[^>]*http-equiv="Content-Security-Policy"[^>]*content="([^"]+)"[^>]*>/i,
    );
    expect(metaMatch).not.toBeNull();
    const directives = parseCspDirectives(metaMatch?.[1] ?? "");
    const expectedHash = `'sha256-${createHash("sha256").update(devPreamble, "utf8").digest("base64")}'`;

    expect(splitTokens(directives.get("script-src"))).toContain(expectedHash);
    expect(directives.get("script-src-attr")).toBe("'none'");
  });

  it("contains zero inline scripts and loads the externalized /theme-boot.js script", () => {
    const html = readFileSync(indexHtmlPath, "utf8");
    const scripts = [...html.matchAll(/<script\b([^>]*)>([\s\S]*?)<\/script>/gi)];
    expect(scripts.length).toBeGreaterThanOrEqual(2);
    for (const match of scripts) {
      const attrs = match[1] ?? "";
      const body = (match[2] ?? "").trim();
      expect(attrs, "every <script> in index.html must load an external src").toMatch(/\bsrc=["'][^"']+["']/i);
      expect(body, "inline <script> body is forbidden in index.html").toBe("");
    }
    expect(html).toMatch(/<script\b[^>]*\bsrc=["']\/theme-boot\.js["'][^>]*><\/script>/i);
    expect(existsSync(themeBootPath), "apps/web/public/theme-boot.js must exist").toBe(true);
  });
});
