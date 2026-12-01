// Client hints on the browser partition's page loads (BrowserClientHints.ts), against v1's rules @916b5ccc1b2.
import { strict as assert } from "node:assert";
import { test } from "node:test";
import { browserRequestHeaders, installBrowserClientHints, isPotentiallyTrustworthy, lowEntropyClientHints } from "./BrowserClientHints.ts";

test("client hints as Chromium builds them (v1 lowEntropyClientHints): desktop, never mobile", () => {
  assert.deepEqual(lowEntropyClientHints("152.0.7977.169", "darwin"), {
    "sec-ch-ua": '"Not?A_Brand";v="24", "Chromium";v="152"',
    "sec-ch-ua-mobile": "?0",
    "sec-ch-ua-platform": '"macOS"',
  });
  assert.equal(lowEntropyClientHints("151", "linux")["sec-ch-ua-platform"], '"Linux"');
  assert.equal(lowEntropyClientHints("151", "win32")["sec-ch-ua-platform"], '"Windows"');
});

test("hints go on secure page and frame loads only, never replace the renderer's own, and Teams loses Electron/", () => {
  const hints = lowEntropyClientHints("152", "darwin");
  const ua = "Mozilla/5.0 (Macintosh) Chrome/152 Electron/44.10.1 Safari/537.36";
  assert.deepEqual(browserRequestHeaders({ url: "https://www.naver.com/", resourceType: "mainFrame", requestHeaders: { "User-Agent": ua } }, hints), { "User-Agent": ua, ...hints });
  assert.equal(browserRequestHeaders({ url: "https://a.example/x.js", resourceType: "script", requestHeaders: {} }, hints), null);
  assert.equal(browserRequestHeaders({ url: "http://a.example/", resourceType: "mainFrame", requestHeaders: {} }, hints), null);
  assert.ok(browserRequestHeaders({ url: "http://localhost:3000/", resourceType: "subFrame", requestHeaders: {} }, hints));
  assert.equal(browserRequestHeaders({ url: "https://a.example/", resourceType: "mainFrame", requestHeaders: { "Sec-CH-UA": "x" } }, hints), null);
  const teams = browserRequestHeaders({ url: "https://teams.microsoft.com/v2/", resourceType: "mainFrame", requestHeaders: { "User-Agent": ua } }, hints);
  assert.equal(teams?.["User-Agent"], "Mozilla/5.0 (Macintosh) Chrome/152 Safari/537.36");
  assert.equal(isPotentiallyTrustworthy("http://127.0.0.1:8080/"), true);
  assert.equal(isPotentiallyTrustworthy("not a url"), false);
});

test("install registers one onBeforeSendHeaders hook on the session", () => {
  const calls: Array<{ filter: unknown; listener: (details: unknown, callback: (response: unknown) => void) => void }> = [];
  installBrowserClientHints({ webRequest: { onBeforeSendHeaders: (filter: unknown, listener: never) => calls.push({ filter, listener }) } } as never, "152", "darwin");
  assert.equal(calls.length, 1);
  let response: unknown;
  calls[0]!.listener({ url: "https://x.example/", resourceType: "mainFrame", requestHeaders: {} }, (value) => (response = value));
  assert.equal((response as { requestHeaders: Record<string, string> }).requestHeaders["sec-ch-ua-mobile"], "?0");
});
