import { describe, expect, it } from "vitest";
import { DebuggerManager } from "../debugger.ts";
import {
  FOREIGN_IFRAME_RETRY_BACKOFF_MS,
  checkCdpExtensionOriginBarrier,
  classifyWithheldTabUrl,
  mitigateForeignExtensionIframesInDocument,
  restoreForeignExtensionIframesInDocument,
  type MinimalIframeElement,
} from "../extensionOriginBarrier.ts";
import { VaultPermissionGate } from "../vaultPermissionGate.ts";
import { FakeClock, OWN_EXT_ID, makeDebuggerHarness, makeTab } from "./testHelpers.ts";

const FOREIGN_EXT_ID = "ponmlkjihgfedcbaponmlkjihgfedcba";

function makeHarness({ tabUrl = "https://app.example.com/dashboard", ...options }: { readonly tabUrl?: string } & Parameters<typeof makeDebuggerHarness>[0] = {}) {
  const h = makeDebuggerHarness({ ...options, tabs: new Map([[10, makeTab(10, tabUrl)]]) });
  return { ...h, sentCommands: h.sent };
}

describe("G2-EXT-4 P0: Extension origin barrier (attach, navigation, storage)", () => {
  it("blocks debugger attach on chrome-extension://, moz-extension://, chrome://, edge://, and about: internal pages", async () => {
    const blockedUrls = [
      `chrome-extension://${FOREIGN_EXT_ID}/popup.html`,
      `chrome-extension://${OWN_EXT_ID}/options.html`,
      "moz-extension://12345678-1234-1234-1234-1234567890ab/sidebar.html",
      "chrome://extensions",
      "chrome://settings/passwords",
      "edge://settings/profiles",
      "about:config",
      "about:debugging",
      "chrome-untrusted://print/",
      "devtools://devtools/bundled/inspector.html",
    ];

    for (const url of blockedUrls) {
      const h = makeHarness({ tabUrl: url });
      await expect(h.dbg.attachTab(10)).rejects.toMatchObject({
        code: "restricted_url",
        nothingSent: true,
      });
      expect(h.attachSpy).not.toHaveBeenCalled();
    }
  });

  it("blocks storage, cookie, DOMStorage, IndexedDB, and Target.createTarget CDP commands targeting restricted origins", async () => {
    const h = makeHarness();
    await h.dbg.attachTab(10);
    h.sentCommands.length = 0;

    const blockedCalls: Array<[string, Record<string, unknown>]> = [
      ["Storage.clearDataForOrigin", { origin: `chrome-extension://${FOREIGN_EXT_ID}`, storageTypes: "all" }],
      ["Storage.getUsageAndQuota", { origin: "chrome://settings" }],
      ["Storage.getSharedStorageEntries", { ownerOrigin: "moz-extension://abc-123" }],
      ["Storage.setCookies", { cookies: [{ name: "sid", value: "x", url: `chrome-extension://${OWN_EXT_ID}/` }] }],
      ["Storage.getCookies", { browserContextId: "default" }],
      ["DOMStorage.getDOMStorageItems", { storageId: { securityOrigin: `chrome-extension://${FOREIGN_EXT_ID}`, isLocalStorage: true } }],
      ["DOMStorage.setDOMStorageItem", { storageId: { securityOrigin: "edge://settings", isLocalStorage: true }, key: "k", value: "v" }],
      ["IndexedDB.requestDatabaseNames", { securityOrigin: "about:config" }],
      ["IndexedDB.requestDatabaseNames", { securityOrigin: "about:blank" }],
      ["IndexedDB.requestDatabaseNames", { storageKey: `chrome-extension://${FOREIGN_EXT_ID}/` }],
      ["Network.getCookies", { urls: [`chrome-extension://${FOREIGN_EXT_ID}/popup.html`] }],
      ["Network.setCookie", { name: "a", value: "b", url: "chrome://settings" }],
      ["Network.getAllCookies", {}],
      ["Target.createTarget", { url: `chrome-extension://${FOREIGN_EXT_ID}/vault.html` }],
      ["Target.createTarget", { url: "about:config" }],
      ["Page.navigate", { url: "moz-extension://1234/page.html" }],
    ];

    for (const [method, params] of blockedCalls) {
      await expect(
        h.dbg.sendCommand(10, method, params),
        `expected barrier block for ${method}`,
      ).rejects.toMatchObject({ nothingSent: true });
    }
    expect(h.sentCommands).toHaveLength(0);

    // Normal https:// origin storage access on attached https:// tab remains permitted
    const own = { origin: "https://app.example.com", storageTypes: "all" };
    expect(checkCdpExtensionOriginBarrier("Storage.clearDataForOrigin", own).allowed).toBe(true);
    await expect(h.dbg.sendCommand(10, "Storage.clearDataForOrigin", own)).resolves.toEqual({});
  });
});

describe("G2-EXT-4 P0: Foreign-extension inline iframe mitigation on driven tabs only", () => {
  it("applies transient srcdoc='' hide and [50, 100, 200, 400] ms bounded retry strictly on driven tabs", async () => {
    expect(FOREIGN_IFRAME_RETRY_BACKOFF_MS).toEqual([50, 100, 200, 400]);

    let attachAttempts = 0;
    const h = makeHarness({
      drivenTabs: new Set([10]),
      attachImpl: async () => {
        attachAttempts++;
        if (attachAttempts <= 3) {
          throw new Error("Cannot access a chrome-extension:// URL of different extension");
        }
      },
      mitigateImpl: async () => 1,
      restoreImpl: async () => {},
    });

    const attachPromise = h.dbg.attachTab(10);
    await h.clock.advanceAsync(50 + 100 + 200);
    const res = await attachPromise;

    expect(res.externalTabId).toBe(10);
    expect(attachAttempts).toBe(4);
    expect(h.mitigateSpy).toHaveBeenCalledTimes(1);
    expect(h.restoreSpy).toHaveBeenCalledTimes(1);
    expect(h.dbg.isAttached(10)).toBe(true);
  });

  it("never mitigates normal non-driven user tabs and fails closed immediately", async () => {
    const h = makeHarness({
      drivenTabs: new Set(), // tab 10 is a normal user tab, NOT driven
      attachImpl: async () => {
        throw new Error("Cannot access a chrome-extension:// URL of different extension");
      },
      mitigateImpl: async () => 1,
      restoreImpl: async () => {},
    });

    await expect(h.dbg.attachTab(10)).rejects.toMatchObject({
      code: "foreign_extension_conflict",
      nothingSent: true,
    });
    expect(h.mitigateSpy).not.toHaveBeenCalled();
    expect(h.attachSpy).toHaveBeenCalledTimes(1);
  });

  it("DOM helper transiently sets srcdoc='' only on foreign extension iframes and restores cleanly", () => {
    const makeFakeIframe = (src: string, initialSrcdoc?: string): MinimalIframeElement => {
      const attrs = new Map<string, string>();
      if (initialSrcdoc !== undefined) attrs.set("srcdoc", initialSrcdoc);
      return {
        src,
        getAttribute: (name: string) => attrs.get(name) ?? null,
        setAttribute: (name: string, val: string) => {
          attrs.set(name, val);
        },
        removeAttribute: (name: string) => {
          attrs.delete(name);
        },
        hasAttribute: (name: string) => attrs.has(name),
      };
    };

    const foreignChrome = makeFakeIframe(`chrome-extension://${FOREIGN_EXT_ID}/autofill.html`);
    const foreignMoz = makeFakeIframe("moz-extension://abcd-1234/overlay.html", "<p>orig</p>");
    const normalWeb = makeFakeIframe("https://widget.example.com/frame");
    const ownExt = makeFakeIframe(`chrome-extension://${OWN_EXT_ID}/bar.html`);
    const doc = { querySelectorAll: () => [foreignChrome, foreignMoz, normalWeb, ownExt] };

    const count = mitigateForeignExtensionIframesInDocument(doc, OWN_EXT_ID);
    expect(count).toBe(2);
    expect(foreignChrome.getAttribute("srcdoc")).toBe("");
    expect(foreignMoz.getAttribute("srcdoc")).toBe("");
    expect(normalWeb.hasAttribute("srcdoc")).toBe(false);
    expect(ownExt.hasAttribute("srcdoc")).toBe(false);

    const restored = restoreForeignExtensionIframesInDocument(doc);
    expect(restored).toBe(2);
    expect(foreignChrome.hasAttribute("srcdoc")).toBe(false);
    expect(foreignMoz.getAttribute("srcdoc")).toBe("<p>orig</p>");
  });
});

describe("G2-EXT-4 P0: PDF & browser-internal withheld state preservation and auto-reattach", () => {
  it("classifies embedded PDF viewers and browser internal pages as withheld-eligible", () => {
    expect(
      classifyWithheldTabUrl("chrome-extension://mhjfbmdgcfjbbpaeojofohoefgiehjai/index.html"),
    ).toEqual({ withheld: true, reason: "embedded_pdf" });
    expect(classifyWithheldTabUrl("https://example.com/manual.pdf#page=3")).toEqual({
      withheld: true,
      reason: "embedded_pdf",
    });
    expect(classifyWithheldTabUrl("https://example.com/download", "application/pdf")).toEqual({
      withheld: true,
      reason: "embedded_pdf",
    });
    expect(classifyWithheldTabUrl("chrome://settings")).toEqual({
      withheld: true,
      reason: "browser_internal",
    });
    expect(classifyWithheldTabUrl("edge://downloads")).toEqual({
      withheld: true,
      reason: "browser_internal",
    });
    expect(classifyWithheldTabUrl("about:config")).toEqual({
      withheld: true,
      reason: "browser_internal",
    });
    expect(classifyWithheldTabUrl("https://example.com/app")).toEqual({ withheld: false });
  });

  it("retains ownership in withheld state (fail-closed) and auto-reattaches on return to https://", async () => {
    const h = makeHarness({ drivenTabs: new Set([10]) });
    await h.dbg.attachTab(10);
    const genBefore = h.dbg.getSurfaceGeneration(10);

    // Driven tab navigates to embedded PDF viewer
    const pdfTab = makeTab(10, "https://app.example.com/statement.pdf");
    h.tabs.set(10, pdfTab);
    await h.dbg.handleTabUrlChanged(10, pdfTab);

    expect(h.dbg.getTabState(10)).toBe("withheld");
    expect(h.dbg.isAttached(10)).toBe(false);
    expect(h.dbg.isWithheld(10)).toBe(true);

    // Fail-closed while withheld
    await expect(h.dbg.sendCommand(10, "DOM.getDocument")).rejects.toMatchObject({
      code: "tab_withheld",
      nothingSent: true,
    });
    await expect(h.dbg.attachTab(10)).rejects.toMatchObject({
      code: "tab_withheld",
      nothingSent: true,
    });

    // Returning to a blocked cloud metadata or GOAT self-origin URL stays fail-closed (no auto-reattach)
    for (const blockedUrl of ["http://169.254.169.254/latest/meta-data/", "http://127.0.0.1:3873/"]) {
      const ssrfTab = makeTab(10, blockedUrl);
      h.tabs.set(10, ssrfTab);
      h.attachSpy.mockClear();
      await h.dbg.handleTabUrlChanged(10, ssrfTab);
      expect(h.attachSpy, blockedUrl).not.toHaveBeenCalled();
      expect(h.dbg.isAttached(10), blockedUrl).toBe(false);
    }

    // Returning to normal https:// auto-reattaches and bumps surfaceGeneration
    const normalTab = makeTab(10, "https://app.example.com/after-pdf");
    h.tabs.set(10, normalTab);
    await h.dbg.handleTabUrlChanged(10, normalTab);

    expect(h.dbg.getTabState(10)).toBe("attached");
    expect(h.dbg.isWithheld(10)).toBe(false);
    expect(h.dbg.isAttached(10)).toBe(true);
    expect(h.dbg.getSurfaceGeneration(10)).toBeGreaterThan(genBefore);

    // Extensionless PDF document response (Content-Type: application/pdf) also transitions driven tab to withheld
    h.dbg.handleDebuggerEvent({ tabId: 10 }, "Network.responseReceived", {
      type: "Document",
      response: { url: "https://app.example.com/render?id=99", mimeType: "application/pdf" },
    });
    await h.clock.advanceAsync(0);
    expect(h.dbg.getTabState(10)).toBe("withheld");
    expect(h.dbg.isAttached(10)).toBe(false);
  });
});

describe("G2-EXT-4 P0: Vault permission gate", () => {
  it("refuses credential forwarding without explicit owner authorization and on origin drift, expiry, or revocation", async () => {
    const clock = new FakeClock();
    const gate = new VaultPermissionGate(clock);

    // No grant -> refused
    expect(() =>
      gate.assertAuthorizedForForward({
        sessionId: "sess-1",
        tabId: 10,
        origin: "https://app.example.com",
      }),
    ).toThrow(/vault|authorization/iu);

    // Explicit ownerAuthorized: false -> refused
    expect(() =>
      gate.grantSession({
        sessionId: "sess-1",
        tabId: 10,
        origin: "https://app.example.com",
        ownerAuthorized: false,
      }),
    ).toThrow(/owner/iu);

    // Valid owner grant
    gate.grantSession({
      sessionId: "sess-1",
      tabId: 10,
      origin: "https://app.example.com",
      ownerAuthorized: true,
      ttlMs: 30_000,
    });
    expect(() =>
      gate.assertAuthorizedForForward({
        sessionId: "sess-1",
        tabId: 10,
        origin: "https://app.example.com",
      }),
    ).not.toThrow();

    // Origin drift -> refused
    expect(() =>
      gate.assertAuthorizedForForward({
        sessionId: "sess-1",
        tabId: 10,
        origin: "https://evil.example.com",
      }),
    ).toThrow();

    // Wrong tab -> refused
    expect(() =>
      gate.assertAuthorizedForForward({
        sessionId: "sess-1",
        tabId: 11,
        origin: "https://app.example.com",
      }),
    ).toThrow();

    // Expiry -> refused
    clock.advance(30_001);
    expect(() =>
      gate.assertAuthorizedForForward({
        sessionId: "sess-1",
        tabId: 10,
        origin: "https://app.example.com",
      }),
    ).toThrow();

    // DebuggerManager blocks credential-bearing CDP commands without explicit owner vault grant
    const h = makeHarness({ vaultGate: gate });
    await h.dbg.attachTab(10);
    const signed = { requestId: "r1", headers: [{ name: "Authorization", value: "Bearer secret-token" }] };
    await expect(h.dbg.sendCommand(10, "Fetch.continueRequest", signed)).rejects.toMatchObject({ code: "vault_permission_denied", nothingSent: true });

    // Granting explicit owner authorization for tab 10 + origin permits the authorized session
    gate.grantSession({
      sessionId: "cdp-vault-1",
      tabId: 10,
      origin: "https://app.example.com",
      ownerAuthorized: true,
      ttlMs: 30_000,
    });
    await expect(h.dbg.sendCommand(10, "Fetch.continueRequest", signed)).resolves.toEqual({});

    // Register a legitimate cross-origin child OOPIF session first; even an admitted OOPIF MUST NEVER receive forwarded credentials
    h.dbg.handleDebuggerEvent({ tabId: 10 }, "Target.attachedToTarget", {
      sessionId: "child-oopif-session-1",
      targetInfo: { targetId: "oopif-1", type: "iframe", url: "https://widget.other.example/frame" },
    });
    await expect(h.dbg.sendCommand(10, "Fetch.continueRequest", signed, "child-oopif-session-1")).rejects.toMatchObject({ code: "vault_permission_denied", nothingSent: true });

    // Revoking on tab/disconnect blocks immediately again
    gate.revokeForTab(10);
    await expect(h.dbg.sendCommand(10, "Fetch.continueRequest", signed)).rejects.toMatchObject({ code: "vault_permission_denied", nothingSent: true });
  });
});
