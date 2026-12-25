import { describe, expect, it } from "vitest";
import {
  DOC_VIEWER_BOOTSTRAP_SCRIPT,
  DOC_VIEWER_BOOTSTRAP_SHA256,
  DOC_VIEWER_CSP,
  DOC_VIEWER_HEADER_CSP,
  DOC_VIEWER_IFRAME_SANDBOX,
  DOC_VIEWER_META_CSP,
  DOC_VIEWER_PERMISSIONS_POLICY,
  buildDocViewerDocument,
  buildDocViewerShellHtml,
  docViewerLoadMessage,
  docViewerNonce,
  docViewerShellUrl,
  readDocViewerConsoleReport,
  readDocViewerReport,
} from "./docViewerSandbox.ts";

describe("document viewer sandbox policy", () => {
  it("allows exactly the bootstrap it ships, by hash", async () => {
    const { createHash } = (await import("node:crypto" as string)) as {
      createHash(algorithm: "sha256"): { update(data: string, encoding: "utf8"): { digest(encoding: "base64"): string } };
    };
    const hash = createHash("sha256").update(DOC_VIEWER_BOOTSTRAP_SCRIPT, "utf8").digest("base64");
    expect(DOC_VIEWER_BOOTSTRAP_SHA256).toBe(hash);
    expect(DOC_VIEWER_CSP).toBe(
      "default-src 'none'; script-src 'sha256-" +
        hash +
        "'; style-src 'unsafe-inline'; img-src data: blob:; media-src data: blob:; font-src data:; connect-src 'none'; " +
        "worker-src 'none'; child-src 'none'; frame-src 'none'; object-src 'none'; form-action 'none'; webrtc 'block'; base-uri 'none'; " +
        "frame-ancestors 'self'",
    );
    expect(DOC_VIEWER_HEADER_CSP).toBe(DOC_VIEWER_CSP + "; sandbox allow-scripts");
    expect(DOC_VIEWER_META_CSP).toBe(DOC_VIEWER_CSP.replace("; frame-ancestors 'self'", ""));
    expect(DOC_VIEWER_IFRAME_SANDBOX).toBe("allow-scripts");
    expect(DOC_VIEWER_PERMISSIONS_POLICY).toBe(
      "camera=(), microphone=(), geolocation=(), interest-cohort=(), browsing-topics=()",
    );
  });

  it("keeps the bootstrap ASCII, parseable and unable to close its own script element", () => {
    expect(DOC_VIEWER_BOOTSTRAP_SCRIPT).toMatch(/^[\x20-\x7e]+$/);
    expect(DOC_VIEWER_BOOTSTRAP_SCRIPT.toLowerCase()).not.toContain("</");
    expect(() => new Function(DOC_VIEWER_BOOTSTRAP_SCRIPT)).not.toThrow();
    for (const api of ["RTCPeerConnection", "webkitRTCPeerConnection", "sendBeacon", "WebSocket", "fetch", "WebTransport"]) {
      expect(DOC_VIEWER_BOOTSTRAP_SCRIPT).toContain('"' + api + '"');
    }
  });

  it("builds a shell whose only script is the bootstrap", () => {
    const shell = buildDocViewerShellHtml();
    expect(shell.startsWith("<!doctype html>")).toBe(true);
    expect(shell).toContain('<meta http-equiv="Content-Security-Policy" content="' + DOC_VIEWER_META_CSP + '">');
    expect(shell.match(/<script/g)).toHaveLength(1);
    expect(shell).toContain("<script>" + DOC_VIEWER_BOOTSTRAP_SCRIPT + "</script>");
  });

  it("carries a hostile document as inert JSON that cannot break out of its data block", () => {
    const hostile = '</script><script>alert(1)</script><!-- \u2028 <img src="http://x/">';
    const built = buildDocViewerDocument(hostile);
    expect(built.match(/<\/script>/g)).toHaveLength(2);
    const payload = /<script type="application\/json" id="goat-doc-viewer-payload">(.*?)<\/script>/s.exec(built)?.[1];
    expect(payload).toBeDefined();
    expect(payload).not.toContain("<");
    expect(JSON.parse(payload ?? "")).toBe(hostile);
    expect(built.indexOf("goat-doc-viewer-payload")).toBeLessThan(built.indexOf("<script>" + DOC_VIEWER_BOOTSTRAP_SCRIPT));
  });

  it("binds each mount to a 128-bit nonce in the shell URL fragment", () => {
    const nonce = docViewerNonce(new Uint8Array(16).fill(171));
    expect(nonce).toBe("ab".repeat(16));
    expect(docViewerShellUrl(nonce)).toBe("/doc-viewer-shell.html#" + nonce);
    expect(() => docViewerShellUrl("abc")).toThrow();
    expect(() => docViewerNonce(new Uint8Array(8))).toThrow();
    expect(docViewerLoadMessage(nonce, "<p>x</p>")).toEqual({ type: "goat.docViewer.load", nonce, html: "<p>x</p>" });
  });

  it("reads only well-formed viewer reports", () => {
    const nonce = "0123456789abcdef0123456789abcdef";
    expect(readDocViewerReport({ type: "goat.docViewer.hello", nonce })).toEqual({ kind: "hello", nonce });
    expect(readDocViewerReport({ type: "goat.docViewer.hello", nonce: "short" })).toBeUndefined();
    expect(readDocViewerReport({ type: "goat.docViewer.blocked", count: 3, scripts: 1 })).toEqual({
      kind: "blocked",
      count: 3,
      scripts: 1,
    });
    expect(readDocViewerReport({ type: "goat.docViewer.blocked", count: 3 })).toBeUndefined();
    expect(readDocViewerReport({ type: "goat.docViewer.blocked", count: -1, scripts: 0 })).toBeUndefined();
    expect(readDocViewerReport({ type: "goat.docViewer.blocked", count: 1.5, scripts: 0 })).toBeUndefined();
    expect(readDocViewerReport({ type: "goat.docViewer.openLink", href: "https://example.com/a", metaKey: true })).toEqual({
      kind: "open-link",
      href: "https://example.com/a",
      metaKey: true,
      ctrlKey: false,
    });
    expect(readDocViewerReport({ type: "goat.docViewer.openLink", href: "javascript:alert(1)" })).toBeUndefined();
    expect(readDocViewerReport({ type: "goat.docViewer.openLink", href: "file:///etc/passwd" })).toBeUndefined();
    expect(readDocViewerReport(null)).toBeUndefined();
    expect(readDocViewerConsoleReport('goat-doc-viewer:{"type":"goat.docViewer.blocked","count":2,"scripts":0}')).toEqual({
      kind: "blocked",
      count: 2,
      scripts: 0,
    });
    expect(readDocViewerConsoleReport(' goat-doc-viewer:{"type":"goat.docViewer.blocked","count":2,"scripts":0}')).toBeUndefined();
    expect(readDocViewerConsoleReport('other:{"type":"goat.docViewer.blocked","count":2,"scripts":0}')).toBeUndefined();
    expect(readDocViewerConsoleReport("goat-doc-viewer:{not json")).toBeUndefined();
  });
});
