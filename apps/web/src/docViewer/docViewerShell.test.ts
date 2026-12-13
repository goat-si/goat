// One zero-exfil policy for the Files panel document viewer, wherever its shell is served: the generated public file,
// the hosted headers (Cloudflare _headers), the Vite dev middleware and the desktop app scheme all carry the same
// DOC_VIEWER_HEADER_CSP (and so the same bootstrap hash) from @goat2/client, so a stale hash cannot ship anywhere.
import { readFileSync } from "node:fs";
import { fileURLToPath } from "node:url";
import {
  DOC_VIEWER_HEADER_CSP,
  DOC_VIEWER_PERMISSIONS_POLICY,
  DOC_VIEWER_SHELL_PATH,
  buildDocViewerShellHtml,
} from "@goat2/client";
import { describe, expect, it } from "vitest";

const read = (path: string) => readFileSync(fileURLToPath(new URL(path, import.meta.url)), "utf8");

describe("document viewer shell policy", () => {
  it("keeps public/doc-viewer-shell.html byte-identical to buildDocViewerShellHtml", () => {
    expect(DOC_VIEWER_SHELL_PATH).toBe("/doc-viewer-shell.html");
    expect(read("../../public/doc-viewer-shell.html")).toBe(buildDocViewerShellHtml());
  });

  it("serves the shell with the shared header policy on hosted web, in Vite and on the desktop app scheme", () => {
    const block = /\/doc-viewer-shell\.html\r?\n((?:[ \t]+[^\r\n]+\r?\n?)*)/u.exec(read("../../public/_headers"))?.[1] ?? "";
    expect(
      block
        .split(/\r?\n/u)
        .map((line) => line.trim())
        .filter(Boolean),
    ).toEqual([
      "! Content-Security-Policy",
      "! Permissions-Policy",
      "Content-Security-Policy: " + DOC_VIEWER_HEADER_CSP,
      "Permissions-Policy: " + DOC_VIEWER_PERMISSIONS_POLICY,
    ]);
    const vite = read("../../vite.config.ts");
    expect(vite).toContain('from "@goat2/client/doc-viewer-sandbox"');
    expect(vite).toMatch(/pathname === DOC_VIEWER_SHELL_PATH\) \{\s*res\.setHeader\("Content-Security-Policy", DOC_VIEWER_HEADER_CSP\);\s*res\.setHeader\("Permissions-Policy", DOC_VIEWER_PERMISSIONS_POLICY\);/u);
    const electron = read("../../../desktop/src/electron/ElectronProtocol.ts");
    expect(electron).toContain('from "@goat2/client/doc-viewer-sandbox"');
    expect(electron).toContain("if (shell === DOC_VIEWER_SHELL_PATH) return DOC_VIEWER_HEADER_CSP;");
  });
});
