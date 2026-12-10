// ART-UX: the hosted web's artifact frame page is served with the same policy as goat2-host's render route, so a
// document read through the Pen session runs under nothing weaker there: the Visualize sandbox CSP (HTML_CSP), only this
// origin may frame it, and every powerful feature is off (FRAME_PERMISSIONS_POLICY). One source of truth: the Rust
// constants, read here, against public/_headers, the dev server and the page's own meta policy.
import { readFileSync } from "node:fs";
import { fileURLToPath } from "node:url";
import { describe, expect, it } from "vitest";

const read = (path: string) => readFileSync(fileURLToPath(new URL(path, import.meta.url)), "utf8");
const rustConst = (source: string, name: string) => {
  const match = new RegExp("pub const " + name + ": &str =\\s*\"([^\"]+)\";").exec(source);
  if (!match?.[1]) throw new Error("no " + name);
  return match[1];
};

describe("hosted artifact frame page policy (ART-UX)", () => {
  const htmlCsp = rustConst(read("../../../../crates/goat2-host-assets/src/assets/mod.rs"), "HTML_CSP");
  const permissions = rustConst(read("../../../../crates/goat2-host-assets/src/artifact_render/mod.rs"), "FRAME_PERMISSIONS_POLICY");
  const expectedCsp = htmlCsp.replace("; sandbox allow-scripts allow-forms", "") + "; frame-ancestors 'self'; sandbox allow-scripts allow-forms";

  it("public/_headers serves /artifact-shell.html with the render route's CSP and permissions, never the shell's", () => {
    const headers = read("../../public/_headers");
    const block = /\/artifact-shell\.html\r?\n((?:[ \t]+[^\r\n]+\r?\n?)*)/.exec(headers)?.[1] ?? "";
    const lines = block.split(/\r?\n/).map((l) => l.trim()).filter(Boolean);
    expect(lines).toContain("! Content-Security-Policy");
    expect(lines).toContain("! Permissions-Policy");
    expect(lines).toContain("Content-Security-Policy: " + expectedCsp);
    expect(lines).toContain("Permissions-Policy: " + permissions);
    // Cloudflare Pages applies every matching rule: the page keeps the site-wide `/*` no-store as long as its own
    // block neither detaches nor replaces Cache-Control (a second copy here would be sent twice).
    const site = /^\/\*\r?\n((?:[ \t]+[^\r\n]+\r?\n?)*)/m.exec(headers)?.[1] ?? "";
    expect(site.split(/\r?\n/).map((l) => l.trim())).toContain("Cache-Control: no-store");
    expect(lines.filter((l) => /^!?\s*Cache-Control\b/i.test(l))).toEqual([]);
  });

  it("the dev server sends the same policy, and the page's own meta policy is the route's without sandbox and ancestors", () => {
    const vite = read("../../vite.config.ts");
    expect(vite).toContain('pathname === "/artifact-shell.html"');
    expect(vite).toContain(JSON.stringify(expectedCsp));
    expect(vite).toContain(JSON.stringify(permissions));
    const page = read("../../public/artifact-shell.html");
    const meta = /http-equiv="Content-Security-Policy" content="([^"]+)"/.exec(page)?.[1];
    expect(meta).toBe(htmlCsp.replace("; sandbox allow-scripts allow-forms", ""));
    // One document, only from the parent window of this origin, never fetched by the page itself.
    expect(page).toContain("e.source!==window.parent||e.origin!==location.origin");
    expect(page).not.toMatch(/fetch\(|XMLHttpRequest|WebSocket|src=/);
  });
});
