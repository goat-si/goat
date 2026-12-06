import { existsSync, readFileSync } from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { describe, expect, it } from "vitest";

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

describe("apps/web/index.html standalone CSP and externalized theme boot (P1-6)", () => {
  it("declares a strict baseline CSP meta tag without unsafe-inline in script-src", () => {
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

    const scriptSrc = directives.get("script-src") ?? "";
    expect(scriptSrc).toContain("'self'");
    expect(scriptSrc).not.toMatch(/'unsafe-inline'/i);
    expect(scriptSrc).not.toMatch(/'unsafe-eval'/i);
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
